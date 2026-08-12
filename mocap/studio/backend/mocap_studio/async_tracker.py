"""async_tracker.py — world-model Kalman tracker for asynchronous cameras.

The world model = one constant-velocity Kalman filter per tracked marker,
maintaining [x, y, z, vx, vy, vz] in world coordinates.

Each camera's arrival is a MEASUREMENT UPDATE to the world model:
  1. PREDICT: propagate all tracks to this camera's capture timestamp.
  2. PROJECT: project each predicted 3D position into this camera's image.
  3. MATCH: Hungarian assignment of 2D detections to projected track positions.
  4. UPDATE: for each match, compute the measurement Jacobian J = d(pixel)/d(world),
     then apply the Kalman update: x += K * (z - H*x) where H = J @ F_pos.
  5. COAST: unmatched tracks predict forward, delete after timeout.

Key design rules:
  - NEVER create new tracks from single-camera detections (causes false positives).
  - Seed tracks from multi-view triangulation (ray solver on first synchronized frame).
  - New tracks can only appear on synchronized "consensus" frames (all cameras arrive).
  - Between consensus frames, only update existing tracks — don't create new ones.
"""
from __future__ import annotations

import logging
import time
from dataclasses import dataclass, field
from typing import Optional

import numpy as np
from scipy.optimize import linear_sum_assignment

logger = logging.getLogger(__name__)


@dataclass
class WorldTrack:
    """One marker in the world model — 6D Kalman state."""
    track_id: int
    state: np.ndarray         # [x, y, z, vx, vy, vz] in mm / mm/s
    covariance: np.ndarray    # 6x6
    last_update_time: float
    hits: int = 0
    misses: int = 0
    confirmed: bool = False


class AsyncTracker:
    """World-model Kalman tracker for asynchronous multi-camera tracking.

    Usage:
        tracker = AsyncTracker()
        # Seed from multi-view triangulation on first synchronized frame:
        tracker.seed_from_3d(points_3d, timestamp)
        # Then feed each camera one at a time:
        for cam_id, timestamp in staggered_sequence:
            confirmed = tracker.camera_update(cam_id, detections, cameras, timestamp)
    """

    def __init__(
        self,
        gate_px: float = 30.0,
        ambiguity_margin_px: float = 5.0,
        coast_timeout_s: float = 0.5,
        confirmation_hits: int = 3,
        process_accel_sigma: float = 2500.0,
        measurement_sigma_px: float = 3.0,
    ):
        self._gate_px = gate_px
        self._ambiguity_margin = ambiguity_margin_px
        self._coast_timeout = coast_timeout_s
        self._confirmation_hits = confirmation_hits
        self._process_sigma = process_accel_sigma
        self._meas_sigma = measurement_sigma_px
        self._tracks: dict[int, WorldTrack] = {}
        self._next_id = 0

    @property
    def n_tracks(self) -> int:
        return len(self._tracks)

    def seed_from_3d(self, points_3d: list[np.ndarray], timestamp: float):
        """Seed the world model from multi-view triangulation results."""
        existing = [t.state[:3].copy() for t in self._tracks.values()]
        for pt in points_3d:
            if any(np.linalg.norm(pt - ep) < 30.0 for ep in existing):
                continue
            state = np.zeros(6, dtype=np.float64)
            state[:3] = pt
            self._tracks[self._next_id] = WorldTrack(
                track_id=self._next_id,
                state=state,
                covariance=np.eye(6, dtype=np.float64) * 1000.0,
                last_update_time=timestamp,
                hits=self._confirmation_hits,  # pre-confirmed
                confirmed=True,
            )
            existing.append(pt)
            self._next_id += 1

    def camera_update(
        self,
        cam_id: int,
        detections: list[tuple[float, float]],
        cameras: dict,
        timestamp: float,
    ) -> list[tuple[int, np.ndarray, float]]:
        """Process one camera's frame as a measurement update.

        Returns [(track_id, position(3,), confidence), ...] for confirmed tracks.
        """
        ct = cameras[cam_id]

        # 1. PREDICT all tracks to this timestamp.
        for track in self._tracks.values():
            self._predict(track, timestamp)

        if not self._tracks or not detections:
            self._coast(set(), timestamp)
            return self._confirmed()

        # 2. PROJECT tracks into this camera.
        proj_ids = []
        projections = []
        for tid in sorted(self._tracks.keys()):
            pos = self._tracks[tid].state[:3]
            Xc = ct.R @ pos + ct.t
            if Xc[2] <= 1e-6:
                continue
            proj_ids.append(tid)
            projections.append((ct.K @ Xc)[:2] / Xc[2])

        if not projections:
            self._coast(set(), timestamp)
            return self._confirmed()

        # 3. MATCH (Hungarian + ambiguity rejection).
        n_tracks = len(proj_ids)
        n_dets = len(detections)
        costs = np.full((n_tracks, n_dets), 1e6)
        for ti in range(n_tracks):
            for di in range(n_dets):
                d = np.linalg.norm(projections[ti] - np.array(detections[di]))
                if d <= self._gate_px:
                    costs[ti, di] = d

        rows, cols = linear_sum_assignment(costs)
        matched: set[int] = set()
        for r, c in zip(rows, cols):
            if costs[r, c] > self._gate_px:
                continue
            # Ambiguity check.
            row_s = np.sort(costs[r, :])
            col_s = np.sort(costs[:, c])
            if len(row_s) > 1 and row_s[1] - row_s[0] < self._ambiguity_margin:
                continue
            if len(col_s) > 1 and col_s[1] - col_s[0] < self._ambiguity_margin:
                continue

            tid = proj_ids[r]
            # 4. KALMAN UPDATE.
            self._measurement_update(tid, detections[c], ct, timestamp)
            matched.add(tid)

        # 5. COAST unmatched.
        self._coast(matched, timestamp)
        return self._confirmed()

    def _predict(self, track: WorldTrack, timestamp: float):
        dt = max(0.0, timestamp - track.last_update_time)
        if dt < 1e-9:
            return
        F = np.eye(6, dtype=np.float64)
        F[:3, 3:] = np.eye(3) * dt
        track.state = F @ track.state
        g = np.vstack((np.eye(3) * (0.5 * dt * dt), np.eye(3) * dt))
        Q = (self._process_sigma ** 2) * (g @ g.T)
        track.covariance = F @ track.covariance @ F.T + Q
        track.last_update_time = timestamp

    def _measurement_update(self, tid: int, pixel: tuple[float, float], ct, timestamp: float):
        """Apply 2D pixel measurement to update 3D Kalman state."""
        track = self._tracks[tid]
        pos = track.state[:3]

        Xc = ct.R @ pos + ct.t
        if Xc[2] <= 1e-6:
            return

        fx, fy = ct.K[0, 0], ct.K[1, 1]
        z_pred = np.array([fx * Xc[0] / Xc[2], fy * Xc[1] / Xc[2]])
        innovation = np.array(pixel) - z_pred

        # Jacobian: d(pixel) / d(X_cam).
        z = Xc[2]
        J_cam = np.array([
            [fx / z, 0, -fx * Xc[0] / (z * z)],
            [0, fy / z, -fy * Xc[1] / (z * z)],
        ])
        # Chain rule: d(pixel) / d(world) = J_cam @ R.
        H = np.zeros((2, 6), dtype=np.float64)
        H[:, :3] = J_cam @ ct.R

        R = np.eye(2) * (self._meas_sigma ** 2)
        S = H @ track.covariance @ H.T + R
        K = track.covariance @ H.T @ np.linalg.inv(S)

        track.state = track.state + K @ innovation
        track.covariance = (np.eye(6) - K @ H) @ track.covariance
        track.last_update_time = timestamp
        track.hits += 1
        track.misses = 0
        if track.hits >= self._confirmation_hits:
            track.confirmed = True

    def _coast(self, matched: set[int], timestamp: float):
        for tid in list(self._tracks.keys()):
            if tid not in matched:
                self._tracks[tid].misses += 1
                if timestamp - self._tracks[tid].last_update_time > self._coast_timeout:
                    del self._tracks[tid]

    def _confirmed(self) -> list[tuple[int, np.ndarray, float]]:
        return [(tid, t.state[:3].copy(), max(0.0, 1.0 - 0.1 * t.misses))
                for tid, t in sorted(self._tracks.items()) if t.confirmed]
