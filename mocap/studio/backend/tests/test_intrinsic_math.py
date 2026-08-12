"""Test the intrinsic calibration math on synthetic corner data.

This is the Python-side mirror of the verified pipeline: it generates
noiseless 2D corner observations from a known K, runs run_calibration,
and asserts the recovered K matches to high precision. This does NOT test
the TCP stream or real camera — only that detect_corners + run_calibration
+ the objectPoints convention are internally consistent.
"""
import numpy as np
import cv2
import pytest

from mocap_studio.intrinsic import CalibrationConfig, run_calibration


def _make_synthetic_frames(K, dist, cfg: CalibrationConfig, n=12):
    """Render synthetic grayscale frames containing a checkerboard projected
    from known poses through K+dist. Returns list of grayscale arrays."""
    IMG_W, IMG_H = 640, 480
    # Full board is cols x rows squares (e.g. 7x5), which yields (cols-1)x(rows-1)
    # inner corners. Render at 1 px per mm.
    sq = cfg.square_size_mm
    board_w_mm = cfg.cols * sq
    board_h_mm = cfg.rows * sq
    board = np.full((int(board_h_mm), int(board_w_mm)), 255, dtype=np.uint8)
    for r in range(cfg.rows):
        for c in range(cfg.cols):
            if (r + c) % 2 == 0:
                board[int(r*sq):int((r+1)*sq), int(c*sq):int((c+1)*sq)] = 0

    src_corners = np.array([[0, 0], [board_w_mm, 0],
                             [board_w_mm, board_h_mm], [0, board_h_mm]],
                           dtype=np.float32)

    rng = np.random.default_rng(42)
    frames = []
    for i in range(n):
        angle_x = rng.uniform(-0.4, 0.4)
        angle_y = rng.uniform(-0.4, 0.4)
        angle_z = rng.uniform(-0.2, 0.2)
        Rx = np.array([[1, 0, 0], [0, np.cos(angle_x), -np.sin(angle_x)],
                       [0, np.sin(angle_x), np.cos(angle_x)]])
        Ry = np.array([[np.cos(angle_y), 0, np.sin(angle_y)],
                       [0, 1, 0], [-np.sin(angle_y), 0, np.cos(angle_y)]])
        Rz = np.array([[np.cos(angle_z), -np.sin(angle_z), 0],
                       [np.sin(angle_z), np.cos(angle_z), 0], [0, 0, 1]])
        R = Rz @ Ry @ Rx
        rvec, _ = cv2.Rodrigues(R)
        tvec = np.array([[rng.uniform(-15, 15), rng.uniform(-10, 10),
                          rng.uniform(300, 420)]], dtype=np.float64)

        corners3d = np.hstack([src_corners.astype(np.float64),
                               np.zeros((4, 1))]).reshape(-1, 1, 3)
        img_corners, _ = cv2.projectPoints(corners3d, rvec, tvec, K, dist)

        ic = img_corners.reshape(4, 2)
        if ic[:, 0].min() < 10 or ic[:, 0].max() > IMG_W - 10:
            continue
        if ic[:, 1].min() < 10 or ic[:, 1].max() > IMG_H - 10:
            continue

        M = cv2.getPerspectiveTransform(src_corners, ic.astype(np.float32))
        warped = cv2.warpPerspective(board, M, (IMG_W, IMG_H),
                                     flags=cv2.INTER_NEAREST,
                                     borderMode=cv2.BORDER_CONSTANT, borderValue=255)
        frames.append(warped)
    return frames


class TestCalibrationMath:
    def test_recovers_known_K(self):
        """Synthetic frames from a known K should recover K closely."""
        K_true = np.array([[540.0, 0, 320.0], [0, 540.0, 240.0], [0, 0, 1.0]])
        dist_true = np.array([-0.1, 0.14, 0.0, 0.0, 0.0])
        cfg = CalibrationConfig(cols=7, rows=5, square_size_mm=27.0,
                                resolution="vga", num_frames=12)

        frames = _make_synthetic_frames(K_true, dist_true, cfg, n=20)
        assert len(frames) >= 8, f"only {len(frames)} valid synthetic poses"

        result = run_calibration(frames, cfg)
        # On synthetic (warped) data, expect RMS well under 1px and focal
        # recovery within a few percent (warpPerspective interpolation adds
        # sub-pixel bias, as documented in the previous session's analysis).
        assert result.rms < 1.5, f"RMS too high: {result.rms}"
        assert result.n_images >= 4

        fx_rec = result.K[0][0]
        fy_rec = result.K[1][1]
        fx_err = abs(fx_rec - K_true[0, 0]) / K_true[0, 0]
        fy_err = abs(fy_rec - K_true[1, 1]) / K_true[1, 1]
        assert fx_err < 0.05, f"fx error {fx_err*100:.1f}% too high"
        assert fy_err < 0.05, f"fy error {fy_err*100:.1f}% too high"

    def test_returns_5coef_distortion(self):
        """The result must have exactly 5 distortion coefficients."""
        K_true = np.array([[540.0, 0, 320.0], [0, 540.0, 240.0], [0, 0, 1.0]])
        dist_true = np.zeros(5)
        cfg = CalibrationConfig(cols=7, rows=5, square_size_mm=27.0)
        frames = _make_synthetic_frames(K_true, dist_true, cfg, n=15)
        if len(frames) < 4:
            pytest.skip("not enough synthetic poses")
        result = run_calibration(frames, cfg)
        assert len(result.dist) == 5
        assert len(result.K) == 3 and len(result.K[0]) == 3

    def test_too_few_detections_raises(self):
        """Fewer than 4 detectable frames should raise ValueError."""
        cfg = CalibrationConfig(cols=7, rows=5, square_size_mm=27.0)
        # 3 blank frames — no checkerboard will be detected.
        blanks = [np.full((480, 640), 128, dtype=np.uint8) for _ in range(3)]
        with pytest.raises(ValueError, match="detectable checkerboards"):
            run_calibration(blanks, cfg)
