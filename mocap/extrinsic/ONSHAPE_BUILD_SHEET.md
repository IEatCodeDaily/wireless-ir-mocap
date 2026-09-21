# OnShape build sheet — IR calibration wand (flat-plate v3)

Flat triangular plate you hand-model in OnShape. Three things mount to it:
5 mm LEDs, an 18650 holder, a square latch switch.

## Fixed (this IS the calibration)

Triangle of **LED hole centres** — these three points must be exact:

```
A = (0, 0)
B = (200, 0)
C = (0, 140)        -> sides: AB 200, AC 140, BC 244.1 (right angle at A)
```

Sketch these three points FIRST, everything else hangs off them.

## Plate

- Sketch triangle through A/B/C, **offset 12 mm outward**, round corners R6.
  (Holes end up 12 mm from any edge — enough material.)
- Thickness **6 mm**. Prints flat, no supports.

## LED holes — one at each vertex

- **Ø5.2 mm through-hole** at A, B, C (5 mm LED, friction fit, glue optional).
- LED inserted from the underside, tip flush with the top face.
- Mark which is which: the holes are A/B/C; correspondence matters.
- LEDs point perpendicular to the plate. You aim the plate at the cameras
  while waving; that's fine for calibration.

## 18650 holder — along the AB edge (the 230 mm bottom side)

Your holder is ~72–78 × 20–22 mm; the AB edge is 230 mm, plenty of room.

- **Primary: 3 zip-tie slots**, each **22 mm long × 4 mm wide**, spanning
  across the AB edge, centred at x = 40, 115, 190 (measured from A along AB).
  Zip the holder straight onto the plate — fits any holder, no precision.
- Optional if your holder has M3 ears: 2× **Ø3.2 mm** holes instead, 60 mm
  apart, centred on the same edge.

## Square latch switch — near corner B, on the AB edge

- **Square cutout 12.2 × 12.2 mm** (snap-in for a 12 mm square latch switch),
  centred 30 mm from B along the AB edge (200 mm leg).
- If your switch has a flange: add 2× **Ø3.2 mm** holes, 15 mm pitch.

## Wiring (underside)

- Optional: 4 mm wide × 3 mm deep channels on the underside — one along AB
  from the holder to the switch, two up the other edges to the LEDs.
- Or skip the channels and hot-glue the wires. Calibration does not care.

## Print

- Flat on the bed, 4 walls, ≥25 % infill, no supports.

## The one rule

Measure the printed **hole-to-hole** distances with calipers (A–B, A–C, B–C)
and write them into `mocap/extrinsic/wand.json` → `measured_mm`. The printer
gives consistency; the calipers give truth. The extrinsic calibration uses
the measured numbers.

Export STL (mm) when done.
