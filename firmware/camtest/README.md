# camtest — a dumb USB camera for validating cameras

A **standalone** ESP32-S3 firmware, deliberately unrelated to the
`ftm_clocksync` tracker. No Wi-Fi, no FTM, no clock sync, no UDP, no OTA.
It does two things:

- **USB-OTG port** → enumerates as a **composite device**: a plain UVC webcam
  *and* a CDC serial console. `cv2.VideoCapture()`, OBS, and the Windows Camera
  app read the video with no custom protocol, while the knobs stay reachable on
  the same cable.
- **UART port** → the same `cam` console, for when the OTG cable is elsewhere.

Either cable alone is enough. `cam grab` pulls a frame over the console, so the
sensor can be validated even with no USB host attached.

## Build and flash

```
idf.py set-target esp32s3
idf.py -p COM8 flash monitor
```

The vendored `usb_device_uvc` component lives in the tracker tree and needs the
tracker's **patched** TinyUSB. The top-level `CMakeLists.txt` applies
`../ftm_clocksync/patches/tinyusb-uvc-recovery.patch` automatically when
`managed_components/` is freshly downloaded — without it the build dies on an
implicit declaration of `tud_video_n_streaming_reset_deferred`.

## The sensor is detected, not configured

There is no "which board do you have?" setting. On boot the firmware probes
each pin preset over SCCB until a sensor answers:

```
I (789) cam: trying preset 0 (S3-EYE/Freenove)...
I (853) camera: Detected OV2640 camera
I (1027) cam: DETECTED sensor=OV2640 pid=0x26 on preset 0 (S3-EYE/Freenove)
```

`cam pins` lists the presets and marks the one that answered. To support a new
board, add a row to `PRESETS[]` in `cam.c`.

## Reflashing over OTG alone

`idf.py flash` cannot drive the app's own CDC port: TinyUSB ignores the
1200-baud touch and esptool's DTR/RTS sequence does nothing there, so it fails
with `Write timeout`. Drop the board into ROM download mode first:

```
camtest> reboot download
rebooting into download mode...
rst:0xc (RTC_SW_CPU_RST),boot:0x22 (DOWNLOAD(USB/UART0))
waiting for download
```

Then `idf.py -p <port> flash` works. Without this the only way back in is
holding BOOT while tapping RESET.

## Console

| Command | Effect |
|---|---|
| `cam show` | live settings, **read back from sensor registers** |
| `cam stats` | UVC and frame counters |
| `cam pins` | pin presets; `*` marks the detected one |
| `cam grab` | capture one frame, dump it as base64 over the console |
| `cam res <qvga\|vga\|svga\|hd>` | reinitialise at a new resolution |
| `cam quality <0-63>` | JPEG quality (**lower is better**) |
| `cam exposure <auto\|rows>` | manual exposure, or `auto` for AEC |
| `cam gain <auto\|0-30>` | manual gain, or `auto` for AGC |
| `cam wb <auto\|0-4>` | white balance mode, or `auto` for AWB |
| `reboot [download]` | restart, optionally into ROM download mode |

Out-of-range values are **rejected**, never clamped — a silently clamped knob is
indistinguishable from a dead sensor:

```
camtest> cam gain 999
gain FAILED: ESP_ERR_INVALID_ARG
camtest> cam gain o
usage: cam gain <auto|0-30>
```

`cam show` re-reads the sensor rather than echoing the last request, so it
reports what the hardware actually did.

## Host tools

Both work over **either cable alone** — UART or the OTG CDC port.

```
py -3.11 tools/grab_uart.py COM8 frame.jpg
py -3.11 tools/grab_uart.py COM8 frame.jpg "cam gain 30" "cam exposure 1200"
```

Writes the JPEG plus a PNG, and reports resolution, luma min/max/mean/std, and
Laplacian variance (a focus/detail proxy). Frame rate and byte counts are not
evidence of a working camera — a sensor can stream a perfectly timed grey
rectangle — so always look at the decoded pixels.

```
py -3.11 tools/knob_effect.py COM8
```

Sweeps exposure and gain and **fails** unless the measured luma actually moves:

```
exposure sweep (gain fixed at 0 so only exposure varies):
  exp_low:  3042B  mean luma 10.77  std 3.03
  exp_high: 2408B  mean luma 11.85  std 3.07
gain sweep (exposure fixed so only gain varies):
  gain_low:  2387B  mean luma 11.46  std 3.05
  gain_high: 8104B  mean luma 14.77  std 8.07
PASS exposure moves the image: 10.77 -> 11.85
PASS gain moves the image: 11.46 -> 14.77
```

## Notes

- A UART grab is slow by nature: base64 over 115200 baud moves ~11 KB/s, so a
  VGA frame takes most of a minute. Use `cam res qvga` when sweeping.
- Opening the port toggles DTR/RTS, which the CH343 auto-reset circuit turns
  into a board reset. The tools wait for the `camtest>` prompt before sending;
  anything written during the ~1.6 s boot is eaten by the bootloader.
- Windows keeps a CH343 handle for a few seconds after a process exits, so a
  fresh open can hit `PermissionError` with nothing actually holding the port.
  The tools retry rather than guessing which process to kill.
- `cam stats` showing `started=1` but `transfers=0/0` means UVC is up and
  waiting for a host — i.e. **the OTG cable is not plugged in**. Confirm with
  the absence of a `VID_303A` USB device on the host.
- With the IR filter removed, AWB chases the IR and colour wanders between
  runs. For comparable captures pin it: `cam wb 0` and a fixed `cam gain`.

## Tests

```
python3 test/b64_check.py                     # no hardware needed
py -3.11 test/reconnect_check.py              # supervisor state machine
py -3.11 test/replug_check.py                 # REAL USB disconnect
```

`b64_check.py` lifts `emit_base64` straight out of `cam_console.c`, compiles
it, and compares against Python's `base64` for every tail length and
line-flush boundary. A tail-padding bug produces a JPEG that still decodes but
with a corrupt final block — the kind of thing that gets blamed on the sensor.

`replug_check.py` needs the web UI running and connected. It reboots the board
through the UI's own console endpoint, which drops it off the USB bus and
re-enumerates it — a genuine unplug as far as the host is concerned, with no
admin and no cable pulling. It then checks the UI notices, recovers, **and**
that frames are advancing again, because "connected" alone can be true while
DirectShow replays a stale image.

Prefer it over `reconnect_check.py`: the fake-capture test passes even when
disconnect detection is completely broken, because it fakes the one behaviour
that actually matters.

## Why disconnect detection looks over-engineered

It isn't. Measured on this rig, after the board left the USB bus, DirectShow's
`read()` kept returning **`ok=True` for 40+ seconds** (174 successes, 2
failures), handing back the same stale frame. An empty-read counter never
fires, so the obvious implementation leaves the UI frozen forever.

Two signals do change, and both are used:

- each `read()` starts taking ~1 s instead of ~40 ms
- the board's serial port disappears from the port list

With both removed, `replug_check.py` fails with *"UI never noticed the
disconnect"* — which is exactly the bug that made the first two attempts at
this look fine in testing and fail on the bench.
