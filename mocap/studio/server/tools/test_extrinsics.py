"""Extrinsic solver regression check.

Runs the shipping solver on the Blender-rendered fixtures and asserts it
recovers the known rig. Guards two failures that both LOOK fine in the solver's
own output (every candidate reprojects at ~0.1 px):

  * picking the mirrored pose family, which put cameras behind the board and
    inflated the rig error to 656 mm;
  * picking the 180 deg in-plane labelling on some cameras, which shrank the
    rig by 22% while every per-camera residual stayed perfect.

Neither is catchable from reprojection error, which is exactly why this test
compares against ground truth instead.

Run:  py -3.11 test_extrinsics.py
Regenerate fixtures:  blender -b -P tools/blender_sim.py -- --out <dir>
"""
import json
import os
import subprocess
import sys

import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
SIM = os.path.join(REPO, "test-output", "blender-sim")
SOLVER = os.path.join(HERE, "solve_extrinsics.py")


def camera_centre(R, t, scale=1.0):
    """C = -R^T t, the camera position in board coordinates."""
    R = np.asarray(R, dtype=float)
    return -R.T @ (np.asarray(t, dtype=float).reshape(3) * scale)


def rig_residual(src, dst):
    """Best rigid alignment error between two point sets, in mm.

    Scale is deliberately NOT fitted: the board's square size sets the metric
    scale, so a wrong-sized rig must fail rather than be normalised away.
    """
    src_c = src - src.mean(axis=0)
    dst_c = dst - dst.mean(axis=0)
    U, _, Vt = np.linalg.svd(src_c.T @ dst_c)
    D = np.eye(3)
    D[2, 2] = np.sign(np.linalg.det(Vt.T @ U.T))
    aligned = ((Vt.T @ D @ U.T) @ src_c.T).T
    return float(np.sqrt(np.mean(np.sum((aligned - dst_c) ** 2, axis=1))))


def main():
    manifest = os.path.join(SIM, "solver_manifest.json")
    if not os.path.exists(manifest):
        print(f"SKIP: no fixtures at {SIM}; render them with tools/blender_sim.py")
        return 0

    proc = subprocess.run([sys.executable, SOLVER, "--manifest", manifest],
                          capture_output=True, text=True, timeout=300)
    assert proc.returncode == 0, f"solver failed: {proc.stderr.strip()[:300]}"
    solved = {e["camera_id"]: e
              for e in json.loads(proc.stdout)["extrinsics"]}
    assert len(solved) >= 2, f"expected >=2 cameras, got {len(solved)}"

    ids = sorted(solved)
    src, dst = [], []
    for cam in ids:
        truth = json.load(open(os.path.join(SIM, f"cam{cam}_truth.json")))
        src.append(camera_centre(solved[cam]["R"], solved[cam]["t"]))
        dst.append(camera_centre(truth["R"], truth["t"], 1000.0))
    src, dst = np.array(src), np.array(dst)

    worst_reproj = max(solved[c]["reproj_error"] for c in ids)
    assert worst_reproj < 1.0, f"reprojection error too high: {worst_reproj} px"

    residual = rig_residual(src, dst)
    assert residual < 5.0, (
        f"rig does not match ground truth: {residual:.2f} mm residual. "
        "A perfect reprojection error with a wrong rig means the board "
        "labelling was resolved incorrectly."
    )

    def spread(p):
        return float(np.mean(np.linalg.norm(p - p.mean(axis=0), axis=1)))

    ratio = spread(src) / spread(dst)
    assert 0.98 < ratio < 1.02, f"rig scale off by {abs(1 - ratio) * 100:.1f}%"

    print(f"PASS: {len(ids)} cameras, worst reprojection {worst_reproj:.3f} px, "
          f"rig residual {residual:.2f} mm, scale ratio {ratio:.4f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
