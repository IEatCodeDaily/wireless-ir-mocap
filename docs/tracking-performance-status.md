# Tracking pipeline: status, architecture, and what was tried

Date: 2026-09-17. All numbers below are measured on the live fleet, not estimated.

## 1. Headline state

| Metric | Session start | Now |
|---|---|---|
| VGA tracking rate | 12.0 fps | **34.8 fps** |
| QVGA tracking rate | 20.1 fps | 39.6 fps (unusable, see §6) |
| grab stage | 44.4 ms | 70 us |
| detect stage | 20.4 ms | ~15 ms |
| markers/frame, nodes 0+1 | 1.00 | 1.00 |
| capture_fail | 0 | 0 |

Current firmware build on all three camera nodes: `864179aae9dd740d`.
Working tree is clean of experimental code; every failed experiment was reverted.

## 2. Architecture

```
  3x ESP32-S3 + OV5640 camera nodes (ids 0, 1, 3)
  1x ESP32-S3 FTM responder        (id 2, no camera)
        |
        |  FTM ranging -> per-node clock model (drift ~1.2 ppm, resid sigma < 4 ns)
        |  IRP1 centroid packets, UDP :7777
        v
  Rust Studio server (axum, :3001)
        |  mocap-io crate: discovery, serial/net console, IRP1 decode,
        |                  3D estimator, calibration, recording
        v
  Vite/React frontend (served by the same binary)
```

Ports: centroids 7777, discovery 7778, MLAN 7779/7780, node camera TCP 8080,
node health 8082, Studio HTTP 3001.

### On-node tracking loop (`live_track.c`)

```
wait_next_slot(shared clock)  ->  FREX trigger  ->  grab  ->  detect  ->  send
```

- Format is **raw Y8** (`PIXFORMAT_GRAYSCALE`), 640x480x1 = 307,200 B/frame.
  Deliberately not JPEG: compression displaces centroids.
- Two framebuffers (`s_raw_sync_buffers = 2`): the sensor fills frame N+1 while
  the detector scans N. This is why `grab` reads 70 us -- it is a dequeue, not a
  wait. The readout cost did not disappear, it moved off the critical path.
- The detector is a SIMD (PIE) dark-pixel skip pass, then connected components,
  then centroid. `threshold=180`, `min_area=1`, `border=4`.
- Each packet carries `capture_us`, the frame's own capture timestamp converted
  to hub clock. The estimator groups observations by that timestamp within
  `sync_window_s = 0.02`.

### Timing chain

XCLK 20 MHz -> VCO 640 MHz -> SYSCLK 64 MHz -> **PCLK 32 MHz**, SCLK 80 MHz.
PSRAM runs at **80 MHz** (octal).

## 3. UDP streaming: works at every resolution

Re-tested by **decoding** frames and measuring real luminance. An earlier pass
averaged raw JPEG bytes, which says nothing about brightness — that is how the
black-preview bug was missed.

### The 240p/480p black-preview bug (fixed, `c7273af`)

Root cause: the preview PLL chose **VCO 800 MHz for QVGA/VGA but 560 MHz for
HD**. A faster sensor clock shortens the row period, and OV5640 exposure is
counted in row periods, so the low-resolution previews were starved of light
while HD — the only mode already on 560 — stayed correctly exposed.

Measured on node 0, same scene, decoded luminance 0-255:

| mode | VCO 800 (old default) | VCO 560 (fix) |
|---|---|---|
| 480p | mean **7.0**, 38 distinct values | mean **139.5**, 256 distinct |
| 240p | mean 15.8 | mean **62.9**, 255 distinct |

Fleet after the fix, all three camera nodes:

| mode | node 0 | node 1 | node 3 |
|---|---|---|---|
| 240p JPEG | 162.9 | 164.6 | 35.9 |
| 480p JPEG | 145.6 | 139.6 | 145.7 |
| 720p JPEG | 157.7 | 155.4 | 156.7 |

**Node 3 now answers on every resolution**, where before it only responded at
720p — its apparent "error" was this same bug plus USB console log lines
interleaving into HTTP replies.

Note there were two instances of this same root cause. The short-line HTS
starvation (HTS 1556 collecting 1.83x less light) was already fixed and is
documented in-source; HTS now reads 2644 on all modes. The VCO half was the
remainder.

### Current status

| resolution | format | result |
|---|---|---|
| QVGA | raw Y8 | works — 76,825 B (76,800 px + 25 B header) |
| QVGA / VGA / HD | JPEG | **all work, correctly exposed** |
| VGA / HD | raw Y8 | refused by design (307 KB/frame fragmentation limit) |

The guard at `main.rs:1930` fires on `!config.prefer_jpeg`. Note the API reads
the **`prefer_jpeg: true`** flag, not a `color` string — sending
`color: "mjpeg"` falls through to the raw-Y8 branch and gets refused.

### Blinking horizontal bar: not in the captured frames

Checked by sampling 6 consecutive frames per node and comparing per-row means,
both within a frame (banding) and at the same row across frames (flicker):

| node / mode | within-frame spread | across-frame swing |
|---|---|---|
| node 0, 480p | 102.8 | **1.0** |
| node 1, 240p | 112.8 | **1.3** |

The large within-frame spread is a smooth top-to-bottom gradient
(159 -> 194 -> 91), i.e. real scene lighting. The across-frame swing is ~1 LSB,
so **nothing in the captured data blinks**.

That points at the display/render path or at something outside the capture
(mains beat against a live viewfinder refresh) rather than the sensor stream. If
the bar is still visible after this fix, the next step is to capture a burst at
a known wall-clock rate and look for a beat frequency, not to change sensor
timing.

Worth re-checking now that the VCO fix has landed, since the old 800 MHz clock
gave a much shorter row period and would beat against 50 Hz lighting far more
readily.




## 4. The 34 fps ceiling, explained

> Superseded 2026-10-18 by `ftm-camera-timesync-dataset/campaign-2026-10-17/fps-ceiling`:
> with `vskip 4` + `lowlat` (build 842af0eb) all four cameras hold 40 fps with 98.4 % complete
> slots, and shortening VTS does not move the cliff (the frame-ready time binds, not the
> sensor period). The numbers below are the pre-optimization build.

```
frame period = HTS * VTS / SCLK = 2060 * 984 / 80 MHz = 25.34 ms = 39.5 fps
```

Every `interval_min` sample taken this session landed in **25.30-25.57 ms**, so
the formula predicts the hardware exactly. `interval_min` comes from the
sensor's own capture timestamps, independent of loop timing.

Why 35 and not 39.5: paced tracking at 35 fps is a 28.6 ms slot, which clears
the 25.34 ms sensor period. Requesting 40 fps is a 25.0 ms slot, which falls
*under* it -- every slot is missed and the loop collapses to a ~20 fps
subharmonic. Measured sweep on node 0:

| target | measured | skipped slots |
|---|---|---|
| 35 | 34.51 | 6 |
| 36 | 35.58 | 2 |
| 37 | 24.53 | 284 |
| 38 | 24.91 | 295 |
| 40 | 19.69 | 454 |

**Only ~15% of the frame period is active pixels.** HTS 2060 carries 640 px
(3.2x), VTS 984 carries 480 rows (2.05x). The rest is blanking. That is where
the time goes, and it is also why the sensor looks slow for its pixel count.

PCLK is already at 40 MHz, the documented ESP32-S3 DVP maximum, so the clock
side has no headroom left.

### Measurement discipline note

Timing registers must be read with previews **stopped**. A running UDP/TCP
preview reprograms the sensor: I once read `HTS 2644 x VTS 744` and reported it
as the tracking envelope, but that was the preview's. Correct tracking envelope
is 2060 x 984.

## 5. What worked (all committed)

| # | Change | Effect | Commit |
|---|---|---|---|
| 1 | VGA PCLK boost: removed a QVGA-only gate, VCO 400 -> 640 | 12.0 -> 14.9 fps | `721cdb8` |
| 2 | Dropped a redundant full-frame PSRAM rescan in the detector | detect 20.4 -> 10.8 ms | `721cdb8` |
| 3 | Resolution-aware paced rate (`paced_tracking_fps`) | removed 600+ skipped slots | `140a2bf` |
| 4 | PSRAM 40 -> 80 MHz | QVGA +48%, VGA detect -42% | (sdkconfig) |
| 5 | Two Y8 framebuffers (`syncbufs=2`) | grab 27.7 ms -> 70 us, **+40%** | `010972c` |
| 6 | Stride-4 zero-detection peak scan | detect 16.0 -> 15.2 ms | `4db0430` |
| 7 | `/api/camera/tune` (live sensor tuning, no stream restart) | apply is instant | `8984a14` |
| 8 | Serial deadline + strobe-log readback fixes | fleet start reliable | `022855c` |
| 9 | Diagnostics backlog + resizable drawer | see §8 | `244705d` |
| 10 | `cam rawexp` (real AEC row count) | measurement tool | `47800c0` |

### The syncbufs decision, and why I reversed it

Two buffers were initially rejected on a sync argument: the frame is one slot
older, so cadence phase went 4.4 -> 35.4 ms.

That was the wrong metric. The packet carries `capture_us` and the estimator
groups by that within a 20 ms window, so a *uniform* lag cancels. What matters
is inter-camera **spread**:

```
bufs=1 spread: 20.12, 20.26, 20.12, 20.14 ms  -> 4/4 runs MISS the 20 ms window
bufs=2 spread:  0.02,  0.15,  0.05,  0.09 ms  -> 0/4
```

Two buffers are both faster *and* better synchronised. With one buffer a node
that latches into the slow-grab phase captures a whole slot later than its
peers; two buffers give every node the same constant lag.

Validated against double-counting three ways: server-side packet count exactly
2.00x (1049 -> 2100 in 20 s) with `sequence_gaps = 0`; sensor-reported interval
28.6 ms implying 34.95 fps vs 34.69 measured; and a fleet run at 34.8 fps/camera.
The server rejects any non-newer sequence, so duplicates would *lower* the count.

## 6. What did not work (all reverted, with reasons)

Everything here was measured and then backed out. None of it is in the tree.

### Sensor envelope / frame period

| Attempt | Result |
|---|---|
| **VTS trim, naive** (`0x380e/0x380f` = 700) | Killed DVP entirely, `live: []`, zero frames |
| **VTS trim, corrected** (clamp exposure, `0x3212` group write) | Write *accepted* idle (`vts=700 exposure_rows=696`), but see below |
| **Vertical ROI** via `set_res_raw`, two variants | Hung the node twice, ~30 s recovery each |
| **Y8 turbo envelope** (lift the `s_is_gray` gate) | Node crashed and rebooted, uptime reset to 8 s |
| **HTS trim** | In-source note: costs 1.83x brightness, caps peak at ~133 |

The corrected VTS attempt is the interesting one, because research explained the
original failure: **the OV5640 requires `exposure < VTS`**. Auto exposure sits at
885 rows, so VTS 700 means the shutter never closes. OpenMV's driver writes VTS
*inside* its exposure routine for exactly this reason.

With exposure clamped first and both registers latched through a `0x3212` group
write, the sensor accepts it and the node survives. But it still cannot be used:

1. Applied during the DVP profile -> `camera_apply_tuning()` runs afterwards,
   restores auto exposure, VTS snaps back to 984.
2. Applied after tuning -> kills DVP during init.
3. Applied to a running loop -> refused by `camera_sensor_mutation_begin()`
   (returns ERR); the loop continues untouched at 34.59 fps.

Making this work needs `live_track`'s profile/tuning/timing order restructured.
That is a real refactor for roughly 4 fps.

### Other falsified hypotheses

- **JPEG is faster** -- no. Measured on the same board: Y8 VGA `2060x984 = 25.34 ms`
  vs JPEG QVGA `1896x984 = 23.32 ms`. **5% apart.** The historical "60 fps UDP"
  came from the turbo *envelope* (800x500), never the format.
- **PSRAM read latency dominates detect** -- no. Staging each row into internal
  RAM before scanning made it *worse* in 4/4 runs (VGA 15.2 -> 18.2 ms,
  QVGA 6.4 -> 9.3 ms). Reverted.
- **Detect is pixel scanning** -- no. Sweeping threshold 250 -> 60 moves detect
  by under 1 ms. The ~15 ms is inside `centroid_detect` and does not fit a
  `fixed + linear` model.
- **YUV conversion overhead** -- no. `ll_cam.c` lists OV5640 as true Y8,
  `in_bytes_per_pixel=1`.
- **`cam qdiv` 6/7 gives +25%** -- run-to-run variance, not reproducible.
- **Exposure clamping raises the rate** -- no. `exposure_rows` 885 -> 20 left
  grab pinned at 44.4 ms.
- **FREX resync guard** for the bimodal grab race -- made it worse (4/14 slow vs
  2/14) and fired 0 times.

## 7. Still not working

### 7.1 Node 3 barely sees the marker -- blocks extrinsics

Node 3 runs fine (34.9 fps, `capture_fail=0`) and has the **strongest** sensor of
the three (peak 255 at gain 64, vs node 0's 230 and node 1's 136). But it
detected the marker in only **4 frames out of 2024**.

Its camera is provably healthy: the sensor test pattern reads peak 255, and
`cam selftest` passes. So this is aim, occlusion, or the missing IR filter --
physical, not firmware. **This is the top blocker**: extrinsic calibration needs
the same marker on >= 2 cameras simultaneously, and right now only nodes 0 and 1
deliver that reliably.

### 7.2 Gain 64 is required and is not the default

The marker is only detectable at **gain 64**. The measured curve on node 0:

| gain | peak | markers/frame |
|---|---|---|
| 32 | 166 | 0.00 |
| 48 | 210 | 0.19 |
| 64 | 230 | **1.00** |

This is currently applied by hand via `/api/camera/tune` and is **not persisted**.
A fresh fleet start reverts to gain 8 (7.94x) and detects nothing. Worth making
the default, but it should be decided after node 3's optics are fixed, since the
right gain depends on the IR filter being present.

### 7.3 QVGA cannot track

39.99 fps and a shorter `interval_min` (20.5 ms), so binning genuinely shortens
the frame -- but `markers/frame = 0.00` with `peak` pinned at **255 at every gain
from 2 to 64**. Gain has no effect on that path at all. Combined with the earlier
finding that 2x binning puts a real IR marker below 1 px, QVGA is unusable for
tracking regardless of its rate.

### 7.4 Bimodal grab race (latent)

Roughly 2 starts in 14 latch into a slow phase (43 ms grab vs 22 ms) for the
whole session. Two fix attempts were made and both reverted. `syncbufs=2`
appears to mask the inter-camera symptom (spread 20 ms -> 0.05 ms) but the
underlying race is unfixed. Correct variable to instrument next:
`source_interval_us`, not `capture_wait`.

### 7.5 Detect is now the largest stage

~15 ms of a 28.6 ms budget, and not yet attributed. Not pixel scanning
(threshold-independent), not PSRAM latency (row staging made it worse). Needs
profiling inside `centroid_detect` itself.

## 8. Studio / UI fixes this session

**Diagnostics looked frozen.** Root cause: `diagnostics_emit` returned early when
`sender.receiver_count() == 0`, so nothing was recorded unless a drawer happened
to be listening at that instant. Opening the drawer after running commands showed
an empty pane. Now every emit appends to a bounded 300-entry backlog and
broadcasts best-effort on top; `GET /api/diagnostics` serves it so a drawer seeds
itself on open. Verified: 0 at boot, 6 after three commands with no UI attached,
201 rows rendered on reopen. Two tests, negative control confirmed.

**Drawer too small.** Was a fixed `w-80` (320 px). Now drag-resizable with the
width persisted in localStorage, `role=separator` plus arrow keys for keyboard
use. Verified with real CDP mouse input: 703 -> 1003 px by drag, persisted;
ArrowRight steps to 979 px.

That backlog immediately earned its keep -- see §9.

## 9. Two self-inflicted problems worth recording

**A rogue preview session was killing tracking.** For a stretch, the tracking
loop died after 24-64 frames on every node and I misdiagnosed it as a node 0
hardware fault, then as a fleet-wide regression. The diagnostics backlog showed
`mode udp 120 hd free` being sent to the nodes -- an HD UDP preview was tearing
down the tracking session. `POST /api/camera/stop` fixed all three instantly.
Without the backlog those commands were invisible.

**Stale status reads.** I declared node 0's clock dead (`valid=0, inliers=0/0`)
after three restarts. One retry of `status` showed `valid=1, inliers=41/64,
drift 1.185 ppm`. The FTM model rebuilds asynchronously and `status` returns an
empty model during that window. **Always retry before diagnosing a node as
faulty.**

## 10. Recommended next steps, in order

1. **Fix node 3's aim / fit its IR filter.** Blocks extrinsics, worth more than
   any remaining frame rate.
2. **Persist gain 64** (or whatever the filtered optics need) as the tracking
   default, once node 3 is sorted.
3. **Profile `centroid_detect`** -- 15 ms is over half the frame budget and is
   still unattributed.
4. Optional: restructure `live_track` init ordering to make the VTS trim stick
   (~4 fps, real refactor, needs sign-off).

## 11. Reference files

- `firmware/ftm_clocksync/main/camera_capture.c` -- envelopes, PLL, `s_raw_sync_buffers = 2`
- `firmware/ftm_clocksync/main/live_track.c` -- tracking loop, conditional peak census
- `firmware/ftm_clocksync/main/centroid_detector.c` -- SIMD detector
- `firmware/ftm_clocksync/sdkconfig` -- `CONFIG_SPIRAM_SPEED_80M=y`
- `mocap/studio/server/src/main.rs` -- `paced_tracking_fps`, `/api/camera/tune`,
  `/api/diagnostics`, UDP guard at ~1930
- `mocap/studio/crates/mocap-io/src/tracking.rs` -- `sync_window_s: 0.02`
- Skill refs: `references/ov5640-frame-period.md`, `references/tracking-capture-rate.md`,
  `references/node-hardware-variation.md`, `references/ir-tracking-capture-faults.md`
