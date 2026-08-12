"""Stateful, ambiguity-aware association for dense IR marker fields.

The old pipeline selected the nearest point to each epipolar line independently.
That is fast, but a dense or regular marker pattern produces many equally plausible
line matches and the greedy choices become cross-matches.  This module instead:

1. predicts persistent 3-D tracks to every camera's capture timestamp;
2. performs one-to-one, gated assignment in each image;
3. triangulates only the surviving observations and rejects large 3-D innovations;
4. bootstraps new tracks from multi-view consensus, never from one epipolar pair;
5. drops ambiguous observations rather than forcing an identity switch.

All world-space quantities use the units of the camera extrinsics (millimetres for
the supplied configuration).  Timestamps are seconds.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from itertools import combinations, permutations
from typing import Dict, Iterable, List, Optional, Sequence, Tuple

import numpy as np
from scipy.optimize import linear_sum_assignment

from .capture import Point3D
from .params import ExtrinsicParams, IntrinsicParams


@dataclass(frozen=True)
class MarkerObservation:
    camera_id: int
    point_index: int
    xy: np.ndarray
    timestamp: float

    @property
    def key(self) -> Tuple[int, int]:
        return self.camera_id, self.point_index


@dataclass
class AssociationConfig:
    epipolar_gate_px: float = 5.0
    bootstrap_reprojection_gate_px: float = 5.0
    track_reprojection_gate_px: float = 14.0
    ambiguity_margin_px: float = 1.5
    maximum_reprojection_rmse_px: float = 4.0
    minimum_bootstrap_views: int = 3
    minimum_ray_angle_deg: float = 1.0
    maximum_position_innovation: float = 300.0
    maximum_speed: float = 5000.0
    confirmation_hits: int = 2
    maximum_missed_updates: int = 8
    maximum_coast_seconds: float = 0.25
    process_acceleration_sigma: float = 2500.0
    measurement_sigma: float = 12.0
    constellation_distance_tolerance: float = 25.0
    maximum_constellation_pose_hypotheses: int = 128
    enforce_unknown_pair_distances: bool = False


@dataclass
class MarkerTrack:
    track_id: int
    state: np.ndarray
    covariance: np.ndarray
    last_timestamp: float
    last_observed_timestamp: float
    hits: int = 1
    misses: int = 0
    confirmed: bool = False

    def predicted(self, timestamp: float, acceleration_sigma: float) -> Tuple[np.ndarray, np.ndarray]:
        dt = max(0.0, float(timestamp - self.last_timestamp))
        transition = np.eye(6, dtype=np.float64)
        transition[:3, 3:] = np.eye(3) * dt
        g = np.vstack((np.eye(3) * (0.5 * dt * dt), np.eye(3) * dt))
        process_noise = (acceleration_sigma * acceleration_sigma) * (g @ g.T)
        return transition @ self.state, transition @ self.covariance @ transition.T + process_noise


@dataclass
class ReconstructionDiagnostics:
    raw_pair_combinations: int = 0
    epipolar_survivors: int = 0
    consensus_hypotheses: int = 0
    rejected_ambiguous_assignments: int = 0
    rejected_innovations: int = 0
    active_tracks: int = 0
    confirmed_tracks: int = 0
    predicted_tracks: int = 0


@dataclass
class _Hypothesis:
    position: np.ndarray
    observations: List[MarkerObservation]
    reprojection_rmse: float
    ray_angle_deg: float

    @property
    def keys(self) -> frozenset[Tuple[int, int]]:
        return frozenset(observation.key for observation in self.observations)


def _skew(vector: np.ndarray) -> np.ndarray:
    x, y, z = np.asarray(vector, dtype=np.float64).reshape(3)
    return np.array([[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]])


def camera_center(extrinsic: ExtrinsicParams) -> np.ndarray:
    return -extrinsic.R.T @ extrinsic.t


def fundamental_matrix(
    intrinsic_a: IntrinsicParams,
    extrinsic_a: ExtrinsicParams,
    intrinsic_b: IntrinsicParams,
    extrinsic_b: ExtrinsicParams,
) -> np.ndarray:
    """Compute F mapping points in camera A to epipolar lines in camera B."""
    relative_rotation = extrinsic_b.R @ extrinsic_a.R.T
    relative_translation = extrinsic_b.t - relative_rotation @ extrinsic_a.t
    essential = _skew(relative_translation) @ relative_rotation
    fundamental = np.linalg.inv(intrinsic_b.matrix).T @ essential @ np.linalg.inv(intrinsic_a.matrix)
    norm = np.linalg.norm(fundamental)
    return fundamental / norm if norm > 0 else fundamental


def symmetric_epipolar_distance(point_a: np.ndarray, point_b: np.ndarray, fundamental: np.ndarray) -> float:
    homogeneous_a = np.array([point_a[0], point_a[1], 1.0], dtype=np.float64)
    homogeneous_b = np.array([point_b[0], point_b[1], 1.0], dtype=np.float64)
    line_b = fundamental @ homogeneous_a
    line_a = fundamental.T @ homogeneous_b
    numerator = abs(float(homogeneous_b @ fundamental @ homogeneous_a))
    denominator_b = max(1e-12, float(np.hypot(line_b[0], line_b[1])))
    denominator_a = max(1e-12, float(np.hypot(line_a[0], line_a[1])))
    return 0.5 * (numerator / denominator_a + numerator / denominator_b)


def project_point(
    point_world: np.ndarray,
    intrinsic: IntrinsicParams,
    extrinsic: ExtrinsicParams,
) -> Optional[np.ndarray]:
    point_camera = extrinsic.R @ np.asarray(point_world, dtype=np.float64) + extrinsic.t
    if point_camera[2] <= 1e-6:
        return None
    pixel_homogeneous = intrinsic.matrix @ point_camera
    return pixel_homogeneous[:2] / pixel_homogeneous[2]


def _projection_matrix(
    intrinsic: IntrinsicParams,
    extrinsic: ExtrinsicParams,
    velocity: np.ndarray,
    observation_timestamp: float,
    reference_timestamp: float,
) -> np.ndarray:
    # X(t_i) = X(t_ref) + v * (t_i - t_ref).  Moving the known velocity
    # term into the camera translation lets ordinary DLT solve X(t_ref).
    dt = float(observation_timestamp - reference_timestamp)
    adjusted_translation = extrinsic.t + extrinsic.R @ (velocity * dt)
    return intrinsic.matrix @ np.column_stack((extrinsic.R, adjusted_translation))


def triangulate_observations(
    observations: Sequence[MarkerObservation],
    intrinsics: Dict[int, IntrinsicParams],
    extrinsics: Dict[int, ExtrinsicParams],
    reference_timestamp: Optional[float] = None,
    velocity: Optional[np.ndarray] = None,
) -> Optional[np.ndarray]:
    if len(observations) < 2:
        return None
    reference_timestamp = (
        max(observation.timestamp for observation in observations)
        if reference_timestamp is None else float(reference_timestamp)
    )
    velocity = np.zeros(3, dtype=np.float64) if velocity is None else np.asarray(velocity, dtype=np.float64)
    rows = []
    for observation in observations:
        projection = _projection_matrix(
            intrinsics[observation.camera_id], extrinsics[observation.camera_id],
            velocity, observation.timestamp, reference_timestamp,
        )
        u, v = observation.xy
        rows.append(u * projection[2] - projection[0])
        rows.append(v * projection[2] - projection[1])
    design = np.asarray(rows, dtype=np.float64)
    # DLT needs the right singular vector with the smallest singular value.
    # The equivalent 4x4 symmetric eigenproblem is materially faster for the
    # tiny matrices processed at 100+ Hz.
    _, eigenvectors = np.linalg.eigh(design.T @ design)
    homogeneous = eigenvectors[:, 0]
    if abs(homogeneous[3]) < 1e-12:
        return None
    point = homogeneous[:3] / homogeneous[3]
    if not np.all(np.isfinite(point)):
        return None
    for observation in observations:
        dt = observation.timestamp - reference_timestamp
        point_at_capture = point + velocity * dt
        depth = (extrinsics[observation.camera_id].R @ point_at_capture + extrinsics[observation.camera_id].t)[2]
        if depth <= 1e-6:
            return None
    return point


def reprojection_errors(
    point_at_reference: np.ndarray,
    observations: Sequence[MarkerObservation],
    intrinsics: Dict[int, IntrinsicParams],
    extrinsics: Dict[int, ExtrinsicParams],
    reference_timestamp: float,
    velocity: Optional[np.ndarray] = None,
) -> np.ndarray:
    velocity = np.zeros(3, dtype=np.float64) if velocity is None else np.asarray(velocity, dtype=np.float64)
    errors = []
    for observation in observations:
        point = point_at_reference + velocity * (observation.timestamp - reference_timestamp)
        projected = project_point(point, intrinsics[observation.camera_id], extrinsics[observation.camera_id])
        errors.append(np.inf if projected is None else np.linalg.norm(projected - observation.xy))
    return np.asarray(errors, dtype=np.float64)


def maximum_ray_angle_deg(position: np.ndarray, observations: Sequence[MarkerObservation], extrinsics: Dict[int, ExtrinsicParams]) -> float:
    directions = []
    for observation in observations:
        direction = np.asarray(position) - camera_center(extrinsics[observation.camera_id])
        norm = np.linalg.norm(direction)
        if norm > 0:
            directions.append(direction / norm)
    maximum = 0.0
    for first, second in combinations(directions, 2):
        maximum = max(maximum, float(np.degrees(np.arccos(np.clip(first @ second, -1.0, 1.0)))))
    return maximum


class SpatiotemporalMarkerTracker:
    """Persistent multi-camera marker tracker with conservative association."""

    def __init__(
        self,
        config: Optional[AssociationConfig] = None,
        constellation_points: Optional[np.ndarray] = None,
    ) -> None:
        self.config = config or AssociationConfig()
        self.tracks: Dict[int, MarkerTrack] = {}
        self.next_track_id = 0
        self.constellation_points = None
        if constellation_points is not None:
            points = np.asarray(constellation_points, dtype=np.float64)
            if points.ndim != 2 or points.shape[1] not in (2, 3):
                raise ValueError("constellation_points must be shaped (N, 2) or (N, 3)")
            if points.shape[1] == 2:
                points = np.column_stack((points, np.zeros(len(points))))
            self.constellation_points = points
        self.reference_track_distances: Dict[Tuple[int, int], float] = {}
        self.constellation_rotation: Optional[np.ndarray] = None
        self.constellation_translation: Optional[np.ndarray] = None
        self._prediction_cache: Dict[Tuple[int, float], Tuple[np.ndarray, np.ndarray]] = {}
        self._constellation_triangle_sources = np.empty((0, 3, 3), dtype=np.float64)
        self._constellation_triangle_edges = np.empty((0, 3), dtype=np.float64)
        if self.constellation_points is not None:
            triangle_sources = []
            triangle_edges = []
            for indices in combinations(range(len(self.constellation_points)), 3):
                triangle = self.constellation_points[list(indices)]
                if np.linalg.norm(np.cross(triangle[1] - triangle[0], triangle[2] - triangle[0])) < 1e-6:
                    continue
                for ordering in permutations(range(3)):
                    source = triangle[list(ordering)]
                    triangle_sources.append(source)
                    triangle_edges.append([
                        np.linalg.norm(source[0] - source[1]),
                        np.linalg.norm(source[0] - source[2]),
                        np.linalg.norm(source[1] - source[2]),
                    ])
            if triangle_sources:
                self._constellation_triangle_sources = np.asarray(triangle_sources, dtype=np.float64)
                self._constellation_triangle_edges = np.asarray(triangle_edges, dtype=np.float64)
        self.diagnostics = ReconstructionDiagnostics()

    def _predict(self, track_id: int, timestamp: float) -> Tuple[np.ndarray, np.ndarray]:
        key = (track_id, float(timestamp))
        if key not in self._prediction_cache:
            self._prediction_cache[key] = self.tracks[track_id].predicted(
                timestamp, self.config.process_acceleration_sigma,
            )
        return self._prediction_cache[key]

    def _invalidate_prediction(self, track_id: int) -> None:
        for key in [item for item in self._prediction_cache if item[0] == track_id]:
            del self._prediction_cache[key]

    def update(
        self,
        camera_points: Dict[int, np.ndarray],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
        camera_timestamps: Dict[int, float] | float,
    ) -> Tuple[List[Point3D], ReconstructionDiagnostics]:
        if isinstance(camera_timestamps, (float, int)):
            camera_timestamps = {camera_id: float(camera_timestamps) for camera_id in camera_points}
        frame_timestamp = max(float(value) for value in camera_timestamps.values())
        self._prediction_cache.clear()
        observations_by_camera = {
            camera_id: [
                MarkerObservation(camera_id, index, np.asarray(point, dtype=np.float64), float(camera_timestamps[camera_id]))
                for index, point in enumerate(np.asarray(points, dtype=np.float64))
            ]
            for camera_id, points in camera_points.items()
        }
        self.diagnostics = ReconstructionDiagnostics()
        preexisting_track_ids = set(self.tracks)
        used: set[Tuple[int, int]] = set()

        assignments = self._assign_predictions(observations_by_camera, intrinsics, extrinsics)
        assigned_positions = self._triangulate_assigned_tracks(assignments, intrinsics, extrinsics)
        updated_track_ids = set()
        for track_id, observations in assignments.items():
            if len(observations) < 2:
                continue
            position = assigned_positions.get(track_id)
            if position is not None and self._update_track(
                track_id, observations, intrinsics, extrinsics, position=position,
            ):
                updated_track_ids.add(track_id)
                used.update(observation.key for observation in observations)

        unmatched = {
            camera_id: [observation for observation in observations if observation.key not in used]
            for camera_id, observations in observations_by_camera.items()
        }
        constellation_ids: Dict[int, int] = {}
        if self.constellation_points is not None and self.tracks:
            self._update_constellation_pose(updated_track_ids)
            selected_hypotheses = self._recover_missing_constellation_points(
                [], constellation_ids, unmatched, intrinsics, extrinsics,
                template_ids_to_recover=set(range(len(self.constellation_points))) - updated_track_ids,
            )
        else:
            hypotheses = self._bootstrap_hypotheses(unmatched, intrinsics, extrinsics)
            selected_hypotheses = self._select_disjoint_hypotheses(hypotheses, used)
        if self.constellation_points is not None and not self.tracks:
            selected_hypotheses, constellation_ids = self._gate_with_known_constellation(selected_hypotheses)
            selected_hypotheses = self._recover_missing_constellation_points(
                selected_hypotheses, constellation_ids, unmatched, intrinsics, extrinsics,
            )
        for hypothesis in selected_hypotheses:
            requested_id = constellation_ids.get(id(hypothesis))
            if requested_id is not None and requested_id in self.tracks:
                if not self._update_track(requested_id, hypothesis.observations, intrinsics, extrinsics):
                    continue
                track = self.tracks[requested_id]
            else:
                reference_timestamp = max(item.timestamp for item in hypothesis.observations)
                if requested_id is None and any(
                    np.linalg.norm(
                        self._predict(existing_id, reference_timestamp)[0][:3]
                        - hypothesis.position
                    ) < self.config.maximum_position_innovation
                    for existing_id in preexisting_track_ids
                    if existing_id in self.tracks
                ):
                    continue
                track = self._new_track(hypothesis, requested_id)
            updated_track_ids.add(track.track_id)
            used.update(hypothesis.keys)

        if self.constellation_points is not None and self.tracks:
            # The pose was already updated before recovery. Refit only when new
            # missing-marker measurements were actually added.
            if selected_hypotheses:
                self._update_constellation_pose(updated_track_ids)
            self._propagate_rigid_constellation(frame_timestamp, updated_track_ids)

        for track_id in list(self.tracks):
            track = self.tracks[track_id]
            if track_id not in updated_track_ids:
                is_known_constellation_marker = (
                    self.constellation_points is not None and track_id < len(self.constellation_points)
                )
                if not is_known_constellation_marker:
                    # Coast an occluded unknown marker to the current fusion
                    # time. Covariance grows, so reacquisition gates expand in a
                    # physically meaningful way instead of comparing to a stale
                    # frozen point.
                    track.state, track.covariance = self._predict(track_id, frame_timestamp)
                    track.last_timestamp = frame_timestamp
                    self._invalidate_prediction(track_id)
                track.misses += 1
            is_known_constellation_marker = (
                self.constellation_points is not None and track_id < len(self.constellation_points)
            )
            coast_time = frame_timestamp - track.last_observed_timestamp
            if coast_time > self.config.maximum_coast_seconds and not is_known_constellation_marker:
                del self.tracks[track_id]

        self._learn_rigid_distances()
        output = []
        for track in sorted(self.tracks.values(), key=lambda item: item.track_id):
            if not track.confirmed:
                continue
            observed = track.track_id in updated_track_ids
            hit_confidence = min(1.0, track.hits / max(1, self.config.confirmation_hits + 2))
            coast_confidence = float(np.exp(-4.0 * max(0.0, frame_timestamp - track.last_observed_timestamp)))
            output.append(Point3D(
                float(track.state[0]), float(track.state[1]), float(track.state[2]),
                track_id=track.track_id,
                confidence=float(hit_confidence * coast_confidence),
                velocity=track.state[3:].copy(),
                observed=observed,
            ))
        self.diagnostics.active_tracks = len(self.tracks)
        self.diagnostics.confirmed_tracks = len(output)
        self.diagnostics.predicted_tracks = sum(not point.observed for point in output)
        return output, self.diagnostics

    def _assign_predictions(
        self,
        observations_by_camera: Dict[int, List[MarkerObservation]],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
    ) -> Dict[int, List[MarkerObservation]]:
        assignments: Dict[int, List[MarkerObservation]] = {track_id: [] for track_id in self.tracks}
        track_ids = sorted(self.tracks)
        if not track_ids:
            return assignments
        states = np.asarray([self.tracks[track_id].state for track_id in track_ids])
        covariances = np.asarray([self.tracks[track_id].covariance for track_id in track_ids])
        last_timestamps = np.asarray([self.tracks[track_id].last_timestamp for track_id in track_ids])
        for camera_id, observations in observations_by_camera.items():
            if not observations:
                continue
            timestamp = observations[0].timestamp
            dt = np.maximum(0.0, timestamp - last_timestamps)
            positions = states[:, :3] + states[:, 3:] * dt[:, None]
            extrinsic = extrinsics[camera_id]
            camera_positions = positions @ extrinsic.R.T + extrinsic.t
            homogeneous = camera_positions @ intrinsics[camera_id].matrix.T
            valid_depth = camera_positions[:, 2] > 1e-6
            pixels = np.zeros((len(track_ids), 2), dtype=np.float64)
            pixels[valid_depth] = homogeneous[valid_depth, :2] / homogeneous[valid_depth, 2, None]
            observed_xy = np.asarray([item.xy for item in observations])
            costs = np.linalg.norm(pixels[:, None, :] - observed_xy[None, :, :], axis=2)
            trace_pp = np.trace(covariances[:, :3, :3], axis1=1, axis2=2)
            trace_cross = np.trace(
                covariances[:, :3, 3:] + covariances[:, 3:, :3], axis1=1, axis2=2,
            )
            trace_vv = np.trace(covariances[:, 3:, 3:], axis1=1, axis2=2)
            process_trace = 0.75 * (self.config.process_acceleration_sigma ** 2) * (dt ** 4)
            predicted_position_trace = trace_pp + dt * trace_cross + (dt ** 2) * trace_vv + process_trace
            position_sigma = np.sqrt(np.maximum(0.0, predicted_position_trace / 3.0))
            adaptive_gates = self.config.track_reprojection_gate_px + np.minimum(16.0, position_sigma * 0.02)
            costs[(~valid_depth)[:, None] | (costs > adaptive_gates[:, None])] = np.inf
            finite = np.isfinite(costs)
            if not np.any(finite):
                continue
            safe_costs = np.where(finite, costs, 1e9)
            rows, columns = linear_sum_assignment(safe_costs)
            for row, column in zip(rows, columns):
                selected = costs[row, column]
                if not np.isfinite(selected):
                    continue
                row_alternatives = np.delete(costs[row], column)
                column_alternatives = np.delete(costs[:, column], row)
                row_second = np.min(row_alternatives) if np.any(np.isfinite(row_alternatives)) else np.inf
                column_second = np.min(column_alternatives) if np.any(np.isfinite(column_alternatives)) else np.inf
                margin = min(row_second - selected, column_second - selected)
                if margin < self.config.ambiguity_margin_px:
                    self.diagnostics.rejected_ambiguous_assignments += 1
                    continue
                assignments[track_ids[row]].append(observations[column])
        return assignments

    def _triangulate_assigned_tracks(
        self,
        assignments: Dict[int, List[MarkerObservation]],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
    ) -> Dict[int, np.ndarray]:
        """Batch the small DLT eigenproblems for the steady-state hot path."""
        groups: Dict[int, List[Tuple[int, List[MarkerObservation], float, np.ndarray, np.ndarray]]] = {}
        for track_id, observations in assignments.items():
            if len(observations) < 2:
                continue
            reference_timestamp = max(item.timestamp for item in observations)
            predicted_state, _ = self._predict(track_id, reference_timestamp)
            rows = []
            for observation in observations:
                projection = _projection_matrix(
                    intrinsics[observation.camera_id], extrinsics[observation.camera_id],
                    predicted_state[3:], observation.timestamp, reference_timestamp,
                )
                u, v = observation.xy
                rows.append(u * projection[2] - projection[0])
                rows.append(v * projection[2] - projection[1])
            groups.setdefault(len(rows), []).append((
                track_id, observations, reference_timestamp,
                predicted_state, np.asarray(rows, dtype=np.float64),
            ))

        positions = {}
        for items in groups.values():
            designs = np.stack([item[4] for item in items])
            normal_matrices = np.einsum("nri,nrj->nij", designs, designs)
            _, eigenvectors = np.linalg.eigh(normal_matrices)
            homogeneous_batch = eigenvectors[:, :, 0]
            for item, homogeneous in zip(items, homogeneous_batch):
                track_id, observations, reference_timestamp, predicted_state, _ = item
                if abs(homogeneous[3]) < 1e-12:
                    continue
                point = homogeneous[:3] / homogeneous[3]
                if not np.all(np.isfinite(point)):
                    continue
                if any(
                    (
                        extrinsics[observation.camera_id].R
                        @ (point + predicted_state[3:] * (observation.timestamp - reference_timestamp))
                        + extrinsics[observation.camera_id].t
                    )[2] <= 1e-6
                    for observation in observations
                ):
                    continue
                positions[track_id] = point
        return positions

    def _update_track(
        self,
        track_id: int,
        observations: List[MarkerObservation],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
        position: Optional[np.ndarray] = None,
    ) -> bool:
        track = self.tracks[track_id]
        reference_timestamp = max(observation.timestamp for observation in observations)
        predicted_state, predicted_covariance = self._predict(track_id, reference_timestamp)
        if position is None:
            position = triangulate_observations(
                observations, intrinsics, extrinsics, reference_timestamp, predicted_state[3:]
            )
        if position is None:
            return False
        errors = reprojection_errors(
            position, observations, intrinsics, extrinsics, reference_timestamp, predicted_state[3:],
        )
        if float(np.sqrt(np.mean(errors * errors))) > self.config.maximum_reprojection_rmse_px:
            return False
        innovation = position - predicted_state[:3]
        dt = max(1e-3, reference_timestamp - track.last_timestamp)
        maximum_innovation = self.config.maximum_position_innovation + self.config.maximum_speed * dt
        if np.linalg.norm(innovation) > maximum_innovation:
            self.diagnostics.rejected_innovations += 1
            return False
        if not self._rigid_innovation_is_valid(track_id, position, reference_timestamp):
            self.diagnostics.rejected_innovations += 1
            return False

        measurement_covariance = np.eye(3) * (self.config.measurement_sigma ** 2)
        observation_matrix = np.column_stack((np.eye(3), np.zeros((3, 3))))
        innovation_covariance = observation_matrix @ predicted_covariance @ observation_matrix.T + measurement_covariance
        cross_covariance = predicted_covariance @ observation_matrix.T
        gain = np.linalg.solve(innovation_covariance, cross_covariance.T).T
        updated_state = predicted_state + gain @ innovation
        updated_covariance = (np.eye(6) - gain @ observation_matrix) @ predicted_covariance
        speed = np.linalg.norm(updated_state[3:])
        if speed > self.config.maximum_speed:
            updated_state[3:] *= self.config.maximum_speed / speed
        track.state = updated_state
        track.covariance = updated_covariance
        track.last_timestamp = reference_timestamp
        track.last_observed_timestamp = reference_timestamp
        track.hits += 1
        track.misses = 0
        track.confirmed = track.hits >= self.config.confirmation_hits
        self._invalidate_prediction(track_id)
        return True

    def _bootstrap_hypotheses(
        self,
        observations_by_camera: Dict[int, List[MarkerObservation]],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
    ) -> List[_Hypothesis]:
        camera_ids = sorted(camera_id for camera_id, values in observations_by_camera.items() if values)
        hypotheses: Dict[frozenset[Tuple[int, int]], _Hypothesis] = {}
        for camera_a, camera_b in combinations(camera_ids, 2):
            fundamental = fundamental_matrix(
                intrinsics[camera_a], extrinsics[camera_a], intrinsics[camera_b], extrinsics[camera_b],
            )
            for observation_a in observations_by_camera[camera_a]:
                for observation_b in observations_by_camera[camera_b]:
                    self.diagnostics.raw_pair_combinations += 1
                    epipolar_distance = symmetric_epipolar_distance(observation_a.xy, observation_b.xy, fundamental)
                    if epipolar_distance > self.config.epipolar_gate_px:
                        continue
                    self.diagnostics.epipolar_survivors += 1
                    anchors = [observation_a, observation_b]
                    reference_timestamp = max(item.timestamp for item in anchors)
                    position = triangulate_observations(anchors, intrinsics, extrinsics, reference_timestamp)
                    if position is None:
                        continue
                    support = list(anchors)
                    for camera_id in camera_ids:
                        if camera_id in (camera_a, camera_b):
                            continue
                        projected = project_point(position, intrinsics[camera_id], extrinsics[camera_id])
                        if projected is None:
                            continue
                        candidates = sorted(
                            ((float(np.linalg.norm(projected - item.xy)), item) for item in observations_by_camera[camera_id]),
                            key=lambda pair: pair[0],
                        )
                        if not candidates or candidates[0][0] > self.config.bootstrap_reprojection_gate_px:
                            continue
                        if len(candidates) > 1 and candidates[1][0] - candidates[0][0] < self.config.ambiguity_margin_px:
                            self.diagnostics.rejected_ambiguous_assignments += 1
                            continue
                        support.append(candidates[0][1])
                    if len(support) < self.config.minimum_bootstrap_views:
                        continue
                    reference_timestamp = max(item.timestamp for item in support)
                    position = triangulate_observations(support, intrinsics, extrinsics, reference_timestamp)
                    if position is None:
                        continue
                    errors = reprojection_errors(position, support, intrinsics, extrinsics, reference_timestamp)
                    rmse = float(np.sqrt(np.mean(errors * errors)))
                    angle = maximum_ray_angle_deg(position, support, extrinsics)
                    if rmse > self.config.maximum_reprojection_rmse_px or angle < self.config.minimum_ray_angle_deg:
                        continue
                    hypothesis = _Hypothesis(position, support, rmse, angle)
                    previous = hypotheses.get(hypothesis.keys)
                    if previous is None or hypothesis.reprojection_rmse < previous.reprojection_rmse:
                        hypotheses[hypothesis.keys] = hypothesis
        self.diagnostics.consensus_hypotheses = len(hypotheses)
        return list(hypotheses.values())

    def _select_disjoint_hypotheses(
        self,
        hypotheses: Iterable[_Hypothesis],
        already_used: set[Tuple[int, int]],
    ) -> List[_Hypothesis]:
        candidates = [item for item in hypotheses if not (item.keys & already_used)]
        if not candidates:
            return []

        # A MILP set-packing solve adds an unbounded native-solver stall to the
        # acquisition path. Conservative quality-ordered packing is O(H log H),
        # deterministic, and never consumes a 2-D observation twice. Ambiguous
        # alternatives are dropped rather than forced into a cross-match.
        selected = []
        used = set(already_used)
        for hypothesis in sorted(
            candidates,
            key=lambda item: (-len(item.observations), item.reprojection_rmse, -item.ray_angle_deg),
        ):
            if hypothesis.keys & used:
                continue
            selected.append(hypothesis)
            used.update(hypothesis.keys)
        return selected

    def _new_track(self, hypothesis: _Hypothesis, requested_id: Optional[int] = None) -> MarkerTrack:
        timestamp = max(observation.timestamp for observation in hypothesis.observations)
        state = np.zeros(6, dtype=np.float64)
        state[:3] = hypothesis.position
        covariance = np.diag([
            self.config.measurement_sigma ** 2,
            self.config.measurement_sigma ** 2,
            self.config.measurement_sigma ** 2,
            1000.0 ** 2,
            1000.0 ** 2,
            1000.0 ** 2,
        ])
        track_id = self.next_track_id if requested_id is None else int(requested_id)
        track = MarkerTrack(
            track_id=track_id,
            state=state,
            covariance=covariance,
            last_timestamp=timestamp,
            last_observed_timestamp=timestamp,
            confirmed=self.config.confirmation_hits <= 1,
        )
        self.tracks[track.track_id] = track
        self.next_track_id = max(self.next_track_id, track.track_id + 1)
        return track

    @staticmethod
    def _fit_rigid_transform(source: np.ndarray, target: np.ndarray) -> Tuple[np.ndarray, np.ndarray]:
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

    def _gate_with_known_constellation(
        self,
        hypotheses: List[_Hypothesis],
    ) -> Tuple[List[_Hypothesis], Dict[int, int]]:
        """Fit the unordered reconstruction to the known rigid point set.

        Triangle side lengths prune the correspondence search before Kabsch fits.
        The winning pose is scored globally with a one-to-one assignment.  Thus a
        locally attractive epipolar cross-match cannot survive unless it also fits
        the complete rigid constellation.
        """
        if self.constellation_points is None or len(hypotheses) < 3:
            return hypotheses, {}
        measured = np.asarray([item.position for item in hypotheses], dtype=np.float64)
        template = self.constellation_points
        tolerance = self.config.constellation_distance_tolerance
        pose_proposals = []
        for measured_indices in combinations(range(len(measured)), 3):
            measured_triangle = measured[list(measured_indices)]
            measured_edges = np.asarray([
                np.linalg.norm(measured_triangle[0] - measured_triangle[1]),
                np.linalg.norm(measured_triangle[0] - measured_triangle[2]),
                np.linalg.norm(measured_triangle[1] - measured_triangle[2]),
            ])
            # Test all precomputed ordered template triangles in one vectorized
            # operation. This replaces hundreds of thousands of tiny NumPy calls
            # in the startup path with a few dense array operations.
            edge_residuals = np.max(
                np.abs(self._constellation_triangle_edges - measured_edges[None, :]),
                axis=1,
            )
            for proposal_index in np.flatnonzero(edge_residuals <= tolerance):
                pose_proposals.append((
                    float(edge_residuals[proposal_index]),
                    int(proposal_index),
                    measured_triangle,
                ))

        # Prefer the most nearly congruent triangle seeds.  Capping the RANSAC
        # bank prevents pathological regular grids from spending seconds fitting
        # thousands of equivalent poses while retaining ample global hypotheses.
        pose_proposals.sort(key=lambda item: item[0])
        best = None
        for _, proposal_index, measured_triangle in pose_proposals[
            :self.config.maximum_constellation_pose_hypotheses
        ]:
            source = self._constellation_triangle_sources[proposal_index]
            rotation, translation = self._fit_rigid_transform(source, measured_triangle)
            transformed = (rotation @ template.T).T + translation
            costs = np.linalg.norm(transformed[:, None, :] - measured[None, :, :], axis=2)
            rows, columns = linear_sum_assignment(costs)
            inliers = costs[rows, columns] <= tolerance
            count = int(np.sum(inliers))
            if count < 3:
                continue
            rmse = float(np.sqrt(np.mean(costs[rows[inliers], columns[inliers]] ** 2)))
            score = (count, -rmse)
            if best is None or score > best[0]:
                best = (score, rotation, translation, rows[inliers], columns[inliers])
        minimum_inliers = min(len(template), max(4, int(np.ceil(0.6 * len(template)))))
        if best is None or best[0][0] < minimum_inliers:
            # With a known object, a partial but geometrically unverified result is
            # more dangerous than a temporary dropout.
            return [], {}
        _, rotation, translation, template_rows, measured_columns = best
        self.constellation_rotation = rotation
        self.constellation_translation = translation
        selected = [hypotheses[int(column)] for column in measured_columns]
        ids = {
            id(hypotheses[int(column)]): int(template_index)
            for template_index, column in zip(template_rows, measured_columns)
        }
        return selected, ids

    def _recover_missing_constellation_points(
        self,
        hypotheses: List[_Hypothesis],
        constellation_ids: Dict[int, int],
        observations_by_camera: Dict[int, List[MarkerObservation]],
        intrinsics: Dict[int, IntrinsicParams],
        extrinsics: Dict[int, ExtrinsicParams],
        template_ids_to_recover: Optional[set[int]] = None,
    ) -> List[_Hypothesis]:
        if (
            self.constellation_points is None
            or self.constellation_rotation is None
            or self.constellation_translation is None
        ):
            return hypotheses
        used = set().union(*(item.keys for item in hypotheses)) if hypotheses else set()
        present_ids = set(constellation_ids.values())
        recovered = list(hypotheses)
        for template_id in range(len(self.constellation_points)):
            if template_id in present_ids or (
                template_ids_to_recover is not None and template_id not in template_ids_to_recover
            ):
                continue
            predicted_position = (
                self.constellation_rotation @ self.constellation_points[template_id]
                + self.constellation_translation
            )
            support = []
            for camera_id, observations in observations_by_camera.items():
                projected = project_point(predicted_position, intrinsics[camera_id], extrinsics[camera_id])
                if projected is None:
                    continue
                candidates = sorted(
                    (
                        (float(np.linalg.norm(projected - observation.xy)), observation)
                        for observation in observations if observation.key not in used
                    ),
                    key=lambda pair: pair[0],
                )
                if not candidates or candidates[0][0] > self.config.bootstrap_reprojection_gate_px:
                    continue
                if len(candidates) > 1 and candidates[1][0] - candidates[0][0] < self.config.ambiguity_margin_px:
                    continue
                support.append(candidates[0][1])
            if len(support) < self.config.minimum_bootstrap_views:
                continue
            reference_timestamp = max(item.timestamp for item in support)
            position = triangulate_observations(support, intrinsics, extrinsics, reference_timestamp)
            if position is None or np.linalg.norm(position - predicted_position) > self.config.constellation_distance_tolerance:
                continue
            errors = reprojection_errors(position, support, intrinsics, extrinsics, reference_timestamp)
            rmse = float(np.sqrt(np.mean(errors * errors)))
            if rmse > self.config.maximum_reprojection_rmse_px:
                continue
            hypothesis = _Hypothesis(
                position=position,
                observations=support,
                reprojection_rmse=rmse,
                ray_angle_deg=maximum_ray_angle_deg(position, support, extrinsics),
            )
            recovered.append(hypothesis)
            constellation_ids[id(hypothesis)] = template_id
            used.update(hypothesis.keys)
        return recovered

    def _update_constellation_pose(self, track_ids: Optional[Iterable[int]] = None) -> None:
        if self.constellation_points is None:
            return
        allowed = set(self.tracks) if track_ids is None else set(track_ids)
        valid_ids = sorted(
            track_id for track_id in self.tracks
            if track_id in allowed and track_id < len(self.constellation_points)
        )
        if len(valid_ids) < 3:
            return
        source = self.constellation_points[valid_ids]
        target = np.asarray([self.tracks[track_id].state[:3] for track_id in valid_ids])
        inliers = np.ones(len(source), dtype=bool)
        for _ in range(3):
            if np.sum(inliers) < 3:
                return
            rotation, translation = self._fit_rigid_transform(source[inliers], target[inliers])
            transformed = (rotation @ source.T).T + translation
            errors = np.linalg.norm(transformed - target, axis=1)
            median = float(np.median(errors))
            mad = float(np.median(np.abs(errors - median)))
            robust_gate = max(self.config.constellation_distance_tolerance, median + 3.0 * 1.4826 * mad)
            next_inliers = errors <= robust_gate
            if np.array_equal(next_inliers, inliers):
                break
            inliers = next_inliers
        if np.sum(inliers) >= 3:
            self.constellation_rotation, self.constellation_translation = self._fit_rigid_transform(
                source[inliers], target[inliers],
            )

    def _propagate_rigid_constellation(self, timestamp: float, updated_track_ids: set[int]) -> None:
        if (
            self.constellation_points is None
            or self.constellation_rotation is None
            or self.constellation_translation is None
        ):
            return
        for track_id, track in self.tracks.items():
            if track_id >= len(self.constellation_points):
                continue
            rigid_position = (
                self.constellation_rotation @ self.constellation_points[track_id]
                + self.constellation_translation
            )
            dt = max(0.0, timestamp - track.last_timestamp)
            if track_id not in updated_track_ids and dt > 1e-4:
                measured_velocity = (rigid_position - track.state[:3]) / dt
                track.state[3:] = 0.7 * track.state[3:] + 0.3 * measured_velocity
            track.state[:3] = rigid_position
            track.last_timestamp = timestamp

    def _learn_rigid_distances(self) -> None:
        if self.constellation_points is not None or not self.config.enforce_unknown_pair_distances:
            return
        confirmed = sorted((track for track in self.tracks.values() if track.confirmed), key=lambda item: item.track_id)
        if len(confirmed) < 2:
            return
        for first, second in combinations(confirmed, 2):
            key = first.track_id, second.track_id
            distance = float(np.linalg.norm(first.state[:3] - second.state[:3]))
            if key not in self.reference_track_distances:
                self.reference_track_distances[key] = distance

    def _rigid_innovation_is_valid(self, track_id: int, candidate: np.ndarray, timestamp: float) -> bool:
        if self.constellation_points is not None:
            # Known constellations are checked jointly with a robust SE(3) fit;
            # testing one marker against a mixture of old/new per-marker states
            # would incorrectly reject ordinary whole-body translation.
            return True
        if not self.config.enforce_unknown_pair_distances:
            # Unknown markers may belong to independent rigid bodies or an
            # articulated human. Treating the entire scene as one rigid object
            # would reject valid motion and eventually force identity errors.
            return True
        if not self.reference_track_distances:
            return True
        errors = []
        for other_id, other in self.tracks.items():
            if other_id == track_id or not other.confirmed:
                continue
            key = tuple(sorted((track_id, other_id)))
            reference = self.reference_track_distances.get(key)
            if reference is None:
                continue
            other_position = self._predict(other_id, timestamp)[0][:3]
            errors.append(abs(float(np.linalg.norm(candidate - other_position)) - reference))
        if len(errors) < 2:
            return True
        # A single bad neighbour must not veto an otherwise coherent update, but
        # a marker identity swap changes several distances at once.
        return float(np.median(errors)) <= self.config.constellation_distance_tolerance
