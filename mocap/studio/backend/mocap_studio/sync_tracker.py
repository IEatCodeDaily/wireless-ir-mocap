"""sync_tracker.py — synchronous (spatial) tracking.

All cameras capture at the same instant. Pipeline per frame:
  1. Ray-intersection reconstruction → clean 3D points (ray_reconstruction.py).
  2. Match 3D points to persistent Kalman tracks by position proximity.
  3. Update matched tracks, create new tracks for unmatched points.
  4. Coast unmatched tracks (predict forward, delete after timeout).

The cross-camera association is solved ENTIRELY by the ray solver (3D
intersection clustering). The Kalman filter only does temporal smoothing
and track identity maintenance — it never touches the correspondence problem.

This separation makes the spatial association robust (3D ray intersection
is geometrically strict) and the temporal tracking simple (nearest-neighbor
in 3D space, no image-space matching).
"""
from __future__ import annotations

import logging
import time
from dataclasses import dataclass, field
from typing import Optional

import numpy as np

from .ray_reconstruction import reconstruct, ReconstructedPoint

logger = logging.getLogger(__name__)


@dataclass
class Track:
    """A persistent 3D marker track with constant-velocity Kalman state."""
    track_id: int
    position: np.ndarray   # (3,) mm
    velocity: np.ndarray   # (3,) mm/s
    last_seen: float       # timestamp of last observation
    hits: int = 0
    misses: int = 0
    confirmed: bool = False
    covariance: np.ndarray = field(default_factory=lambda: np.eye(6) * 1000.0)


class SyncTracker:
    """Synchronous multi-camera tracker.

    Usage:
        tracker = SyncTracker()
        for frame_detections, timestamp in frame_stream:
            points_3d = tracker.process(frame_detections, cameras, timestamp)
    """

    def __init__(
        self,
        epipolar_gate_px: float = 5.0,
        intersection_threshold_mm: float = 12.0,
        cluster_threshold_mm: float = 20.0,
        min_cameras: int = 3,
        match_threshold_mm: float = 50.0,
        coast_timeout_s: float = 0.5,
        confirmation_hits: int = 1,
        process_noise: float = 2500.0,
        measurement_noise: float = 12.0,
    ):
        self._ray_params = dict(
            epipolar_gate_px=epipolar_gate_px,
            intersection_threshold_mm=intersection_threshold_mm,
            cluster_threshold_mm=cluster_threshold_mm,
            min_cameras=min_cameras,
        )
        self._match_threshold = match_threshold_mm
        self._coast_timeout = coast_timeout_s
        self._confirmation_hits = confirmation_hits
        self._process_noise = process_noise
        self._measurement_noise = measurement_noise
        self._tracks: dict[int, Track] = {}
        self._next_id = 0

    def process(
        self,
        detections: dict[int, list[tuple[float, float]]],
        cameras: dict,
        timestamp: float,
    ) -> list[tuple[int, np.ndarray, float]]:
        """Process one synchronized frame.

        Returns [(track_id, position(3,), confidence), ...] for confirmed tracks.
        """
        # 1. Ray reconstruction.
        recon_points = reconstruct(detections, cameras, **self._ray_params)

        # 2. Predict all tracks forward.
        for track in self._tracks.values():
            dt = timestamp - track.last_seen
            track.position = track.position + track.velocity * dt
            # Grow covariance.
            track.covariance[:3, :3] += np.eye(3) * self._process_noise * dt * dt

        # 3. Match recon points to tracks (nearest-neighbor in 3D).
        matched_tracks: set[int] = set()
        matched_points: set[int] = set()
        matches: list[tuple[int, int, float]] = []  # (track_id, point_idx, dist)

        for pi, rp in enumerate(recon_points):
            best_track = -1
            best_dist = self._match_threshold
            for tid, track in self._tracks.items():
                d = np.linalg.norm(rp.position - track.position)
                if d < best_dist:
                    best_dist = d
                    best_track = tid
            if best_track >= 0:
                matches.append((best_track, pi, best_dist))
                matched_tracks.add(best_track)
                matched_points.add(pi)

        # Greedy: sort matches by distance, assign.
        matches.sort(key=lambda m: m[2])
        assigned_tracks: set[int] = set()
        assigned_points: set[int] = set()
        for tid, pi, _ in matches:
            if tid in assigned_tracks or pi in assigned_points:
                continue
            self._update_track(tid, recon_points[pi], timestamp)
            assigned_tracks.add(tid)
            assigned_points.add(pi)

        # 4. Create new tracks for unmatched recon points.
        for pi, rp in enumerate(recon_points):
            if pi in assigned_points:
                continue
            self._create_track(rp, timestamp)

        # 5. Coast unmatched tracks.
        to_delete = []
        for tid, track in self._tracks.items():
            if tid not in assigned_tracks:
                track.misses += 1
                if timestamp - track.last_seen > self._coast_timeout:
                    to_delete.append(tid)
        for tid in to_delete:
            del self._tracks[tid]

        # 6. Return confirmed tracks.
        results = []
        for tid, track in self._tracks.items():
            if track.confirmed:
                dt = max(0.001, timestamp - track.last_seen)
                conf = np.exp(-4.0 * dt) if tid not in assigned_tracks else 1.0
                results.append((tid, track.position.copy(), conf))
        return results

    def _create_track(self, rp: ReconstructedPoint, timestamp: float):
        self._tracks[self._next_id] = Track(
            track_id=self._next_id,
            position=rp.position.copy(),
            velocity=np.zeros(3),
            last_seen=timestamp,
            hits=1,
            covariance=np.eye(6) * 1000.0,
        )
        self._next_id += 1

    def _update_track(self, tid: int, rp: ReconstructedPoint, timestamp: float):
        track = self._tracks[tid]
        dt = max(0.001, timestamp - track.last_seen)
        # Simple Kalman update.
        innovation = rp.position - track.position
        # Velocity estimate.
        new_vel = innovation / dt
        track.velocity = 0.5 * track.velocity + 0.5 * new_vel  # smoothed
        track.position = rp.position.copy()
        track.last_seen = timestamp
        track.hits += 1
        track.misses = 0
        if track.hits >= self._confirmation_hits:
            track.confirmed = True

    @property
    def n_tracks(self) -> int:
        return len(self._tracks)
