# Vertical bars: gain-amplified column read noise

Measured 2026-09-21, firmware `ecce3f5db27d8bc6`, all four nodes live.

## What they are

Column fixed-pattern noise (FPN) amplified by sensor gain. Not a firmware
bug, not the PLL profile, not black-level calibration - all three of which
were chased and cleared earlier.

Node 1, free-running, exposure 400, only gain varying:

| gain | luma | col step | row step | ratio |
|---|---|---|---|---|
| 31 | 45.22 | 0.263 | 0.129 | **2.04** |
| 16 | 23.94 | 0.208 | 0.112 | 1.86 |
| 8 | 10.23 | 0.150 | 0.086 | 1.74 |
| 2 | 5.01 | 0.050 | 0.042 | **1.18** |

Monotonic in gain. A visual check of the gain-31 frame confirms it
independently: "faint vertical streaking on the order of a few pixels wide...
irregular, non-periodic... typical CMOS column fixed-pattern / read-noise
banding at high ISO/gain", and explicitly absent from the regions crushed to
black.

Every OV5640 column has its own amplifier with a slightly different offset.
That offset is constant per column, so raising gain multiplies it along with
the signal. At gain 2 it sits under the noise floor; at gain 31 it is visible.

## Why earlier measurements missed it

The col/row ratio was measured on *dark* frames, where there is no signal for
gain to amplify, so it read a healthy ~1.0 and the bars appeared fixed. They
only appear on a **bright** frame at **high gain** - which in practice means
free-running, since synchronized mode cannot expose past luma ~5 (see
`synchronized-dark-frames.md`).

The tile that showed bars in the reported screenshot was node 1 at luma 34.5,
free-running. Reproduced here at ratio 2.17.

## What to do

**Keep gain at or below 8.** That is the whole fix. Ratio 1.74 at gain 8 is
borderline; 1.18 at gain 2 is clean. With active IR illumination the markers
are bright, so low gain costs nothing - the rig does not need gain to see a
retroreflector under its own IR source.

Do not attempt to cancel column FPN in firmware. A dark-frame column offset
table would work but is a real calibration subsystem, and it is unnecessary
when simply not amplifying the noise removes the artifact.

## Not the cause

Ruled out with measurements, in order:

- **Black-level calibration (0x4004).** Changed 2 -> 32 lines twice. No
  effect; the second attempt also never executed at the affected resolutions.
- **The custom PLL/DVP register profile.** Skipping it entirely removed
  banding but cost a 4x pixel clock and capped frame rate near 15 fps.
- **The JPEG encoder.** The ratio falls as quality drops (3.13 -> 2.15),
  the opposite of a compression artifact.
- **Synchronized mode itself.** Column structure is *stronger* in
  free-running (spread 4.8-25.1) than synchronized (0.07-0.23).
