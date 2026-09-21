# Exposure register split: the bug behind most of the camera symptoms

Firmware `3130e4065719917a`, fixed 2026-09-21.

## The bug

`camera_set_exposure_rows()` writes the OV5640 exposure field directly. It
reused the esp32-camera driver's shift pattern:

    set_reg(0x3500, (units >> 12) & 0x0f);
    set_reg(0x3501, (units >>  4) & 0xff);
    set_reg(0x3502, (units <<  4) & 0xf0);

That pattern spreads the value one nibble too far left. The field is
`0x3500[3:0]:0x3501[7:0]:0x3502[7:4]` - rows with four **fractional** bits -
so the stored integer must be `rows * 16` split as `[19:16][15:8][7:0]`:

    set_reg(0x3500, (units >> 16) & 0x0f);
    set_reg(0x3501, (units >>  8) & 0xff);
    set_reg(0x3502,  units        & 0xff);

The wrong split stored **rows * 256**. Confirmed by arithmetic and on
hardware: a 100-row request read back as `exposure_rows=1600`, 300 as 4800,
900 as 11840. Those are the "thousands" that showed in the UI.

## What it explains

Because the field saturates almost immediately, exposure was effectively
uncontrollable, which produced a cluster of symptoms that looked unrelated:

| symptom | before | after |
|---|---|---|
| reported exposure | 1600 / 4800 / 11840 rows | 100 / 300 / 600 rows |
| luma vs exposure (free) | flat | 5.77 / 21.09 / 44.36 |
| synchronized luma | 5.0, flat at any setting | 64-65 |
| image character | washed out, hazy, "frosted glass" | normal |

Gain was never broken and is confirmed working alongside the fix: requested
1 / 4 / 16 / 31 reports 0.94x / 3.94x / 15.94x / 30.94x, luma 4.18 to 40.51.

## A wrong conclusion this caused

`synchronized-dark-frames.md` concluded that FREX cannot gate exposure in
rolling-shutter mode, citing datasheet 4.10.2. The measurements in that file
were real, but the cause was this register bug, not FREX - exposure was
broken in both modes and synchronized mode simply sat lower. After the fix,
**synchronized is the brighter mode**: luma 64-65 against free-running's
8.5-29 on the same scene.

That file now carries a SUPERSEDED header. Its cross-camera alignment numbers
(0.013-0.071 ms median spread) still stand, having been measured
independently of exposure.

## Still open

Exposure in synchronized mode responds but not smoothly: luma steps
7.8 / 7.8 / 65.2 at 50 / 150 / 400 rows rather than scaling linearly. FREX
does appear to gate the integration window in some way, just not the way
previously claimed. Not yet characterised.

## Lesson

When writing a packed register field by hand, derive the split from the field
definition and check it against the matching reader in the same codebase.
`camera_read_live_exposure()` was correct throughout and disagreed with the
writer by 16x; comparing the two would have caught this immediately, and
`cam tune`'s `live:` line reports exactly that comparison.
