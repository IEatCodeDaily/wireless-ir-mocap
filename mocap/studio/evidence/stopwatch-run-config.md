# Stopwatch run: known-good configuration

Firmware **f846223e9cb80278** on nodes 0, 2, 3.

## Use 720p, not 480p

| resolution | status |
|---|---|
| **hd (1280x720)** | **READY** - 253-255 distinct luma levels, 0% blown, monotonic exposure |
| qvga (320x240) | works (145-195 levels) but too few pixels for a stopwatch |
| vga (640x480) | **BROKEN** - see below, do not use |

## Settings

```json
{
  "resolution": "hd", "transport": "udp", "synchronized": true,
  "capture_fps": 10, "prefer_jpeg": true,
  "exposure_lines": 600, "gain": 24,
  "white_balance": 1, "jpeg_quality": 12
}
```

Exposure is in sensor ROWS and must stay below VTS (744 at VGA/720p), so 600 is
near the ceiling. Gain, not exposure, is the lever for brightness here:

| exposure | gain | luma | distinct | blown |
|---|---|---|---|---|
| 400 | 8 | 57.2 | 255 | 0% |
| 400 | 16 | 82.4 | 243 | 0% |
| 600 | 24 | **98.5** | 251 | 0% |

Per-camera exposure/gain is set in the Studio camera page; identical modules
differ ~10% in luma, so expect to trim each node individually.

## Cadence: prefer 30 fps over 10

Frames discarded by the FREX trigger matcher, measured at 720p:

| cadence | discard |
|---|---|
| 5 | 47% |
| 10 | 53% |
| 20 | 46% |
| 24 | 12% |
| **30** | **1%** |
| 40 | 46% |
| **60** | **0%** |

The sensor runs at `max(cadence * 2.5, 60)` clamped to 120; discard spikes when
that ratio sits near an integer. 30 and 60 fps land off the beat and waste
almost nothing. Bandwidth still applies - 720p at 60 fps across 3 nodes exceeds
the ~1 MB/s fleet budget, so 30 is the practical choice.

## Orientation

`hmirror=1, vflip=0`, proven on pixels rather than registers: capturing the
same scene at hmirror 0 and 1 and differencing gives mean |diff| 23.87 as-is
but 4.07 once one is flipped. Text in a delivered frame now reads left-to-right.

A runtime `cam orient` does NOT survive a preview reconfigure - the driver
reapplies its default on every `camera_start`, so the default is what matters.

## Known blockers for readability

The rig currently produces underexposed, soft, noisy frames with heavy veiling
glare. A green status LED in view renders as a ~40px bloom, meaning the lens
blur circle already exceeds a stopwatch digit. Before the run:

- focus each lens at the stopwatch distance
- add ambient light so gain can come down (gain 24 is noisy)
- fill more of the frame with the stopwatch
- clean the lenses - the haze is real and kills local contrast

These are physical, not configuration: no exposure or JPEG setting fixes them.

## VGA (480p) is broken - do not use

At matched settings VGA carries almost no image information:

| resolution | bits/pixel | distinct luma levels |
|---|---|---|
| vga | 0.392 | **12** |
| qvga | 0.416 | 195 |
| hd | 1.417 | 239 |

VGA and QVGA have nearly the same bitrate budget, but VGA resolves 12 levels
against QVGA's 195, so the content is destroyed before encoding. Exposure is
also non-monotonic at VGA (luma 155, 93, 253, 238, 253, 219 for exposures 20,
30, 40, 50, 60, 75) and `distinct` never exceeds 30 at any exposure.

Partly improved by binding the FREX trigger for synchronized JPEG
(GRAB_WHEN_EMPTY, previously grayscale-only): before, frames alternated between
two discrete states (14766 B / luma 253 / distinct 1, and 15216 B / luma 190.4
/ distinct 21); after, 8 of 10 agree at luma 219.4 +/- 0.2. The residual fault
is not a stale buffer - two identical-size white frames had different SHA256
hashes, so they are freshly captured.
