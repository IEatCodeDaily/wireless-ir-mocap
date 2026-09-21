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

## The col/row ratio is a weak metric - use a high-passed column profile

The simple ratio (mean |adjacent column step| over the same for rows) is
confounded by SCENE content: a room with vertical objects - a door frame, a
table leg, a container edge - inflates it regardless of gain. That is why a
later gain sweep appeared to show the ratio NOT falling with gain, seemingly
contradicting the table above.

Separate the two by high-passing the column profile first: subtract a 9-wide
moving average, so slowly-varying scene structure drops out and only the
column-to-column jitter that FPN produces survives.

Measured that way on the two nodes that actually have signal:

| gain | node 1 colFPN | node 3 colFPN |
|---|---|---|
| 8 | 0.655 | 0.506 |
| 4 | 0.717 | - |
| 2 | **0.405** | **0.151** |

The gain dependence is real and confirmed. Nodes pointed at dark parts of the
room sit near the noise floor (~0.2) at every gain, because there is no signal
to amplify - do not read those as "clean".

Confirm with a visual check, which reported on a gain-8 frame: "column banding
/ vertical fixed-pattern noise - thin, full-height vertical streaks that don't
correspond to anything in the scene", on top of genuine vertical objects.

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
