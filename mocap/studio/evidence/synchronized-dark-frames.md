# SUPERSEDED - the cause was a firmware register bug, not FREX

**Read `exposure-register-split.md` first.** The dark synchronized frames
documented below were caused by `camera_set_exposure_rows()` writing the
exposure field with the wrong bit split, storing rows * 256 instead of
rows * 16. Exposure was therefore uncontrollable in BOTH modes; the
measurements below correctly recorded the symptom but the conclusion drawn
from them - that FREX cannot expose in rolling-shutter mode - was wrong.

After the fix (firmware `3130e4065719917a`), synchronized mode reaches
luma 64-65 against free-running's 8.5-29 on the same scene. It is no longer
the dark mode; it is the brighter one.

What survives from below: the cross-camera alignment numbers (0.013-0.071 ms
median spread), which were measured independently of exposure.

The datasheet quote about rolling shutter and FREX is still accurate as a
quote, but it did not explain this symptom. Exposure in synchronized mode
now responds, though not smoothly - luma steps 7.8 / 7.8 / 65.2 at 50 / 150
/ 400 rows rather than scaling linearly, so FREX does appear to gate the
integration window in some way. That is open and not yet characterised.

---

# Why synchronized capture is dark: FREX cannot expose in rolling-shutter mode

Measured 2026-09-20, firmware `3389820898c32014`, well-lit room, four nodes.

## Symptom

Synchronized mode is roughly 5x darker than free-running on the same scene,
with some regions at the black floor, and it flickers. Free-running is clean
and stable.

Row bands, top to bottom, same scene and settings:

    free-running  mean 28.8   [14.2, 40.7, 41.0, 41.5, 37.8, 26.8, 17.9, 10.4]
    synchronized  mean  5.4   [ 4.0,  4.0,  4.1,  5.4,  8.3,  6.6,  7.2,  4.0]

4.0 is the black-level pedestal. Those bands contain no scene at all, which is
why parts of the image are simply missing rather than merely dim.

## It is not the registers

Read live from the sensor in both modes, same tuning:

| register | free-running | synchronized |
|---|---|---|
| 0x3500-02 exposure | 0x012c00 (300 rows) | **0x012c00 (300 rows)** |
| 0x350a/0x350b gain | 0x00 / 0xff | 0x00 / 0xff |
| 0x380e/0x380f VTS | 744 | 744 |

**Identical exposure and gain, 5x different brightness.** Only three registers
differ (0x3016, 0x3018, 0x3709), and restoring each to its free-running value
one at a time changes nothing:

    sync baseline            mean 5.38
    0x3018 0xfc -> 0xff      mean 5.40
    0x3016 0x02 -> 0x00      mean 5.42
    0x3709 0x10 -> 0x12      mean 5.40

So the cause is dynamic - something that happens per frame - not static
configuration.

## It is FREX, demonstrated causally

Toggling FREX on a running node, nothing else changed:

    FREX mode1 (0x3B07 = 0x09)   mean 5.51
    FREX off   (0x3B07 = 0x00)   mean 7.95
    FREX mode1 (0x3B07 = 0x09)   mean 5.48

Reversible and repeatable: FREX is actively darkening the image.

## The mechanism

`sync_capture.c` acknowledges that the sensor free-runs *and* is FREX-triggered
at the same time, and selects between the two by latency:

> FREX Mode 2 triggers a fresh exposure via I2C, but the sensor also keeps
> producing free-running frames. With fb_count=1, fb_get() may return either
> type. We detect the FREX-triggered frame by its deterministic ~5ms latency

Two rules gate acceptance (around line 571):

    reject latency_us < 0                      /* started before the trigger */
    reject latency_us > period + 20 ms         /* missed its slot */

`capture_us` timestamps the *start* of integration. A well-exposed frame begins
integrating well before its data is ready - so on a rolling-shutter sensor a
correctly exposed free-running frame has **negative** latency against the
trigger and is rejected by the first rule. Only FREX-triggered frames survive.

And per the datasheet, section 4.10.2:

> When in rolling shutter mode, the strobe function and this FREX/shutter
> control function do not work at the same time.

The OV5640 is a rolling-shutter part and the rig streams rolling-shutter JPEG,
so the FREX exposure registers (0x3B01/04/05) are inert - confirmed by writing
them directly across a 30x range with no effect. The surviving frames are
therefore exposed for whatever brief, fixed window the hardware gives, which
no software setting can extend.

This single mechanism accounts for every symptom:

- **flat response to exposure** - the window is set by FREX, not by 0x3500-02
- **5x darker** - that window is much shorter than a 300-row exposure
- **dark bands** - rows read out before their integration completed
- **flicker** - which candidate frame wins the latency test varies per tick
- **gain still works** - gain is applied at readout, after integration
- **no frame at exposure 300** - long exposures push latency past the ceiling
  and every candidate is rejected

## What synchronisation itself is worth

Worth separating from the above, because it does work. Cross-camera spread of
`capture_us` on a shared trigger tick:

| resolution | median | p90 | max |
|---|---|---|---|
| 720p | 0.071 ms | 0.304 ms | 2.922 ms |
| VGA | 0.013 ms | 0.205 ms | 0.307 ms |

Free-running produces only 1 shared tick against 96-98, so the cameras
essentially never expose together. The triggering is sound; it is the exposure
that the current approach cannot deliver.

## The options

1. **Add IR illumination and keep FREX.** A short fixed exposure is the
   correct operating point for retroreflective markers on a dark field. This
   turns the limitation into the intended design and needs no code. Best
   option if the rig is used as designed.

2. **Drop FREX, synchronise by timestamp selection instead.** Let the sensor
   free-run with a real exposure and pick, per trigger tick, the frame whose
   integration *midpoint* is closest to the tick - accepting negative
   latencies, which the current rule wrongly rejects. Exposure control and
   image quality come back; alignment becomes as good as the frame rate
   allows, roughly +/- half a frame period rather than 71 us, unless the
   cadence is locked to the trigger. A real engineering trade, not a bug fix.

3. **Leave rolling-shutter mode so FREX genuinely gates integration.** What
   the datasheet actually requires. A large firmware change with no obvious
   support in the esp32-camera JPEG path, and unnecessary if option 1 is
   available.

Option 1 is the cheapest and matches the rig's purpose. Option 2 is the right
answer if the rig must work in a lit room with no IR source. The choice
depends on how the thesis intends to demonstrate the system, so it is not
mine to make unilaterally.
