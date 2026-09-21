# OnShape build sheet — IR calibration wand v2

Model it in OnShape against these numbers. Fixture triangle is FIXED:
**230 / 200 / 170 mm, asymmetric on purpose** (non-collinear beats the P3P
degenerate; unique pairwise distances give one consistent marker labelling —
see Zotero `extrinsic-calibration`). Everything else is your call.

## Non-negotiables

| What | Spec | Why |
|---|---|---|
| Vertex-to-vertex distances | AB 230, AC 200, BC 170 mm | the three LED centres ARE the fixture |
| Overall footprint | ≤ 250 × 250 mm | Bambu A1 bed, flat, no diagonal |
| LED bores | Ø5.2 mm, ≥6 mm deep, **axis 45° tilted up-and-out** at each vertex | 5 mm IR LEDs; cameras sit around the volume, not overhead |
| Handle bore | Ø19.0 mm × ≥70 mm | 18650 cell (Ø18 × 65) slides in, 2 mm wall |
| Switch | Ø12.2 mm hole through ≥10 mm of material | 12 mm latching pushbutton, panel mount |

## Suggested layout

- Handle = Ø22 mm tube running outward from vertex **A**, 82 mm long.
- Switch pod = small box (≈20 × 16 × 12) on TOP of the tube, ~25 mm from A —
  the cell fills the bore, so the switch can't go beside it.
- Battery access: open end at the far end of the tube + separate press-fit
  ring cap (Ø22.4 outer, Ø11 lip, 7 mm tall). No hinges, no threads.
- Head bars ~Ø18 tubes/bars between vertices; fillet the three joints.
- Wire channel: Ø4 groove along the tops, or accept exposed wires with zip
  anchors — your call, wires are inside only if you bridge the head.

## Vertex coordinates (A at origin)

```
A = (0.00, 0.00)
B = (230.00, 0.00)
C = (139.13, 143.68)
```

## The one rule

When the print is done: **measure AB, AC, BC with calipers and write the
numbers into `wand.json` → `measured_mm`.** Calibration uses measured, never
nominal — the printer gives consistency, the calipers give truth. Whatever
you change in OnShape is fine as long as the LED centres stay non-collinear
and you measure afterwards.

OnShape can export STL directly (`Right-click tab → Export → STL`), units mm.
