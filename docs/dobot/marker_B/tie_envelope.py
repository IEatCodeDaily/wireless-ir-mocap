"""Free-height map beside the bracket: for each (x, y) column next to the bracket, the highest z a printed wall can reach
while keeping >= 5 mm to the forearm + wrist rod over the full R3 pose grid (and >= 3 mm to the bracket itself
outside its side faces). Tool frame (socket), mm. Run: marker_B/gpt/.venv/bin/python wall_envelope.py"""
import sys, os, numpy as np, trimesh
from scipy.spatial import cKDTree
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, os.path.join(HERE, ".."))
from ee_collision_sweep import pose, load, TOOL0, J3_0, rx_about
import json

kin = json.load(open(os.path.join(HERE, "..", "kin.json")))["pivots"]
Wp = {k: np.array([0, v[0] - 69.0, 51 - v[1]]) for k, v in kin.items()}
fore = load("forearm.stl")
links = load("parallel_links.stl").split(only_watertight=False)
def has(l, p): return np.all(l.bounds[0][1:] - 3 <= p[1:]) and np.all(p[1:] <= l.bounds[1][1:] + 3)
rod2 = [l for l in links if has(l, Wp["E2"]) and has(l, Wp["Q"]) and l.area > 500 and not has(l, Wp["EL"])][0]
fp, _ = trimesh.sample.sample_surface_even(fore, 250000); rp, _ = trimesh.sample.sample_surface_even(rod2, 60000)
ee = load("end_effector_mount.stl"); ep, _ = trimesh.sample.sample_surface_even(ee, 200000); ep = ep - TOOL0

# moving-part points expressed in the TOOL frame, union over all poses
cloud = []
for j2 in np.arange(0, 85.1, 5):
    for j3 in np.arange(-10, 90.1, 5):
        if not -10 <= j2 + j3 <= 175: continue
        up, fo, tr = pose(j2, j3); inv = np.linalg.inv(tr)
        cloud.append(trimesh.transform_points(fp, inv @ fo) - TOOL0)
        cloud.append(trimesh.transform_points(rp, inv @ tr @ rx_about(j3 - J3_0, Wp["E2"][1], Wp["E2"][2])) - TOOL0)
cloud = np.vstack(cloud)
box = (np.abs(cloud[:, 0]) < 70) & (cloud[:, 1] > -70) & (cloud[:, 1] < 80) & (cloud[:, 2] > -25) & (cloud[:, 2] < 75)
kd = cKDTree(cloud[box]); kde = cKDTree(ep)

# plan-view free map at arm level: is a bar (z armZ..armZ+barH) at (x, y) >= 5 mm from forearm/rod over all poses?
import sys as _s; _s.path.insert(0, os.path.join(HERE, "opus_r6")); import marker_vars as mv
V = mv.evaluate(); z0, z1 = float(os.environ.get("Z0", V["armZ"])), float(os.environ.get("Z1", V["armZ"] + V["barH"]))
print(f"arm level z {z0:.0f}..{z1:.0f}: '#' = blocked (<5 mm to forearm/wrist rod in some pose), '.' = free")
ys = np.arange(70, -61, -5); xs = np.arange(-60, 61, 4)
print("  y\\x " + "".join(f"{x:4.0f}" if x % 20 == 0 else "    " for x in xs))
for y in ys:
    row = ""
    for x in xs:
        P = np.c_[np.full(5, x), np.full(5, y), np.linspace(z0, z1, 5)]
        d, _ = kd.query(P); row += "   #" if d.min() < 5 else "   ."
    print(f"{y:5.0f} " + row)
