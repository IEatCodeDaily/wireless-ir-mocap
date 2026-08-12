"""extrinsic.py — production-grade multi-camera extrinsic calibration.

Pipeline:
  1. Capture frames from all cameras simultaneously.
  2. Detect IR markers (marker_detect.py — matched-filter pipeline).
  3. Per-camera PnP: match 2D detections to the 3D rig via brute-force or
     RANSAC over all correspondences (matcher.py). Gives initial R, t.
  4. Joint bundle adjustment: refine all camera poses + 3D points by
     minimizing total reprojection error (scipy least_squares, Cauchy loss).
  5. Write results to config/camera-extrinsic.json.

The matcher is order-invariant (triangle-edge RANSAC + Kabsch), so the rig
can be held in any orientation. No manual correspondence labeling needed.
"""
from __future__ import annotations

import asyncio
import logging
from dataclasses import dataclass, field
from itertools import permutations
from typing import Optional

import cv2
import numpy as np
from scipy.optimize import least_squares
from scipy.spatial.transform import Rotation

from . import config_io
from .marker_detect import detect_markers, Marker
from .matcher import match_markers_to_rig_pnp, ConstellationMatcher, fit_rigid_transform
from .tcp_stream import grab_frames
from .ws import hub

logger = logging.getLogger(__name__)


@dataclass
class ExtrinsicResult:
    camera_id: int
    R: list[list[float]]
    t: list[float]
    reproj_error: float
    n_points_matched: int


async def capture_from_all_cameras(cameras: list[tuple[int, str]],
                                   frames_per_cam: int = 5) -> dict[int, list[np.ndarray]]:
    """Capture frames from multiple cameras concurrently."""
    async def grab_one(cam_id: int, ip: str) -> tuple[int, list[np.ndarray]]:
        try:
            frames = await grab_frames(ip, 8080, count=frames_per_cam, max_fps=0)
            return cam_id, [f.gray for f in frames if f.gray is not None]
        except Exception as e:
            logger.warning("capture from cam %d (%s) failed: %s", cam_id, ip, e)
            return cam_id, []

    results = await asyncio.gather(*[grab_one(cid, ip) for cid, ip in cameras])
    return {cid: frames for cid, frames in results}


def solve_extrinsics(
    captures: dict[int, list[np.ndarray]],
    rig_points_3d: list[list[float]],
    intrinsics: dict[int, dict],
) -> list[ExtrinsicResult]:
    """Solve camera poses from captured frames + the rig constellation.

    Two-stage: per-camera PnP (order-invariant matcher) → joint BA.
    """
    rig = np.array(rig_points_3d, dtype=np.float64)
    results: list[ExtrinsicResult] = []

    # Stage 1: per-camera PnP with the order-invariant matcher.
    initial_poses: dict[int, tuple[np.ndarray, np.ndarray]] = {}  # cam_id → (rvec, tvec)
    per_cam_2d: dict[int, np.ndarray] = {}  # cam_id → matched 2D points in rig order

    for cam_id, frames in captures.items():
        if cam_id not in intrinsics:
            continue
        K = np.array(intrinsics[cam_id]["intrinsic_matrix"], dtype=np.float64)
        dist = np.array(intrinsics[cam_id]["distortion_coef"], dtype=np.float64)

        # Best frame = most markers detected.
        best_markers: list[Marker] = []
        for gray in frames:
            markers = detect_markers(gray, K, dist)
            if len(markers) > len(best_markers):
                best_markers = markers

        if len(best_markers) < 4:
            logger.info("cam %d: only %d markers (need ≥4), skipping", cam_id, len(best_markers))
            continue

        detected_2d = np.array([[m.cx, m.cy] for m in best_markers], dtype=np.float64)
        result = match_markers_to_rig_pnp(detected_2d, rig, K, dist, tolerance_px=15.0)
        if result is None:
            logger.info("cam %d: PnP matcher failed (%d markers)", cam_id, len(best_markers))
            continue

        rvec, tvec, correspondence = result
        initial_poses[cam_id] = (rvec, tvec)
        # Build the matched 2D points in rig order.
        matched_2d = np.array([detected_2d[det_idx] for det_idx, _ in
                               sorted(correspondence.items())], dtype=np.float64)
        per_cam_2d[cam_id] = matched_2d
        logger.info("cam %d: initial PnP solved, %d correspondences", cam_id, len(correspondence))

    if len(initial_poses) < 1:
        logger.warning("extrinsic: no cameras solved PnP successfully")
        return []

    # Stage 2: joint bundle adjustment.
    # Optimize all camera poses (6 DoF each, camera 0 fixed) to minimize
    # total reprojection error of the rig points across all cameras.
    cam_ids = sorted(initial_poses.keys())
    refined = _bundle_adjustment(cam_ids, initial_poses, per_cam_2d, rig, intrinsics)

    for cam_id in cam_ids:
        rvec, tvec = refined[cam_id]
        R, _ = cv2.Rodrigues(rvec)
        # Compute final reprojection error.
        K = np.array(intrinsics[cam_id]["intrinsic_matrix"], dtype=np.float64)
        dist = np.array(intrinsics[cam_id]["distortion_coef"], dtype=np.float64)
        proj, _ = cv2.projectPoints(rig[:len(per_cam_2d[cam_id])], rvec, tvec, K, dist)
        err = float(np.linalg.norm(proj.reshape(-1, 2) - per_cam_2d[cam_id], axis=1).mean())
        results.append(ExtrinsicResult(
            camera_id=cam_id,
            R=R.tolist(),
            t=tvec.flatten().tolist(),
            reproj_error=err,
            n_points_matched=len(per_cam_2d[cam_id]),
        ))
        logger.info("cam %d: BA refined, reproj=%.2fpx, %d pts", cam_id, err, len(per_cam_2d[cam_id]))

    return results


def _bundle_adjustment(
    cam_ids: list[int],
    initial_poses: dict[int, tuple[np.ndarray, np.ndarray]],
    per_cam_2d: dict[int, np.ndarray],
    rig: np.ndarray,
    intrinsics: dict[int, dict],
) -> dict[int, tuple[np.ndarray, np.ndarray]]:
    """Joint bundle adjustment of all camera poses.

    Parameters: for each camera (except the first, fixed as gauge): rotvec(3) + t(3) = 6.
    Cost: reprojection error of rig points across all cameras.
    Method: scipy.least_squares with Cauchy robust loss.
    """
    if len(cam_ids) <= 1:
        return initial_poses  # nothing to refine with 1 camera

    gauge_cam = cam_ids[0]
    free_cams = cam_ids[1:]

    # Build initial parameter vector.
    x0: list[float] = []
    for cam_id in free_cams:
        rvec, tvec = initial_poses[cam_id]
        rot = Rotation.from_rotvec(rvec.flatten())
        x0.extend(rot.as_rotvec().tolist())
        x0.extend(tvec.flatten().tolist())
    x0 = np.array(x0, dtype=np.float64)

    def residuals(x: np.ndarray) -> np.ndarray:
        """Full reprojection residual vector."""
        # Reconstruct poses from parameter vector.
        poses = {gauge_cam: initial_poses[gauge_cam]}
        idx = 0
        for cam_id in free_cams:
            rotvec = x[idx:idx + 3]
            t = x[idx + 3:idx + 6]
            idx += 6
            poses[cam_id] = (rotvec.reshape(3, 1), t.reshape(3, 1))

        res: list[float] = []
        for cam_id in cam_ids:
            rvec, tvec = poses[cam_id]
            K = np.array(intrinsics[cam_id]["intrinsic_matrix"], dtype=np.float64)
            dist = np.array(intrinsics[cam_id]["distortion_coef"], dtype=np.float64)
            pts2d = per_cam_2d[cam_id]
            n = len(pts2d)
            proj, _ = cv2.projectPoints(rig[:n].astype(np.float64), rvec, tvec, K, dist)
            diff = proj.reshape(-1, 2) - pts2d
            res.extend(diff.flatten())
        return np.array(res, dtype=np.float64)

    try:
        result = least_squares(
            residuals, x0, loss="cauchy", f_scale=2.0,
            ftol=1e-3, xtol=1e-4, max_nfev=200,
        )
        logger.info("BA converged: cost %.4f → %.4f in %d evals",
                    np.sum(residuals(x0) ** 2), np.sum(result.fun ** 2), result.nfev)
    except Exception as e:
        logger.warning("BA failed, using initial PnP: %s", e)
        return initial_poses

    # Unpack optimized parameters.
    refined = {gauge_cam: initial_poses[gauge_cam]}
    idx = 0
    for cam_id in free_cams:
        rotvec = result.x[idx:idx + 3]
        t = result.x[idx + 3:idx + 6]
        idx += 6
        refined[cam_id] = (rotvec.reshape(3, 1), t.reshape(3, 1))
    return refined


async def run_extrinsic_calibration(cameras: list[tuple[int, str]],
                                    rig_points_3d: list[list[float]],
                                    frames_per_cam: int = 5) -> list[ExtrinsicResult]:
    """Full extrinsic calibration: capture → detect → PnP → BA → save."""
    await hub.send_calibration("all", "extrinsic_capturing",
                               cameras=len(cameras), frames=frames_per_cam)
    captures = await capture_from_all_cameras(cameras, frames_per_cam)
    total_frames = sum(len(f) for f in captures.values())
    await hub.send_calibration("all", "extrinsic_detecting", total_frames=total_frames)

    intrinsics_list = config_io.read_intrinsics()
    intrinsics = {e["camera_id"]: e for e in intrinsics_list}
    results = solve_extrinsics(captures, rig_points_3d, intrinsics)

    for r in results:
        config_io.upsert_extrinsic(r.camera_id, r.R, r.t)

    await hub.send_calibration("all", "extrinsic_done",
                               n_solved=len(results),
                               results=[{
                                   "camera_id": r.camera_id,
                                   "reproj_error": r.reproj_error,
                                   "n_points": r.n_points_matched,
                               } for r in results])
    return results
