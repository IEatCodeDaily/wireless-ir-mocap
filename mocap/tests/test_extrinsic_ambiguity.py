"""Regression: the extrinsic solver must fail closed on an ambiguous board.

A symmetric checkerboard has four equally valid corner labellings. Every one
of them reprojects at ~0 px, so a per-camera reprojection residual cannot
choose between them - but two cameras choosing differently produces a rig
with a badly wrong baseline while still reporting 0.000 px error (measured:
36.25 mm true vs 551.11 mm reconstructed). Only an origin marker disambiguates.

Runnable without pytest:  python tests/test_extrinsic_ambiguity.py
"""
import importlib.util
import sys
import tempfile
from pathlib import Path

import cv2
import numpy as np

_SOLVER = (Path(__file__).resolve().parents[1]
           / "studio" / "server" / "tools" / "solve_extrinsics.py")


def _load_solver():
    spec = importlib.util.spec_from_file_location("solve_extrinsics", _SOLVER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


COLS, ROWS, SQUARE = 9, 7, 30.0
K = np.array([[500.0, 0, 320.0], [0, 500.0, 240.0], [0, 0, 1.0]])
# Two cameras looking at the same board from slightly different poses.
POSES = [(np.array([3.0, 0.1, 0.1]), np.array([0.0, 0.0, 1000.0])),
         (np.array([3.0, -0.2, 0.2]), np.array([-100.0, 20.0, 1000.0]))]


def _board_points():
    obj = np.zeros((ROWS * COLS, 3), np.float32)
    obj[:, :2] = np.mgrid[0:COLS, 0:ROWS].T.reshape(-1, 2) * SQUARE
    return obj


def _project_each_camera():
    """Exact projected corners per camera (synthetic detector output)."""
    obj = _board_points()
    corners, truth = {}, {}
    for index, (rvec, tvec) in enumerate(POSES):
        rotation, _ = cv2.Rodrigues(rvec)
        truth[index] = -rotation.T @ tvec
        projected, _ = cv2.projectPoints(obj, rvec, tvec, K, np.zeros(5))
        corners[str(index)] = projected.reshape(-1, 2)
    return corners, truth


def _manifest(paths):
    return {
        "cols": COLS, "rows": ROWS, "square_size_mm": SQUARE,
        "intrinsics": {str(i): {"k": K.tolist(), "dist": [0.0] * 5}
                       for i in range(len(POSES))},
        "images": [{"camera_id": i, "path": paths[str(i)]}
                   for i in range(len(POSES))],
    }


def _write_image(path, corners, marker_bgr=None):
    """Blank frame; optionally a saturated disc just outside the board origin.

    marker_in_image() is real production code reading this file, so the marker
    must actually be findable: coloured (the board is black and white) and
    inside the 41 px ring dilated around the detected corner hull.
    """
    image = np.full((480, 640, 3), 128, np.uint8)
    if marker_bgr is not None:
        origin = corners[0]
        hull_centre = corners.mean(axis=0)
        # 20 px beyond the origin corner, away from the board centre.
        direction = origin - hull_centre
        direction = direction / (np.linalg.norm(direction) or 1.0)
        spot = (origin + direction * 18.0).astype(int)
        cv2.circle(image, tuple(spot), 7, marker_bgr, -1)
    cv2.imwrite(str(path), image)
    return str(path)


def _run(solver, reverse_camera1, marker):
    corners, truth = _project_each_camera()
    if reverse_camera1:
        # A legitimate symmetric-board relabelling of the SAME physical board.
        corners["1"] = corners["1"][::-1].copy()
    with tempfile.TemporaryDirectory() as work:
        paths = {
            key: _write_image(Path(work) / f"cam{key}.png", value,
                              (0, 0, 255) if marker else None)
            for key, value in corners.items()
        }
        solver.detect_board = lambda path, pattern: (
            corners[Path(path).stem.removeprefix("cam")], (640, 480))
        return solver.solve(_manifest(paths)), truth


def _baseline(solution):
    centres = [-np.array(e["R"]).T @ np.array(e["t"])
               for e in solution["extrinsics"]]
    return float(np.linalg.norm(centres[0] - centres[1]))


def _demo():
    solver = _load_solver()

    # 1. Ambiguous, no origin marker -> must refuse, not return a wrong rig.
    for reversed_order in (False, True):
        try:
            solution, _ = _run(solver, reversed_order, marker=False)
        except RuntimeError as error:
            assert "origin marker" in str(error), f"unhelpful refusal: {error}"
        else:
            raise AssertionError(
                "ambiguous markerless solve must fail closed, got baseline "
                f"{_baseline(solution):.3f} mm at reproj "
                f"{[e['reproj_error'] for e in solution['extrinsics']]}")

    # 2. Positive control: with an origin marker the solve still succeeds and
    #    records how the labelling was resolved.
    solution, truth = _run(solver, reverse_camera1=False, marker=True)
    assert all(e["used_marker"] for e in solution["extrinsics"]), \
        "marker-resolved solve must report used_marker"
    true_baseline = float(np.linalg.norm(truth[0] - truth[1]))
    got = _baseline(solution)
    assert abs(got - true_baseline) < 1.0, \
        f"baseline {got:.3f} mm vs true {true_baseline:.3f} mm"
    print(f"extrinsic ambiguity regression: ok "
          f"(refused 2 markerless solves; marker solve baseline "
          f"{got:.3f} mm vs true {true_baseline:.3f} mm)")


def test_extrinsic_ambiguity_fails_closed():
    _demo()


if __name__ == "__main__":
    sys.exit(_demo())
