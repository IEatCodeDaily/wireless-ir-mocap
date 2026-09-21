# Verified capture baseline — four nodes, 720p

Measured 2026-09-21, firmware `3130e4065719917a`, all four nodes.

## Settings

    resolution      hd (1280x720)
    capture_fps     30
    synchronized    true
    exposure_lines  200        (tune to scene; see note)
    gain            8 or lower (see note)
    white_balance   1
    jpeg_quality    25         (the NUMBER is inverse quality: higher = smaller)

## Measured result

| node | fps | frame | median gap | max gap | luma |
|---|---|---|---|---|---|
| 0 | 28.1 | 24.3 kB | 34 ms | 132 ms | 57.7 |
| 1 | 27.6 | 28.5 kB | 34 ms | 131 ms | 26.9 |
| 2 | 27.2 | 20.7 kB | 34 ms | 157 ms | 7.7 |
| 3 | 22.7 | 24.3 kB | 35 ms | 264 ms | 62.7 |

Aggregate 2.58 MB/s. **Max gap 132-264 ms against 4581 ms before**, at a
median of 34 ms which is the requested 30 fps cadence.

## Why these values

- **jpeg_quality 25** is the flicker fix. At q=10 the same scene produced
  2.79 MB/s aggregate and 1076 ms worst gaps; the four nodes share one 2.4 GHz
  channel and the per-node pacer cannot see the aggregate. See
  `preview-flicker-bandwidth.md`.
- **gain <= 8** is the vertical-bars fix. Column fixed-pattern noise scales
  with gain: node 1 measures colFPN 0.655 at gain 8 against 0.405 at gain 2.
  See `vertical-bars-root-cause.md`.
- **exposure_lines 200** is scene-dependent and the one value to retune. It is
  now a working control - it was not before firmware `3130e4065719917a`, which
  fixed a register split that stored `rows * 256`.

## Known caveats

**Node 2 is aimed at a dark part of the room.** It reports luma 7.7 where
nodes 0 and 3 report 57-63, with byte-identical exposure and gain registers on
all four. A visual check confirms the lens is clear and focused and the scene
genuinely has almost no light in that direction - not a hardware fault. Either
re-aim it or add IR illumination before the run, otherwise it contributes
nothing to triangulation.

**Exposure in synchronized mode responds in steps, not smoothly** (luma
7.8 / 7.8 / 65.2 at 50 / 150 / 400 rows). FREX gates the integration window in
some way that is not yet characterised. Retune exposure by measuring, not by
assuming linearity.

**Do not judge bars with the plain col/row ratio.** Scene content with vertical
objects inflates it. High-pass the column profile first.

## Reproducing

    /mnt/c/tmp/flicker_live.py      per-node luma stability and banding
    /mnt/c/tmp/stripe_check.py hd   column/row ratio per node
    cam tune                        on-node: shows requested AND resolved values

`cam tune`'s `live:` line is the fastest check that a setting actually reached
the sensor - it reads hardware, unlike `cam sensorregs` which is cached.
