# Camera configuration knob audit

Measured on four nodes, firmware `3f96e3c7b70552a0`, 2026-09-20.

Method: sweep one knob across its range with the rest held fixed, decode the
delivered JPEG and measure the quantity that knob is supposed to move. A knob
that does not move its quantity is worse than a missing knob, because it
invites tuning against a control that is not connected.

## Verdicts

| knob | effect measured | verdict |
|---|---|---|
| `resolution` | 320x240 / 640x480 / 1280x720 | **works** |
| `capture_fps` | delivered rate tracks the request | **works** |
| `gain` | luma 4.08 -> 5.08 over gain 1 -> 31 | **works, but see below** |
| `exposure_lines` (free-running) | luma 4.6 -> 5.3 -> 10.1 over 100 -> 900 | **works** |
| `exposure_lines` (synchronized) | luma 5.00 -> 5.00 -> 5.00 over 100 -> 900 | **NO EFFECT — open bug** |
| `white_balance` | `0` is rejected by the API with HTTP 400 | **partially broken** |
| `jpeg_quality` | not isolated this round (frame starvation) | unverified |

## The synchronized exposure bug

In synchronized mode the shutter is owned by FREX, not by the AEC registers.
`frex_sync_enable()` writes the requested row count to 0x3B01/0x3B04/0x3B05,
and those addresses are correct against the datasheet (FREX EXPOSURE
[23:16]/[15:8]/[7:0], unit Tline). The plumbing from the UI down to that call
is also correct: `frex_exposure_lines()` reads the live tuning and clamps to
400 rows.

Yet luma does not move at all across a 9x sweep, while the same sweep in
free-running mode moves it 2.2x. Gain still works in synchronized mode
(4.08 -> 5.08), so the sensor is integrating and the readout path is fine —
only the shutter *length* is not ours to set.

That points at FREX Mode 2 not actually gating integration on this module:
the sensor keeps rolling-shutter integration at whatever its own timing
dictates, and the FREX exposure register is inert. Not yet root-caused.

Implication for the thesis: **do not report synchronized-mode exposure as a
controlled variable.** It is currently a fixed unknown. Free-running exposure
is controllable and can be reported.

## A real bug found and fixed on the way

`set_aec_value()` in esp32-camera writes its argument straight into
0x3500[3:0]:0x3501[7:0]:0x3502[7:4], which the OV5640 reads as exposure in
*sixteenths* of a row. Passing a row count therefore exposed 16x too briefly —
requesting 100 rows read back as 6. The same function clamps against 0x380e
(VTS) in those sixteenth units, so at VTS 744 every request above 46 rows was
silently truncated.

Fixed in `camera_set_exposure_rows()`: convert rows to sixteenths, clamp in
rows with a two-row margin so exposure ends before the frame does. This did
not fix synchronized mode (FREX owns that shutter) but it did fix
free-running, where the sweep now responds.

## Reconfigure latency — the "janky" behaviour

`POST /api/camera/configure` returns in **117-725 ms**, but the first frame
does not arrive for **3.1-3.9 s**, and one attempt in four timed out entirely
at 25 s. The delay is firmware-side sensor reinitialisation, not server-side
sleeps.

The API therefore reports success while the rig is still dark. Any UI that
trusts the response — and ours does — will show stale or missing frames for
several seconds and look broken. This is the most likely source of the
reported jankiness, and it is an API contract problem rather than a sensor
one: `configure` should not be considered complete until a frame has been
delivered under the new profile.

## Settings persistence

Checked and currently correct:

- `validCameraSettings` falls back **per field**, so one bad stored field no
  longer discards the whole record (this was a real bug, fixed earlier).
- The save effect is gated on `settingsLoaded`, so the restore cannot be
  overwritten by a default-valued draft before it lands.

## Noise floor

At the ambient level of these measurements, luma sits at ~4-5 of 255 with
p50=4, p99=6 and roughly 2000 pixels saturated at 255. Gain 31x moves the mean
by one count, which means almost all of that 4 is black-level pedestal rather
than signal. For IR marker work this is the correct operating point — a dark
field with sparse bright blobs — but it does mean **mean luma is a poor health
metric here**, and per-blob peak and area should be used instead.
