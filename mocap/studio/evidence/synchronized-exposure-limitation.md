# Synchronized mode works; its exposure knob does not

**Synchronized capture itself is functional and is the mode to record in.**
Measured cross-camera exposure alignment on a shared trigger tick:

| resolution | median spread | p90 | max | n |
|---|---|---|---|---|
| 720p | **0.071 ms** | 0.304 ms | 2.922 ms | 22 |
| VGA | **0.013 ms** | 0.205 ms | 0.307 ms | 19 |

Free-running is not merely looser - it produces **no shared ticks at all**
(1 tick with >=2 nodes, against 96-98 in synchronized mode), so the cameras
never expose together. Synchronised triggering is doing exactly its job.

The limitation below is narrower than the title of this file first suggested:
it is the exposure *knob* that is inert in synchronized mode, not the
synchronisation.

## The narrow problem: exposure is not controllable

Measured 2026-09-20 on firmware `d416c5786056f7ee`, node 0, four-node fleet.

## The claim

In synchronized (FREX) mode the exposure setting has **no effect whatsoever**,
and the sensor collects far less light than in free-running mode on the same
scene. This is a hardware/mode limitation, not a plumbing bug: every software
path was verified to write the correct value to the correct register.

## Evidence

Same scene, same tuning, only `synchronized` differing:

| mode | exposure | gain | mean luma | p99 |
|---|---|---|---|---|
| free-running | 400 | 31 | 11.56 | 87 |
| free-running | 1000 | 31 | 10.69 | 86 |
| synchronized | 400 | 31 | **5.08** | **6** |

Free-running sees real image content at p99 = 87. Synchronized sees p99 = 6 —
essentially nothing above the black-level pedestal.

### Exposure does not respond, by any route

Sweeping the UI knob in synchronized mode:

    exp=100 -> luma 5.00    exp=300 -> luma 5.00    exp=900 -> luma 5.00

Writing `0x3500-02` (AEC exposure) directly over the console, bypassing the
driver entirely:

    46 rows -> 5.01   200 rows -> 5.00   400 rows -> 5.00   700 rows -> 5.01

Writing `0x3B04/0x3B05` (FREX exposure) directly:

    50 Tlines -> 4.99   300 -> 5.00   700 -> 5.03   1500 -> 5.07

### Nor to trigger cadence

    fps=5 -> 5.08      fps=15 -> 5.08     fps=30 -> 5.08

Identical to two decimal places across a 6x change in trigger rate. The
integration window is fixed and nothing reachable from software moves it.

### But gain still works

    gain=1 -> 4.08   gain=8 -> 4.71   gain=16 -> 5.02   gain=31 -> 5.08

So the sensor *is* integrating and the readout path is healthy. Only the
shutter length is beyond reach.

## Why

Registers read back from live hardware confirm the intended configuration is
actually present: `0x3B04/05 = 0x012c` = exactly the 300 rows requested,
`0x3B07 = 0x09` (FREX mode), `0x3B0A = 0x04`.

The datasheet explains the inertness directly, in section 4.10.2:

> When in rolling shutter mode, the strobe function and this FREX/shutter
> control function do not work at the same time.

The OV5640 is a rolling-shutter sensor and the rig streams normal rolling-
shutter JPEG. FREX shutter control therefore does not apply, and the FREX
exposure registers are inert even though they hold the right values.

## A real bug found on the way

`set_aec_value()` in esp32-camera clamps with

    max_val = read_reg16(0x380e);        /* VTS, in ROWS */
    if (value > max_val) value = max_val; /* value is in SIXTEENTHS */

comparing sixteenths of a row against a row count — a limit 16x tighter than
intended. At VTS 744 every request above 46.5 rows was silently truncated, and
the hardware read back exactly `0x2e8` = 744 sixteenths = 46.5 rows, confirming
the clamp was biting.

This is fixed in `camera_set_exposure_rows()`, and it is why free-running
exposure now responds. It is *not* the cause of the synchronized-mode
behaviour, which persists with the driver bypassed entirely.

## Consequences

**Record in synchronized mode.** It delivers 13-71 us cross-camera alignment
where free-running delivers no common exposure instant at all.

**Do not report synchronized-mode exposure as a controlled variable.** It is a
fixed unknown - report it as "fixed, sensor-determined" and characterise the
resulting image statistics instead.

To get light into the frame, cheapest first:

1. **Add IR illumination.** The rig exists to see retroreflective markers
   against a dark field, so a fixed short exposure is not a defect - it is the
   correct operating point, and it only looks broken because the scene has no
   IR source. Needs no code and keeps the synchronisation.
2. **Raise gain.** Still works in synchronized mode (4.08 -> 5.08 over gain
   1 -> 31), though it buys little on its own at this light level.
3. **Drive FREX properly**, which per the datasheet means leaving rolling
   shutter mode. A large firmware change, not obviously supported by the
   esp32-camera JPEG path, and unnecessary if option 1 is available.

Free-running is NOT a recommended fallback: it trades the entire purpose of
the rig for an exposure knob.
