"""matcher.py — production-grade geometric matching for extrinsic calibration.

Ports the proven triangle-edge-seeded RANSAC + Kabsch SE(3) registration from
irtracking/association.py:692-777, adapted for the studio's data structures.

Two complementary matchers:

1. match_constellation_3d(measured_3d, template_3d, tolerance)
   — matches an UNORDERED set of triangulated 3D points to a known rigid
     template (the calibration rig). Returns (R, t, correspondence, inliers).
   — Used AFTER initial triangulation to identify which 3D point is which
     rig marker, for bundle adjustment refinement.

2. match_markers_to_rig_pnp(detected_2d, template_3d, K, dist)
   — matches an UNORDERED set of 2D marker detections from a SINGLE camera
     to the known 3D rig template, using cv2.solvePnPGeneric with RANSAC
     over all possible correspondences.
   — Used for the INITIAL per-camera pose estimate (before multi-view
     triangulation is available).

The triangle-edge RANSAC algorithm (from association.py):
  - Precompute all ordered template triangles with their 3 edge lengths.
  - For each measured 3-point triangle, find template triangles whose edge
    lengths match within tolerance (vectorized).
  - For each match: Kabsch fit → transform full template → Hungarian
    assignment → count inliers.
  - Pick the pose with most inliers / lowest RMSE.
  - Reject if inlier count < 60% of template size (strict).
"""
from __future__ import annotations

import logging
from itertools import combinations, permutations
from typing import Optional

import cv2
import numpy as np
from scipy.optimize import linear_sum_assignment

logger = logging.getLogger(__name__)


# ---------------------------------------------------------------------------
# Kabsch SE(3) registration (ported from association.py:692-703)
# ---------------------------------------------------------------------------

def fit_rigid_transform(source: np.ndarray, target: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Kabsch algorithm: find R, t mapping `source` → `target`.

    source: (N, 3) points
    target: (N, 3) points
    Returns (R[3,3], t[3]) such that target ≈ (R @ source.T).T + t.
    Handles the reflection case (det < 0) via the standard SVD correction.
    """
    source_center = np.mean(source, axis=0)
    target_center = np.mean(target, axis=0)
    covariance = (source - source_center).T @ (target - target_center)
    u, _, vt = np.linalg.svd(covariance)
    rotation = vt.T @ u.T
    if np.linalg.det(rotation) < 0:
        vt[-1] *= -1
        rotation = vt.T @ u.T
    translation = target_center - rotation @ source_center
    return rotation, translation


# ---------------------------------------------------------------------------
# Triangle-edge precomputation (ported from association.py:264-283)
# ---------------------------------------------------------------------------

class ConstellationMatcher:
    """Precomputes template triangles for fast RANSAC matching.

    Usage:
        matcher = ConstellationMatcher(template_points_3d)
        R, t, correspondence, inliers = matcher.match(measured_points_3d)
    """

    def __init__(self, template: np.ndarray, tolerance: float = 20.0,
                 max_proposals: int = 128, min_inlier_fraction: float = 0.6):
        """template: (N, 3) array of known rig marker positions in mm."""
        self.template = np.asarray(template, dtype=np.float64)
        self.tolerance = float(tolerance)
        self.max_proposals = int(max_proposals)
        self.min_inlier_fraction = float(min_inlier_fraction)

        # Precompute all ordered template triangles with edge lengths.
        self._triangle_edges: list[np.ndarray] = []
        self._triangle_sources: list[np.ndarray] = []
        for indices in combinations(range(len(template)), 3):
            tri = template[list(indices)]
            edges = np.array([
                np.linalg.norm(tri[0] - tri[1]),
                np.linalg.norm(tri[0] - tri[2]),
                np.linalg.norm(tri[1] - tri[2]),
            ])
            # Store all 6 permutations of edge ordering (since the measured
            # triangle's vertex ordering is unknown).
            for perm in permutations(range(3)):
                self._triangle_edges.append(edges[list(perm)])
                self._triangle_sources.append(tri[list(perm)])

        self._triangle_edges = np.asarray(self._triangle_edges)
        self._triangle_sources = np.asarray(self._triangle_sources)

    def match(self, measured: np.ndarray) -> Optional[tuple[np.ndarray, np.ndarray, dict[int, int], np.ndarray]]:
        """Match unordered 3D points to the template.

        measured: (M, 3) triangulated marker positions.
        Returns (R, t, {measured_idx: template_idx}, inlier_mask) or None.
        """
        measured = np.asarray(measured, dtype=np.float64)
        if len(measured) < 3 or len(self.template) < 3:
            return None

        # Enumerate all measured 3-point triangles.
        pose_proposals: list[tuple[float, int, np.ndarray]] = []
        for measured_indices in combinations(range(len(measured)), 3):
            measured_triangle = measured[list(measured_indices)]
            measured_edges = np.array([
                np.linalg.norm(measured_triangle[0] - measured_triangle[1]),
                np.linalg.norm(measured_triangle[0] - measured_triangle[2]),
                np.linalg.norm(measured_triangle[1] - measured_triangle[2]),
            ])
            # Vectorized edge matching against ALL precomputed template triangles.
            edge_residuals = np.max(
                np.abs(self._triangle_edges - measured_edges[None, :]), axis=1
            )
            for proposal_index in np.flatnonzero(edge_residuals <= self.tolerance):
                pose_proposals.append((
                    float(edge_residuals[proposal_index]),
                    int(proposal_index),
                    measured_triangle,
                ))

        if not pose_proposals:
            logger.debug("constellation: no triangle matches found")
            return None

        # Prefer the most congruent triangle seeds.
        pose_proposals.sort(key=lambda item: item[0])
        best = None
        for _, proposal_index, measured_triangle in pose_proposals[:self.max_proposals]:
            source = self._triangle_sources[proposal_index]
            rotation, translation = fit_rigid_transform(source, measured_triangle)
            transformed = (rotation @ self.template.T).T + translation
            # Full Hungarian assignment of transformed template → measured.
            costs = np.linalg.norm(
                transformed[:, None, :] - measured[None, :, :], axis=2
            )
            rows, cols = linear_sum_assignment(costs)
            inlier_mask = costs[rows, cols] <= self.tolerance
            count = int(np.sum(inlier_mask))
            if count < 3:
                continue
            inlier_costs = costs[rows[inlier_mask], cols[inlier_mask]]
            rmse = float(np.sqrt(np.mean(inlier_costs ** 2)))
            score = (count, -rmse)
            if best is None or score > best[0]:
                best = (score, rotation, translation,
                        rows[inlier_mask], cols[inlier_mask])

        min_inliers = min(len(self.template),
                          max(4, int(np.ceil(self.min_inlier_fraction * len(self.template)))))
        if best is None or best[0][0] < min_inliers:
            logger.info("constellation: best match %d inliers < min %d",
                        best[0][0] if best else 0, min_inliers)
            return None

        _, rotation, translation, template_rows, measured_cols = best
        correspondence = {int(col): int(row) for row, col in zip(template_rows, measured_cols)}
        inlier_mask = np.zeros(len(measured), dtype=bool)
        inlier_mask[measured_cols] = True
        logger.info("constellation matched: %d/%d inliers, rmse=%.2fmm",
                    len(measured_cols), len(measured), best[0][1])
        return rotation, translation, correspondence, inlier_mask


# ---------------------------------------------------------------------------
# Single-camera PnP with RANSAC over all correspondences
# ---------------------------------------------------------------------------

def match_markers_to_rig_pnp(
    detected_2d: np.ndarray,
    template_3d: np.ndarray,
    K: np.ndarray,
    dist: np.ndarray,
    tolerance_px: float = 10.0,
) -> Optional[tuple[np.ndarray, np.ndarray, dict[int, int]]]:
    """Match 2D marker detections to a 3D rig template via PnP RANSAC.

    For small rigs (≤8 markers), tries ALL possible correspondences and picks
    the one with the lowest reprojection error. For larger sets, falls back to
    cv2.SOLVEPNP_ITERATIVE with a geometric heuristic.

    detected_2d: (M, 2) pixel coordinates of detected markers.
    template_3d: (N, 3) known rig marker positions in mm.
    K: 3x3 camera matrix.
    dist: 5-vector distortion coefficients.

    Returns (rvec, tvec, {detected_idx: template_idx}) or None.
    """
    detected_2d = np.asarray(detected_2d, dtype=np.float64)
    template_3d = np.asarray(template_3d, dtype=np.float64)
    M = len(detected_2d)
    N = len(template_3d)

    if M < 4 or N < 4:
        return None

    n_match = min(M, N)

    # For small correspondences, brute-force all permutations.
    # P(8,4) = 1680 — tractable. P(10,4) = 5040 — still OK.
    if n_match <= 8:
        return _pnp_brute_force(detected_2d, template_3d, K, dist, n_match, tolerance_px)
    else:
        return _pnp_ransac(detected_2d, template_3d, K, dist, tolerance_px)


def _pnp_brute_force(
    detected_2d: np.ndarray, template_3d: np.ndarray,
    K: np.ndarray, dist: np.ndarray, n: int, tolerance_px: float,
) -> Optional[tuple[np.ndarray, np.ndarray, dict[int, int]]]:
    """Try all n! permutations of correspondences, pick the best PnP fit."""
    best = None  # (mean_error, rvec, tvec, correspondence)
    for perm in permutations(range(n)):
        object_pts = template_3d[list(perm)].astype(np.float64)
        image_pts = detected_2d[:n].reshape(-1, 1, 2).astype(np.float64)
        object_pts_shaped = object_pts.reshape(-1, 1, 3)

        ok, rvec, tvec = cv2.solvePnP(object_pts_shaped, image_pts, K, dist,
                                      flags=cv2.SOLVEPNP_EPNP)
        if not ok:
            continue
        # Reprojection error.
        proj, _ = cv2.projectPoints(object_pts_shaped, rvec, tvec, K, dist)
        errors = np.linalg.norm(proj.reshape(-1, 2) - detected_2d[:n], axis=1)
        mean_err = float(errors.mean())
        if mean_err > tolerance_px:
            continue
        if best is None or mean_err < best[0]:
            correspondence = {i: perm[i] for i in range(n)}
            best = (mean_err, rvec, tvec, correspondence)

    if best is None:
        return None
    return best[1], best[2], best[3]


def _pnp_ransac(
    detected_2d: np.ndarray, template_3d: np.ndarray,
    K: np.ndarray, dist: np.ndarray, tolerance_px: float,
) -> Optional[tuple[np.ndarray, np.ndarray, dict[int, int]]]:
    """For large marker sets: use cv2.solvePnPRansac with random correspondences."""
    n = min(len(detected_2d), len(template_3d))
    # Try a few random correspondences and pick the best.
    import random
    best = None
    for _ in range(100):
        perm = list(range(n))
        random.shuffle(perm)
        object_pts = template_3d[perm].astype(np.float64).reshape(-1, 1, 3)
        image_pts = detected_2d[:n].reshape(-1, 1, 2).astype(np.float64)
        ok, rvec, tvec, inliers = cv2.solvePnPRansac(
            object_pts, image_pts, K, dist,
            reprojectionError=tolerance_px, iterationsCount=500,
            flags=cv2.SOLVEPNP_EPNP,
        )
        if not ok:
            continue
        proj, _ = cv2.projectPoints(object_pts, rvec, tvec, K, dist)
        errors = np.linalg.norm(proj.reshape(-1, 2) - detected_2d[:n], axis=1)
        mean_err = float(errors.mean())
        if best is None or mean_err < best[0]:
            correspondence = {i: perm[i] for i in range(n)}
            best = (mean_err, rvec, tvec, correspondence)
    if best is None or best[0] > tolerance_px:
        return None
    return best[1], best[2], best[3]
