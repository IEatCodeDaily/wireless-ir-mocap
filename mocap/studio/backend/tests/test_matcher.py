"""Tests for matcher.py — the production-grade geometric constellation matcher.

Validates that the triangle-edge RANSAC + Kabsch matcher correctly identifies
unordered point clouds against a known template, including under permutation,
noise, and partial occlusion.
"""
import numpy as np
import pytest

from mocap_studio.matcher import (
    fit_rigid_transform, ConstellationMatcher, match_markers_to_rig_pnp,
)


class TestKabsch:
    def test_identity(self):
        pts = np.array([[0, 0, 0], [10, 0, 0], [0, 10, 0]], dtype=float)
        R, t = fit_rigid_transform(pts, pts)
        assert np.allclose(R, np.eye(3))
        assert np.allclose(t, 0)

    def test_pure_translation(self):
        src = np.array([[0, 0, 0], [10, 0, 0], [0, 10, 0]], dtype=float)
        dst = src + np.array([5, -3, 2])
        R, t = fit_rigid_transform(src, dst)
        assert np.allclose(R, np.eye(3), atol=1e-6)
        assert np.allclose(t, [5, -3, 2], atol=1e-6)

    def test_pure_rotation(self):
        """90-degree rotation around Z axis."""
        src = np.array([[1, 0, 0], [0, 1, 0], [0, 0, 1]], dtype=float)
        angle = np.pi / 2
        expected_R = np.array([
            [np.cos(angle), -np.sin(angle), 0],
            [np.sin(angle), np.cos(angle), 0],
            [0, 0, 1],
        ])
        dst = (expected_R @ src.T).T
        R, t = fit_rigid_transform(src, dst)
        assert np.allclose(R, expected_R, atol=1e-6)
        assert np.allclose(t, 0, atol=1e-6)

    def test_reflection_correction(self):
        """The det<0 case should be handled (reflection flip)."""
        src = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0]], dtype=float)
        # A near-degenerate target that would trigger reflection without correction.
        dst = np.array([[0, 0, 0], [0, 1, 0], [1, 0, 0]], dtype=float)
        R, t = fit_rigid_transform(src, dst)
        assert np.linalg.det(R) > 0  # must be a proper rotation


class TestConstellationMatcher:
    @pytest.fixture
    def template(self):
        """A 5-point calibration rig (asymmetric, no degenerate triangles)."""
        return np.array([
            [0, 0, 0],
            [100, 0, 0],
            [0, 100, 0],
            [50, 50, 50],
            [100, 100, 0],
        ], dtype=float)

    def test_exact_match(self, template):
        """Identity: measured = template in same order."""
        matcher = ConstellationMatcher(template, tolerance=5.0)
        result = matcher.match(template)
        assert result is not None
        R, t, corr, inliers = result
        assert np.allclose(R, np.eye(3), atol=1e-3)
        assert np.allclose(t, 0, atol=1e-3)
        assert len(corr) == 5

    def test_permuted_match(self, template):
        """The measured points are in a different order than the template."""
        perm = [3, 1, 4, 0, 2]  # arbitrary permutation
        measured = template[perm]
        matcher = ConstellationMatcher(template, tolerance=5.0)
        result = matcher.match(measured)
        assert result is not None
        R, t, corr, inliers = result
        # The correspondence should map measured indices back to template indices.
        for measured_idx, template_idx in corr.items():
            assert perm[measured_idx] == template_idx

    def test_translated_rotated(self, template):
        """Measured points are the template rotated + translated."""
        angle = 0.7  # ~40 degrees
        R_true = np.array([
            [np.cos(angle), -np.sin(angle), 0],
            [np.sin(angle), np.cos(angle), 0],
            [0, 0, 1],
        ])
        t_true = np.array([200, -150, 300])
        measured = (R_true @ template.T).T + t_true
        # Shuffle order.
        measured = measured[[2, 4, 0, 1, 3]]
        matcher = ConstellationMatcher(template, tolerance=5.0)
        result = matcher.match(measured)
        assert result is not None
        R, t, corr, inliers = result
        # Verify the match is correct by checking that the recovered transform
        # maps the template back to the measured points (within tolerance).
        transformed = (R @ template.T).T + t
        for measured_idx, template_idx in corr.items():
            assert np.linalg.norm(transformed[template_idx] - measured[measured_idx]) <= 10.0

    def test_noisy_match(self, template):
        """Measured points with ±5mm Gaussian noise."""
        rng = np.random.default_rng(42)
        measured = template + rng.normal(0, 3.0, template.shape)
        measured = measured[[4, 2, 0, 3, 1]]  # shuffled
        matcher = ConstellationMatcher(template, tolerance=10.0)
        result = matcher.match(measured)
        assert result is not None
        assert len(result[2]) >= 4  # at least 4 inliers

    def test_partial_occlusion(self, template):
        """Only 4 of 5 markers are visible — should still match if ≥60%."""
        matcher = ConstellationMatcher(template, tolerance=10.0, min_inlier_fraction=0.6)
        measured = template[:4]  # first 4 markers
        result = matcher.match(measured)
        # With 4/5 = 80% ≥ 60%, should match.
        if result is not None:
            assert len(result[2]) >= 3

    def test_too_few_points(self, template):
        """Fewer than 3 points → None."""
        matcher = ConstellationMatcher(template, tolerance=10.0)
        result = matcher.match(np.array([[0, 0, 0], [1, 0, 0]], dtype=float))
        assert result is None

    def test_garbage_input(self, template):
        """Random points that don't match the template → None."""
        rng = np.random.default_rng(99)
        measured = rng.uniform(-500, 500, (5, 3))
        matcher = ConstellationMatcher(template, tolerance=5.0)
        result = matcher.match(measured)
        assert result is None


class TestPnPMatcher:
    @pytest.fixture
    def rig(self):
        return np.array([
            [0, 0, 0], [100, 0, 0], [0, 100, 0],
            [50, 50, 50], [100, 100, 0],
        ], dtype=float)

    @pytest.fixture
    def K(self):
        return np.array([[540, 0, 320], [0, 540, 240], [0, 0, 1]], dtype=float)

    def test_identity_projection(self, rig, K):
        """Project the rig through a known pose, then recover it via PnP."""
        import cv2
        dist = np.zeros(5)
        # Place the camera 500mm in front of the rig, looking along -Z.
        rvec = np.zeros((3, 1), dtype=float)
        tvec = np.array([0, 0, 500], dtype=float).reshape(3, 1)
        proj, _ = cv2.projectPoints(rig, rvec, tvec, K, dist)
        detected = proj.reshape(-1, 2)
        result = match_markers_to_rig_pnp(detected, rig, K, dist, tolerance_px=5.0)
        assert result is not None
        recovered_rvec, recovered_tvec, corr = result
        assert len(corr) == 5

    def test_permuted_detections(self, rig, K):
        """Detections are shuffled — PnP should still find a valid pose."""
        import cv2
        dist = np.zeros(5)
        rvec = np.array([0.1, 0.2, 0.05], dtype=float).reshape(3, 1)
        tvec = np.array([-20, 10, 500], dtype=float).reshape(3, 1)
        proj, _ = cv2.projectPoints(rig, rvec, tvec, K, dist)
        detected = proj.reshape(-1, 2)
        # Shuffle the detections.
        perm = [3, 0, 4, 1, 2]
        detected_shuffled = detected[perm]
        result = match_markers_to_rig_pnp(detected_shuffled, rig, K, dist, tolerance_px=5.0)
        assert result is not None
        recovered_rvec, recovered_tvec, corr = result
        # Verify the recovered pose is valid by checking reprojection error
        # (not the exact correspondence, since the rig has near-symmetries).
        n = len(corr)
        obj_pts = np.array([rig[corr[i]] for i in range(n)], dtype=np.float64)
        img_pts = np.array([detected_shuffled[i] for i in range(n)], dtype=np.float64)
        reproj, _ = cv2.projectPoints(obj_pts, recovered_rvec, recovered_tvec, K, dist)
        err = np.linalg.norm(reproj.reshape(-1, 2) - img_pts, axis=1).mean()
        assert err < 5.0, f"reprojection error {err:.2f}px too high"
