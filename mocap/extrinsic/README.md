# Extrinsic calibration

## The fixture: `gen_wand.py`

Printed rigid **asymmetric triangle**, 3 IR-LED pockets. Geometry choices and
their reasons live in Zotero (`extrinsic-calibration` tag): non-collinear
because collinear points are a P3P degenerate (Zhou 2018); asymmetric because
unique pairwise distances give a single consistent marker labelling; multi-Z
waving because same-depth/coplanar data is degenerate (Wu 2015).

Sides 230/200/170 mm — sized flat on the Bambu A1's 256x256 bed.

**Scale protocol:** the printer gets consistency, not truth. Print, measure
AB/AC/BC with calipers, write the numbers into `wand.json` ->
`measured_mm`. Calibration uses measured, never nominal.

## CAD

Designed in OnShape against `ONSHAPE_BUILD_SHEET.md` (v2: 18650 in the handle,
12 mm latching pushbutton, 45-deg tilted LED bores). `gen_wand.py` remains as
the parametric flat-plate fallback; `wand.json` stays the fixture definition
the calibration tool reads.

## Verify before printing

```
python3 gen_wand.py                      # writes wand.scad + wand.json
openscad -o wand.stl wand.scad
python3 verify_stl.py                    # mesh vs spec, on Windows python
```

`verify_stl.py` parses the exported STL and checks: bed fit, plate thickness,
a real cylindrical bore wall at each labelled vertex, side lengths. It caught
a 334 mm-wide part that would not have fit the bed — the generator's own
diagonal-fit check had passed it.
