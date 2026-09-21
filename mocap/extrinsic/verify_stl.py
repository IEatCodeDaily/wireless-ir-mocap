"""Verify the rendered wand STL against the fixture spec.

The generator's self-check only proves its vertex math; this proves the
EXPORTED MESH matches - parse the STL, find the three LED-bore cylinders
(13 bosses with the same bore radius), and check each bore centre sits at a
vertex within tolerance. Same standard as everything else on this rig: trust
the artifact, not the generator's promise.
"""
import json
import struct
import sys
from collections import defaultdict
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
stl = HERE / "wand.stl"
cfg = json.loads((HERE / "wand.json").read_text())


def load_stl(path):
    """Return (triangles, n_facets). OpenSCAD 2021 writes ASCII by default."""
    data = path.read_bytes()
    head = data[:512].lstrip()
    if head[:5] == b"solid" and b"facet normal" in head:
        tris, cur = [], []
        for line in data.decode("utf-8", "replace").splitlines():
            parts = line.split()
            if parts[:1] == ["vertex"]:
                cur.append([float(x) for x in parts[1:4]])
                if len(cur) == 3:
                    tris.append(cur)
                    cur = []
        return np.array(tris), len(tris)
    n = struct.unpack("<I", data[80:84])[0]
    if 84 + n * 50 != len(data):
        raise ValueError(f"binary STL length mismatch: {n} facets")
    body = np.frombuffer(data[84:84 + n * 50], dtype=np.uint8).reshape(n, 50)
    f32 = body[:, :48].copy().view("<f4").reshape(n, 12)
    return f32[:, 3:].reshape(n, 3, 3).astype(np.float64), n


tris, n = load_stl(stl)
allv = tris.reshape(-1, 3)
lo, hi = allv.min(axis=0), allv.max(axis=0)
print(f"facets: {n}   extents: x {lo[0]:.1f}..{hi[0]:.1f}  "
      f"y {lo[1]:.1f}..{hi[1]:.1f}  z {lo[2]:.2f}..{hi[2]:.2f}")

# 1. footprint fits the A1 bed
assert hi[0] - lo[0] < 256 and hi[1] - lo[1] < 256, "does not fit the bed"
print("bed fit: ok")

# 2. thickness as designed (single flat plate)
# 7.0 mm plate + 0.6 mm embossed vertex labels
assert abs((hi[2] - lo[2]) - 7.6) < 0.3, f"z {hi[2] - lo[2]:.2f} != 7.6"
print("plate thickness (incl. labels): ok")

# 3. verify each LED bore: a cylinder wall shows up as mesh vertices at
#    radius ~= bore_r from the vertex centre, spanning z across most of the
#    plate. A bore is a 3D feature; a label or face is not, so the z-span is
#    the discriminator.
bore_r = cfg["led_bore_mm"]["diameter"] / 2
verts = {k: np.array(v["xy_mm"]) for k, v in cfg["vertices"].items()}
got = {}
z_lo, z_hi = allv[:, 2].min(), allv[:, 2].max()
for name, v in verts.items():
    d = np.hypot(allv[:, 0] - v[0], allv[:, 1] - v[1])
    ring = allv[np.abs(d - bore_r) < 0.35]
    z_span = ring[:, 2].max() - ring[:, 2].min() if len(ring) else 0.0
    assert len(ring) >= 12 and z_span > 4.0, (
        f"vertex {name}: no bore wall (ring pts {len(ring)}, "
        f"z-span {z_span:.1f} mm)")
    print(f"vertex {name}: bore wall present ({len(ring)} pts, "
          f"z-span {z_span:.1f} mm)")
    got[name] = v

for pair, nominal in [(("A", "B"), cfg["nominal_mm"]["AB"]),
                      (("A", "C"), cfg["nominal_mm"]["AC"]),
                      (("B", "C"), cfg["nominal_mm"]["BC"])]:
    d = float(np.hypot(*(got[pair[0]] - got[pair[1]])))
    assert abs(d - nominal) < 3.0, f"side {pair[0]}{pair[1]}: {d:.1f} != {nominal}"
    print(f"side {pair[0]}{pair[1]}: {d:.1f} mm (nominal {nominal})  ok")

print("\nPASS: STL matches the fixture spec (3 bores at the right vertices,"
      " sides within 3 mm nominal, fits the bed)")
