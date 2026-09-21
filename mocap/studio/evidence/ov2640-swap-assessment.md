# RESOLVED - lens swapped, sensor kept

The OV5640's IR-cut filter turned out to be bonded to the LENS, not the
sensor die. The fix was therefore mechanical and needs no firmware change:
buy OV2640 modules, remove the IR-cut filter from THEIR lenses, and screw
those lenses onto the OV5640 sensors.

**Nodes 2 and 3 now carry IR-pass lenses on OV5640 sensors.** FREX Mode 2
and the measured 13-71 us synchronisation are fully preserved - none of the
concerns below apply, because the sensor never changed.

Verified 2026-09-21, node 2 (swapped) against node 0 (stock), identical
settings:

| exposure / gain | node 0 stock | node 2 IR-pass |
|---|---|---|
| 200 / 8 | luma 60.4, 234 px >200 | luma 92.9, **3358 px >200** |
| 40 / 4 | luma 77.6, 306 px | luma 95.1, 2228 px |
| 15 / 2 | **luma 7.4**, 47 px | **luma 95.6**, 1442 px |

At exposure 15 / gain 2 the stock lens collapses to the noise floor while
the IR-pass lens still reads 95.6 - a 13x difference, in exactly the short
exposure a marker rig runs at. A visual check of that frame reports two
saturated point sources that are invisible to the stock camera and calls it
"the signature giveaway of a filterless (IR-sensitive) camera".

The FREX sensor guard added alongside this assessment stays in - it is
correct defensive code regardless, and would catch a genuine sensor swap.

---

# OV2640 swap: what works, what breaks

Assessment 2026-09-21, before any code changes.

## The finding that matters

**OV2640 cannot do I2C-triggered synchronized capture.** The entire
synchronized mode in this rig depends on OV5640's FREX Mode 2, which starts an
exposure by writing register `0x3B08` over I2C — no extra wiring.

OV2640's frame exposure mode is **pin-driven only**. From the datasheet
(section "Frame Exposure Mode Timing"):

> The frame exposure pin, FREX (pin B2), is the frame exposure mode enable pin
> and the EXPST_B pin (pin A2) serves as the sensor's exposure start trigger.
> When the external master device asserts the FREX pin high, the sensor array
> is quickly pre-charged and stays in reset mode until the EXPST_B pin goes
> low... After the FREX pin is pulled low, the video data stream is then
> clocked to the output port.

Two consequences:

1. **Two extra GPIOs must be wired** from the ESP32-S3 to the module's FREX and
   EXPST_B pins. The pin presets in `camera_capture.c` carry only the standard
   DVP set (pwdn, reset, xclk, sccb, d0-d7, vsync, href, pclk) — there is no
   FREX line on any board we use, and on most breakout modules those pads are
   not broken out at all.
2. **`camera_frex_sync.c` is dead code on OV2640.** It writes `0x3B00`-`0x3B08`.
   OV2640 has a completely different, bank-switched register map; those
   addresses do not exist.

Measured sync today is **13-71 us** cross-camera spread. That number is a
headline result of the thesis and it comes entirely from FREX Mode 2.

## What still works

- **The driver already supports it.** `CONFIG_OV2640_SUPPORT=y` is set and
  `ov2640.c` ships in the component, so an OV2640 will enumerate, stream JPEG
  over the existing DVP path, and respond to resolution/quality/gain.
- **Free-running capture is unaffected.** Everything except synchronized mode
  should work after the sensor-detection and tuning paths are generalised.
- **The IR advantage is real.** A removable IR-cut filter is exactly what a
  retroreflective marker rig needs, and it is the one thing OV5640 cannot give
  us here.

## What is lost

| | OV5640 | OV2640 |
|---|---|---|
| I2C-triggered exposure | yes (FREX Mode 2) | **no** — pins only |
| measured sync spread | 13-71 us | would need rework + wiring |
| max resolution | 2592x1944 | 1600x1200 |
| 720p | native mode | not a native mode |
| IR-cut filter | bonded | **removable** |

Roughly 118 OV5640-specific register references live in `camera_capture.c`
alone, plus 15 in `camera_frex_sync.c`.

## Options

1. **Keep OV5640, remove its IR-cut filter physically.** On many OV5640
   modules the filter sits in the lens holder and comes out by unscrewing the
   lens — worth 10 minutes with a loupe before rewriting firmware. Preserves
   the 13-71 us sync result entirely. **Try this first.**
2. **OV2640 free-running + timestamp alignment.** Swap the sensor, accept the
   loss of hardware trigger, and align frames by `capture_us` in
   post-processing. Alignment degrades from 71 us to roughly half a frame
   period (~16 ms at 30 fps). Changes what the thesis can claim about
   synchronisation.
3. **OV2640 with FREX wired.** Two GPIOs per node to FREX and EXPST_B, plus a
   new trigger implementation. Only viable if the modules break those pads
   out — check the board before committing.
4. **SC031GS.** The driver also ships `sc031gs.c` — a **global shutter**
   VGA mono sensor, which is what mocap rigs normally use and would remove the
   rolling-shutter problem entirely. Different tradeoff (VGA only), but worth
   pricing before investing in an OV2640 port.

## Recommendation

Check option 1 first: if the OV5640's filter is in the lens holder rather than
bonded to the sensor die, the whole problem disappears for the cost of
unscrewing a lens, and the sync result is preserved.

If it genuinely is bonded, option 4 deserves a look before option 2 — a global
shutter sensor is a better fit for motion capture than either rolling-shutter
part, and it is already supported by the driver.
