# Stopwatch run: known-good configuration

Firmware **0f2855c73047e8c1** on nodes 0, 2, 3.

## Resolution: use 480p, not 720p

720p does not fit the radio when all three nodes stream at once. Frames are
captured fine and then discarded at the Wi-Fi driver - the node reports
tx_drop exactly equal to send_errors with errno 12 (ENOMEM) and queue_failed=0,
so it is driver buffer exhaustion, not the frame queue and not the byte pacer
(raising the pacing budget from 1 MB/s to 3 MB/s changed nothing).

Frames lost in transmit, three nodes streaming together, 10 s windows:

| config | lost (32 TX buffers) | lost (64 TX buffers) |
|---|---|---|
| 720p @ 30 | 33.6% | **3.8%** |
| 720p @ 15 | 25.4% | 8.3% |
| 720p @ 10 | 8.3% | - |
| **480p @ 30** | **0.0%** | **0.0%** |

The fix was CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM 32 -> 64 (plus TX_BA_WIN
6 -> 16). A 720p frame fragments into 29 UDP datagrams, so at 32 buffers a
single frame occupied 91% of the pool and the next was refused mid-drain;
480p needs 11 and never hit the wall. After the change send_errors went 325
-> 0 and send_retries 3594 -> 0 on node 0.

Raising the byte pacer from 1 MB/s to 3 MB/s beforehand changed nothing,
which correctly ruled it out: at a measured 20.1 kB/frame, 720p@30 is
0.62 MB/s per node, comfortably inside the 1 MB/s budget.

Each node drops DIFFERENT frames, so the preview jumps between temporally
distant images with independent brightness - measured as uncorrelated luma
swings across tiles (pairwise correlation -0.03, 0.08, -0.11) with zero black
frames. That is the reported flicker. It is not exposure: AEC was already off
with exposure=300 gain=16 confirmed live on all three nodes.

480p at 30 fps remains the stopwatch configuration - it is the only setting
measured at exactly 0% loss. 720p at 30 is now usable at 3.8% loss if the extra
detail is worth it.

| resolution | distinct luma levels, synchronized | verdict |
|---|---|---|
| vga (640x480) | 254-256 | **use this** |
| hd (1280x720) | 229-249 | image quality fine, does not fit the radio |
| qvga (320x240) | 202-217 | too few pixels for a stopwatch |

Full matrix passes 18/18 (3 nodes x 3 resolutions x free/synchronized).
Synchronized now scores at or above free-running everywhere, which is the
expected ordering: it controls exposure explicitly instead of letting the
sensor free-run.

## Settings

```json
{
  "resolution": "vga", "transport": "udp", "synchronized": true,
  "capture_fps": 30, "prefer_jpeg": true,
  "exposure_lines": 300, "gain": 16,
  "white_balance": 1, "jpeg_quality": 10
}
```

Exposure is in sensor ROWS. In synchronized mode FREX owns the shutter and the
value is clamped to 400 rows, which keeps it inside the smallest VTS (500 at
QVGA, 744 at VGA/720p) so the shutter always closes before the next readout.

Gain, not exposure, is the brightness lever here:

| exposure | gain | luma | distinct | blown |
|---|---|---|---|---|
| 400 | 8 | 57.2 | 255 | 0% |
| 400 | 16 | 82.4 | 243 | 0% |
| 600 | 24 | 98.5 | 251 | 0% |

Per-camera exposure/gain lives on the Studio camera page. Identically-tuned
modules still differ ~10% in luma, so expect to trim each node individually.

## Cadence: use 30 fps, not 10

Frames discarded by the FREX trigger matcher, measured at 720p:

| cadence | discard |
|---|---|
| 5 | 47% |
| 10 | 53% |
| 20 | 46% |
| 24 | 12% |
| **30** | **1%** |
| 40 | 46% |
| 60 | 0% |

The sensor runs at `max(cadence * 2.5, 60)` clamped to 120; discard spikes when
that ratio sits near an integer. Confirmed live on hardware: at 10 fps the
nodes report stale 265 vs frames 145, at 30 fps that inverts to frames 198 vs
stale 97. 60 fps also lands clean but 720p x 3 nodes exceeds the ~1 MB/s fleet
budget there, so 30 is the practical choice.

## Orientation

`hmirror=0, vflip=1`.

Established by capturing all four combinations and testing each against the
(0,0) reference for identity / H flip / V flip / 180 rotation:

| setting | measured transform |
|---|---|
| h=0 v=0 | identity |
| **h=0 v=1** | **V flip** |
| h=1 v=0 | 180 rotation |
| h=1 v=1 | 180 rotation |

`hmirror=1` applies a 180 rotation on this module, not the horizontal flip its
name suggests, so setting it trades a mirrored picture for an upside-down one.

Judge uprightness on gravity cues, never by reading text: the room is dim and
letterforms were misread twice. Objects rest on a glossy shelf with their
reflections BELOW them only at vflip=1; at vflip=0 the shelf sits at the top of
the frame with items hanging from it and reflections above, which gravity
forbids.

A runtime `cam orient` does NOT survive a preview reconfigure - the driver
reapplies its default on every `camera_start` - so the firmware default is what
matters.

## Recording

Start from the record toggle on the camera, intrinsic, extrinsic or tracking
page; play back at **/recordings**. Files land in `MOCAP_RECORDING_DIR/rerun`
and are served at `/recordings/rerun/<name>`.

The viewer is `@rerun-io/web-viewer` bundled into the frontend, NOT the hosted
app.rerun.io. The hosted one cannot work: it is HTTPS while the studio is plain
HTTP on 127.0.0.1, and browsers refuse HTTPS->HTTP subresource fetches
regardless of CORS headers.

A blank viewport usually means an empty recording rather than a viewer fault -
check with `py -3.12 -m rerun rrd print <file>`, which reports the chunk count.

## Two firmware faults this configuration depends on

Both were synchronized-mode only, which is why free-running looked healthy
while synchronized did not.

**FREX exposure was never set.** All four `frex_sync_enable()` call sites
passed 0, and the helper only writes the exposure registers when non-zero, so
the sensor kept its reset default of 1024 Tlines - longer than the entire frame
period. The operator's `exposure_lines` was being ignored outright, which is
why it behaved non-monotonically in synchronized mode.

**VGA ran at a pixel clock it cannot sustain.** The high-rate path forced the
PLL to ~1.71x the driver default. 720p tolerates it (near-1:1 readout of the
binned array); VGA also runs the ISP downscaler 2623x1951 -> 640x480 and cannot
retire a line in time, so the DVP repeated lines. The symptom was vertical
striping - constant rows, varying columns - measured as stddev of row means vs
column means: row 1.06 / col 21.74, with only 17 distinct luma levels. VGA now
keeps the driver PLL and measures 254-256 levels.

## Physical setup still matters

Configuration cannot fix optics. Before the run:

- focus each lens at the stopwatch distance
- add ambient light so gain can come down
- fill more of the frame with the stopwatch
- clean the lenses

A status LED in view blooming to ~40px means the blur circle already exceeds a
stopwatch digit.
