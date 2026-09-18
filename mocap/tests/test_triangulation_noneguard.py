"""Regression: no view pair beating reproj_thresh must skip the point,
not raise TypeError on the None best_point (fixed 2026-09-02)."""
import numpy as np

from irtracking.params import ExtrinsicParams, IntrinsicParams
from irtracking.world import triangulate_correspondences


def _params(rot_deg, tx):
    t = np.deg2rad(rot_deg)
    R = np.array([[np.cos(t), -np.sin(t), 0],
                  [np.sin(t), np.cos(t), 0],
                  [0, 0, 1]], dtype=np.float64)
    K = np.array([[500.0, 0, 320], [0, 500.0, 240], [0, 0, 1]])
    return {"R": R, "t": np.array([tx, 0.0, 2.0]),
            "intrinsic_matrix": K}


def _demo():
    intrinsics = {0: IntrinsicParams(matrix=np.eye(3), distortion=np.zeros(5)),
                  1: IntrinsicParams(matrix=np.eye(3), distortion=np.zeros(5))}
    extrinsics = {0: ExtrinsicParams(R=_params(0, 0)["R"],
                                     t=_params(0, 0)["t"]),
                  1: ExtrinsicParams(R=_params(15, 0.5)["R"],
                                     t=_params(15, 0.5)["t"])}
    # Identical 2D points in both views are geometrically inconsistent with
    # these poses -> no pair can beat the threshold -> must return [] not raise.
    corr = [np.array([320.0, 240.0]), np.array([320.0, 240.0])]
    out = triangulate_correspondences([corr], intrinsics, extrinsics,
                                      reproj_thresh=1e-6)
    assert out == [], f"expected empty, got {out}"

    # A real correspondence still triangulates.
    corr2 = [np.array([320.0, 240.0]), np.array([360.0, 240.0])]
    out2 = triangulate_correspondences([corr2], intrinsics, extrinsics,
                                       reproj_thresh=1e9)
    assert len(out2) == 1, f"expected 1 point, got {len(out2)}"
    print("triangulation regression: ok")


def test_triangulation_noneguard():
    _demo()


if __name__ == "__main__":
    _demo()
