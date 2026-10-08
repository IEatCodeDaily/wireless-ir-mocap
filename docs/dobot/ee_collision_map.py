"""Which (J2, J3) poses put a part into the turntable/steppers, forearm or table:
new marker vs old universal plate vs the bare end-effector mount (baseline)."""
import numpy as np, trimesh, sys
sys.path.insert(0, "/mnt/e/Projects/wireless-ir-mocap/docs/dobot")
from ee_collision_sweep import pose, load, TOOL0

parts = {"marker A": load("ee_marker_A.stl"), "old plate": load("universal_marker_plate.stl")}
for m in parts.values(): m.apply_translation(TOOL0)
parts["bare mount"] = load("end_effector_mount.stl")            # already in place
turn, fore = load("turntable_J1.stl"), load("forearm.stl")
ct = trimesh.collision.CollisionManager(); ct.add_object("turn", turn)

rows = []
for j2 in np.arange(0, 85.1, 5):
    for j3 in np.arange(-10, 90.1, 5):
        if not (-10 <= j2 + j3 <= 175): continue
        up, fo, tr = pose(j2, j3)
        cf = trimesh.collision.CollisionManager(); cf.add_object("fore", fore, transform=fo)
        r = {"j2": j2, "j3": j3}
        for k, m in parts.items():
            mm = m.copy(); mm.apply_transform(tr)
            r[k] = (ct.min_distance_single(mm), cf.min_distance_single(mm) if k != "bare mount" else 99, mm.bounds[0][2])
        rows.append(r)

for k in parts:
    hit = [(r["j2"], r["j3"]) for r in rows if r[k][0] <= 0]
    low = [(r["j2"], r["j3"]) for r in rows if r[k][2] < 0]
    print(f"{k:10s}: hits turntable at {len(hit)}/{len(rows)} poses {hit[:12]}{' ...' if len(hit) > 12 else ''}")
    print(f"{'':10s}  below table at {len(low)} poses {low[:8]}{' ...' if len(low) > 8 else ''}")
    print(f"{'':10s}  closest to forearm {min(r[k][1] for r in rows):.1f} mm")
new_only = [(r["j2"], r["j3"]) for r in rows if r["marker A"][0] <= 0 and r["old plate"][0] > 0 and r["bare mount"][0] > 0]
print("poses where ONLY marker A hits the turntable:", new_only)
E = [(r["j2"], r["j3"], round(r["marker A"][0], 1)) for r in rows if 0 < r["marker A"][0] < 10]
print("marker A within 10 mm of turntable:", E[:20])
