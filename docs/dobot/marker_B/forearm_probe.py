"""Forearm-only clearance of a marker (fast): which marker region the forearm approaches, over the R3 pose grid.
Same kinematics as check_marker_B.py (ee_collision_sweep.pose). Run from the marker dir:
  ../gpt/.venv/bin/python ../forearm_probe.py [stl=ee_marker_B.stl]"""
import sys, os, numpy as np, trimesh
sys.path.insert(0, os.path.normpath(os.path.join(os.getcwd(), "..", "..")))
from ee_collision_sweep import pose, load, TOOL0

stl = sys.argv[1] if len(sys.argv) > 1 else "ee_marker_B.stl"
m = trimesh.load(stl); pts, _ = trimesh.sample.sample_surface_even(m, 50000)
pts = pts[~np.all((pts >= [-14.5, -2.5, -19]) & (pts <= [14.5, 21.5, -7.17]), axis=1)] + TOOL0   # new features only (block = stock)
from scipy.spatial import cKDTree
fore = load("forearm.stl"); fp, _ = trimesh.sample.sample_surface_even(fore, 200000); kd = cKDTree(fp)
worst = (1e9,)
for j2 in np.arange(0, 85.1, 5):
    for j3 in np.arange(60, 90.1, 5):
        if not -10 <= j2 + j3 <= 175: continue
        up, fo, tr = pose(j2, j3)
        P = trimesh.transform_points(pts, np.linalg.inv(fo) @ tr)          # marker in forearm-local frame
        d, _ = kd.query(P)
        k = d.argmin()
        if d[k] < worst[0]: worst = (d[k], j2, j3, pts[k] - TOOL0, (pts - TOOL0)[d < 5])
d, j2, j3, p, near = worst
print(f"forearm min {d:.2f} mm at J2 {j2:.0f} J3 {j3:.0f}, marker point {np.round(p, 1).tolist()}")
if len(near): print(f"  <5 mm region: x {near[:,0].min():.1f}..{near[:,0].max():.1f}  y {near[:,1].min():.1f}..{near[:,1].max():.1f}  z {near[:,2].min():.1f}..{near[:,2].max():.1f}  ({len(near)} pts)")
