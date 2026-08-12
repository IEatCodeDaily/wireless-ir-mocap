"""Anonymous multi-marker tracking benchmark with identity-aware evaluation.

The benchmark operates on timestamped centroid packets.  It deliberately
separates the proposed event-driven association path from conventional
frame-grouped triangulation so mixed camera rates, packet delay, clutter,
occlusion, and identity failures can be measured on matched observations.
"""

from __future__ import annotations

from collections import defaultdict, deque
from dataclasses import dataclass, field
from time import perf_counter
from typing import Iterable, Sequence

import numpy as np
from scipy.optimize import linear_sum_assignment

from .association import AssociationConfig, SpatiotemporalMarkerTracker
from .multirate_fusion import CameraModel, project, projection_with_jacobian
from .params import ExtrinsicParams, IntrinsicParams


LOCAL_CONSTELLATIONS = np.asarray([
    [[-0.16, -0.10, -0.04], [0.14, -0.12, 0.02], [0.11, 0.13, -0.03], [-0.12, 0.11, 0.08]],
    [[-0.14, -0.13, 0.05], [0.17, -0.07, -0.02], [0.08, 0.15, 0.07], [-0.13, 0.09, -0.06]],
    [[-0.18, -0.05, 0.02], [0.06, -0.16, -0.07], [0.16, 0.08, 0.04], [-0.05, 0.17, 0.10]],
], dtype=np.float64)
MARKERS_PER_CONSTELLATION = LOCAL_CONSTELLATIONS.shape[1]
TRUTH_COUNT = int(np.prod(LOCAL_CONSTELLATIONS.shape[:2]))


@dataclass(frozen=True)
class AnonymousScenario:
    key: str
    label: str
    clutter_per_frame: float
    crossings: bool = True
    partial_occlusion: bool = False
    complete_occlusion: str | None = None
    reflections: bool = False
    merge_radius_vga_px: float = 0.0


SCENARIOS = (
    AnonymousScenario("clean_crossing", "Three moving constellations crossing", 0.15),
    AnonymousScenario("crossing_clutter", "Crossings with dense unstructured clutter", 2.2),
    AnonymousScenario(
        "partial_occlusion_merges", "Partial occlusion and merged blobs", 0.8,
        partial_occlusion=True, merge_radius_vga_px=7.0,
    ),
    AnonymousScenario(
        "complete_occlusion", "Short and long complete occlusions", 0.5,
        complete_occlusion="both",
    ),
    AnonymousScenario("reflections", "Near and multi-view coherent reflections", 0.7, reflections=True),
    AnonymousScenario(
        "combined_adversarial", "Crossings, clutter, occlusions, merges, and reflections", 2.5,
        partial_occlusion=True, complete_occlusion="both", reflections=True,
        merge_radius_vga_px=8.0,
    ),
)


@dataclass(frozen=True)
class AnonymousCandidate:
    uv: np.ndarray
    sigma_px: float
    truth_id: int | None
    source: str
    visible_fraction: float = 1.0


@dataclass(frozen=True)
class AnonymousCaptureEvent:
    camera_id: int
    sequence: int
    profile_key: str
    true_capture_s: float
    estimated_capture_s: float
    arrival_s: float
    edge_latency_s: float
    network_latency_s: float
    candidates: tuple[AnonymousCandidate, ...]


@dataclass
class KinematicTrack:
    track_id: int
    state: np.ndarray
    covariance: np.ndarray
    state_time_s: float
    last_observed_host_s: float
    last_capture_s: float
    hits: int = 1
    confirmed: bool = False
    camera_hits: set[int] = field(default_factory=set)


@dataclass(frozen=True)
class TrackSnapshot:
    track_id: int
    position: np.ndarray
    velocity: np.ndarray
    last_capture_s: float


@dataclass(frozen=True)
class Snapshot:
    host_time_s: float
    tracks: tuple[TrackSnapshot, ...]


@dataclass(frozen=True)
class AssignmentRecord:
    host_time_s: float
    capture_time_s: float
    track_id: int
    candidate_truth_id: int | None
    candidate_source: str


@dataclass
class TrackerRun:
    method: str
    snapshots: list[Snapshot]
    assignments: list[AssignmentRecord]
    compute_ms: list[float]
    correction_latency_ms: list[float]
    ambiguity_rejections: int = 0
    gate_rejections: int = 0
    births: int = 0
    deleted_tracks: int = 0
    bundles: int = 0
    rigid_group_count: int = 0
    reidentified_tracks: int = 0


@dataclass
class BirthCandidate:
    position: np.ndarray
    timestamp_s: float
    velocity: np.ndarray = field(default_factory=lambda: np.zeros(3))
    hits: int = 1


def _rotation_xyz(roll: float, pitch: float, yaw: float) -> np.ndarray:
    cr, sr = np.cos(roll), np.sin(roll)
    cp, sp = np.cos(pitch), np.sin(pitch)
    cy, sy = np.cos(yaw), np.sin(yaw)
    rx = np.array([[1.0, 0.0, 0.0], [0.0, cr, -sr], [0.0, sr, cr]])
    ry = np.array([[cp, 0.0, sp], [0.0, 1.0, 0.0], [-sp, 0.0, cp]])
    rz = np.array([[cy, -sy, 0.0], [sy, cy, 0.0], [0.0, 0.0, 1.0]])
    return rz @ ry @ rx


def constellation_pose(timestamp_s: float, constellation_id: int) -> tuple[np.ndarray, np.ndarray]:
    """Return a smooth independent SE(3) pose for one rigid body."""
    t = float(timestamp_s)
    if constellation_id == 0:
        center = np.array([
            -1.18 + 0.39 * t,
            0.18 * np.sin(2.0 * np.pi * 0.31 * t),
            1.05 + 0.18 * np.sin(2.0 * np.pi * 0.37 * t + 0.2),
        ])
        rotation = _rotation_xyz(0.10 * np.sin(0.8 * t), 0.14 * np.sin(1.1 * t), 0.52 * t)
    elif constellation_id == 1:
        center = np.array([
            1.18 - 0.39 * t,
            -0.18 * np.sin(2.0 * np.pi * 0.31 * t + 0.15),
            1.12 + 0.16 * np.sin(2.0 * np.pi * 0.41 * t + 1.1),
        ])
        rotation = _rotation_xyz(0.12 * np.sin(0.7 * t), -0.13 * np.cos(0.9 * t), -0.49 * t + 0.3)
    elif constellation_id == 2:
        center = np.array([
            0.62 * np.sin(2.0 * np.pi * 0.22 * t + 0.6),
            -0.80 + 0.42 * np.sin(2.0 * np.pi * 0.28 * t),
            1.42 + 0.20 * np.sin(2.0 * np.pi * 0.33 * t + 0.8),
        ])
        rotation = _rotation_xyz(0.18 * np.sin(1.0 * t), 0.16 * np.cos(0.8 * t), 0.36 * t - 0.5)
    else:
        raise ValueError(f"Unknown constellation {constellation_id}")
    return rotation, center


def truth_positions(timestamp_s: float) -> np.ndarray:
    points = []
    for body_id, local in enumerate(LOCAL_CONSTELLATIONS):
        rotation, translation = constellation_pose(timestamp_s, body_id)
        points.append((rotation @ local.T).T + translation)
    return np.vstack(points)


def truth_velocities(timestamp_s: float) -> np.ndarray:
    step = 1e-4
    return (truth_positions(timestamp_s + step) - truth_positions(timestamp_s - step)) / (2.0 * step)


def complete_occlusion_episodes(scenario: AnonymousScenario) -> list[dict]:
    if scenario.complete_occlusion is None:
        return []
    episodes = []
    for body_id, start, end, label in ((0, 2.25, 2.48, "short"), (2, 4.05, 4.62, "long")):
        for local_id in range(MARKERS_PER_CONSTELLATION):
            episodes.append({
                "truth_id": body_id * MARKERS_PER_CONSTELLATION + local_id,
                "start_s": start,
                "end_s": end,
                "label": label,
            })
    return episodes


def _is_fully_occluded(truth_id: int, timestamp_s: float, scenario: AnonymousScenario) -> bool:
    return any(
        episode["truth_id"] == truth_id
        and episode["start_s"] <= timestamp_s <= episode["end_s"]
        for episode in complete_occlusion_episodes(scenario)
    )


def _partial_visible_fraction(
    truth_id: int, camera_id: int, timestamp_s: float, scenario: AnonymousScenario,
) -> float:
    if not scenario.partial_occlusion:
        return 1.0
    body_id = truth_id // MARKERS_PER_CONSTELLATION
    local_id = truth_id % MARKERS_PER_CONSTELLATION
    first_start = 1.35 + 0.055 * camera_id
    if body_id == 0 and local_id in (1, 2) and first_start <= timestamp_s <= first_start + 0.52:
        return 0.34 + 0.12 * ((local_id + camera_id) % 2)
    second_start = 3.15 + 0.04 * (3 - camera_id)
    if body_id == 1 and local_id in (0, 3) and second_start <= timestamp_s <= second_start + 0.48:
        return 0.28 + 0.15 * ((local_id + camera_id) % 2)
    return 1.0


def observable_truth_ids(
    timestamp_s: float, scenario: AnonymousScenario, cameras: Sequence[CameraModel], minimum_views: int = 2,
) -> set[int]:
    points = truth_positions(timestamp_s)
    observable = set()
    for truth_id, point in enumerate(points):
        if _is_fully_occluded(truth_id, timestamp_s, scenario):
            continue
        views = sum(
            project(camera, point) is not None
            and _partial_visible_fraction(truth_id, camera.camera_id, timestamp_s, scenario) > 0.20
            for camera in cameras
        )
        if views >= minimum_views:
            observable.add(truth_id)
    return observable


def _centroid_sigma(camera: CameraModel, truth_id: int, timestamp_s: float, visible_fraction: float) -> float:
    point = truth_positions(timestamp_s)[truth_id]
    before = project(camera, truth_positions(max(0.0, timestamp_s - 0.0005))[truth_id])
    after = project(camera, truth_positions(timestamp_s + 0.0005)[truth_id])
    speed_px_s = 0.0 if before is None or after is None else float(np.linalg.norm(after - before) / 0.001)
    blur_px = speed_px_s * camera.profile.exposure_ms / 1000.0
    occlusion_term = 0.0 if visible_fraction >= 0.999 else 0.9 * (1.0 - visible_fraction)
    return float(np.sqrt(camera.profile.centroid_sigma_px**2 + (0.03 * blur_px)**2 + occlusion_term**2))


def generate_anonymous_events(
    cameras: Sequence[CameraModel],
    scenario: AnonymousScenario,
    duration_s: float,
    seed: int,
) -> tuple[list[AnonymousCaptureEvent], dict]:
    rng = np.random.default_rng(seed)
    events: list[AnonymousCaptureEvent] = []
    diagnostics = defaultdict(int)
    diagnostics["truth_markers"] = TRUTH_COUNT
    for camera in cameras:
        profile = camera.profile
        period_s = 1.0 / profile.fps
        capture_s = float(rng.uniform(0.0, period_s))
        clock_offset_s = float(rng.uniform(-0.008, 0.008))
        clock_drift = float(rng.uniform(-22.0, 22.0)) * 1e-6
        estimated_offset_s = clock_offset_s + float(rng.normal(0.0, 90e-6))
        estimated_drift = clock_drift + float(rng.normal(0.0, 1.2e-6))
        sequence = 0
        while capture_s < duration_s:
            diagnostics["capture_opportunities"] += 1
            if rng.random() < profile.frame_skip:
                diagnostics["frame_skips"] += 1
                capture_s += max(period_s * 0.4, period_s + rng.normal(0.0, profile.cadence_jitter_ms / 1000.0))
                sequence += 1
                continue
            raw_timestamp = clock_offset_s + capture_s * (1.0 + clock_drift) + rng.normal(0.0, 18e-6)
            estimated_capture_s = (raw_timestamp - estimated_offset_s) / (1.0 + estimated_drift)
            pixel_scale = profile.width * profile.height / (640.0 * 480.0)
            edge_latency_s = float(max(0.00035, rng.normal(0.00105 + 0.00042 * pixel_scale, 0.00018)))
            network_latency_s = float(0.00042 + rng.lognormal(np.log(0.00034), 0.38))
            if rng.random() < 0.006:
                network_latency_s += rng.uniform(0.0025, 0.008)
            if rng.random() < 0.003:
                diagnostics["network_drops"] += 1
                capture_s += max(period_s * 0.4, period_s + rng.normal(0.0, profile.cadence_jitter_ms / 1000.0))
                sequence += 1
                continue

            points = truth_positions(capture_s)
            projected = [project(camera, point) for point in points]
            raw_candidates: list[AnonymousCandidate] = []
            for truth_id, uv in enumerate(projected):
                if uv is None or _is_fully_occluded(truth_id, capture_s, scenario):
                    continue
                visible_fraction = _partial_visible_fraction(truth_id, camera.camera_id, capture_s, scenario)
                dropout = profile.detector_dropout + (0.52 * (1.0 - visible_fraction))
                if rng.random() < dropout:
                    diagnostics["detector_dropouts"] += 1
                    continue
                sigma = _centroid_sigma(camera, truth_id, capture_s, visible_fraction)
                bias = np.zeros(2)
                if visible_fraction < 0.999:
                    angle = 0.8 * truth_id + 0.5 * camera.camera_id
                    bias = (1.0 - visible_fraction) * 3.2 * profile.width / 640.0 * np.array([np.cos(angle), np.sin(angle)])
                    diagnostics["partial_occlusion_detections"] += 1
                measured = np.round((uv + bias + rng.normal(0.0, sigma, 2)) * 16.0) / 16.0
                raw_candidates.append(AnonymousCandidate(measured, sigma, truth_id, "true", visible_fraction))

            candidates: list[AnonymousCandidate] = []
            consumed: set[int] = set()
            merge_gate = scenario.merge_radius_vga_px * profile.width / 640.0
            if merge_gate > 0:
                for first in range(len(raw_candidates)):
                    if first in consumed:
                        continue
                    nearest = None
                    for second in range(first + 1, len(raw_candidates)):
                        if second in consumed:
                            continue
                        distance = float(np.linalg.norm(raw_candidates[first].uv - raw_candidates[second].uv))
                        if distance <= merge_gate and (nearest is None or distance < nearest[0]):
                            nearest = (distance, second)
                    if nearest is not None:
                        second = nearest[1]
                        merged = 0.5 * (raw_candidates[first].uv + raw_candidates[second].uv)
                        candidates.append(AnonymousCandidate(merged, 1.4, None, "merged_blob", 0.5))
                        consumed.update((first, second))
                        diagnostics["merged_blobs"] += 1
            candidates.extend(candidate for index, candidate in enumerate(raw_candidates) if index not in consumed)

            for _ in range(int(rng.poisson(scenario.clutter_per_frame))):
                candidates.append(AnonymousCandidate(
                    np.array([rng.uniform(0, profile.width - 1), rng.uniform(0, profile.height - 1)]),
                    profile.centroid_sigma_px, None, "clutter",
                ))
                diagnostics["clutter_candidates"] += 1
            if scenario.reflections:
                # Coherent virtual points mirror selected markers below the
                # floor. They agree across cameras but violate the world volume.
                for truth_id in (1, 5, 9):
                    if rng.random() < 0.72:
                        virtual = points[truth_id].copy()
                        virtual[2] = -0.75 * virtual[2]
                        reflected = project(camera, virtual)
                        if reflected is not None:
                            candidates.append(AnonymousCandidate(
                                reflected + rng.normal(0.0, 0.45, 2), 0.6, None, "coherent_reflection",
                            ))
                            diagnostics["coherent_reflections"] += 1
                for candidate in list(candidates):
                    if candidate.truth_id is not None and rng.random() < 0.08:
                        angle = rng.uniform(0.0, 2.0 * np.pi)
                        radius = rng.uniform(1.5, 9.0) * profile.width / 640.0
                        uv = candidate.uv + radius * np.array([np.cos(angle), np.sin(angle)])
                        if 0 <= uv[0] < profile.width and 0 <= uv[1] < profile.height:
                            candidates.append(AnonymousCandidate(uv, 0.7, None, "near_reflection"))
                            diagnostics["near_reflections"] += 1

            rng.shuffle(candidates)
            arrival_s = capture_s + profile.exposure_ms / 2000.0 + edge_latency_s + network_latency_s
            events.append(AnonymousCaptureEvent(
                camera.camera_id, sequence, profile.key, capture_s, estimated_capture_s,
                arrival_s, edge_latency_s, network_latency_s, tuple(candidates),
            ))
            diagnostics["received_frames"] += 1
            diagnostics["received_candidates"] += len(candidates)
            capture_s += max(period_s * 0.4, period_s + rng.normal(0.0, profile.cadence_jitter_ms / 1000.0))
            sequence += 1
    events.sort(key=lambda event: (event.arrival_s, event.camera_id, event.sequence))
    diagnostics["complete_occlusion_episodes"] = len(complete_occlusion_episodes(scenario))
    return events, dict(diagnostics)


def _predict_track(track: KinematicTrack, target_time_s: float, acceleration_sigma: float) -> None:
    dt = max(0.0, target_time_s - track.state_time_s)
    if dt <= 0:
        return
    transition = np.eye(6)
    transition[:3, 3:] = np.eye(3) * dt
    gain = np.vstack((np.eye(3) * (0.5 * dt * dt), np.eye(3) * dt))
    process = acceleration_sigma**2 * (gain @ gain.T) + np.eye(6) * 1e-12
    track.state = transition @ track.state
    track.covariance = transition @ track.covariance @ transition.T + process
    track.state_time_s = target_time_s


class AsyncAnonymousTracker:
    """Event-driven one-to-one 2-D association with delayed EKF updates."""

    def __init__(
        self,
        cameras: Sequence[CameraModel],
        ambiguity_margin_px: float = 1.25,
        assignment: str = "hungarian",
        maximum_coast_s: float = 0.72,
        acceleration_sigma: float = 7.0,
    ) -> None:
        self.cameras = {camera.camera_id: camera for camera in cameras}
        self.intrinsics = {
            camera.camera_id: IntrinsicParams(camera.intrinsic, np.zeros(5)) for camera in cameras
        }
        self.extrinsics = {
            camera.camera_id: ExtrinsicParams(t=camera.translation, R=camera.rotation) for camera in cameras
        }
        self.ambiguity_margin_px = ambiguity_margin_px
        self.assignment = assignment
        self.maximum_coast_s = maximum_coast_s
        self.acceleration_sigma = acceleration_sigma
        self.tracks: dict[int, KinematicTrack] = {}
        self.next_track_id = 0
        self.frame_history = {camera.camera_id: deque(maxlen=4) for camera in cameras}
        self.birth_candidates: list[BirthCandidate] = []
        self.last_bootstrap_s = -np.inf
        self.last_birth_s = -np.inf
        self.host_time_s = 0.0
        self.ambiguity_rejections = 0
        self.gate_rejections = 0
        self.births = 0
        self.deleted_tracks = 0
        self.retired_tracks: dict[int, KinematicTrack] = {}
        self.reidentified_tracks = 0
        self.reid_diagnostics: list[dict] = []
        self.reacquisition_threshold_s = 0.35
        self.distance_history: dict[tuple[int, int], deque] = defaultdict(lambda: deque(maxlen=90))
        self.rigid_groups: list[tuple[int, ...]] = []
        self.group_reference: dict[tuple[int, ...], np.ndarray] = {}
        self.group_last_targets: dict[tuple[int, ...], np.ndarray] = {}
        self.group_last_time: dict[tuple[int, ...], float] = {}

    @staticmethod
    def _inside_world(position: np.ndarray) -> bool:
        return bool(-2.5 <= position[0] <= 2.5 and -2.5 <= position[1] <= 2.5 and 0.15 <= position[2] <= 2.5)

    def _snapshot(self) -> Snapshot:
        return Snapshot(self.host_time_s, tuple(
            TrackSnapshot(track.track_id, track.state[:3].copy(), track.state[3:].copy(), track.last_capture_s)
            for track in sorted(self.tracks.values(), key=lambda item: item.track_id)
            if track.confirmed
        ))

    def _learn_rigid_groups(self) -> None:
        confirmed = sorted(track_id for track_id, track in self.tracks.items() if track.confirmed)
        if not self.rigid_groups:
            for first_index, first_id in enumerate(confirmed):
                for second_id in confirmed[first_index + 1:]:
                    distance = float(np.linalg.norm(
                        self.tracks[first_id].state[:3] - self.tracks[second_id].state[:3]
                    ))
                    self.distance_history[(first_id, second_id)].append(distance)
            if self.host_time_s < 0.65:
                return
            adjacency = {track_id: set() for track_id in confirmed}
            for (first_id, second_id), history in self.distance_history.items():
                if len(history) < 24:
                    continue
                values = np.asarray(history)
                if float(np.mean(values)) <= 0.48 and float(np.std(values)) <= 0.0075:
                    adjacency[first_id].add(second_id)
                    adjacency[second_id].add(first_id)
            unseen = set(confirmed)
            groups = []
            while unseen:
                seed = unseen.pop()
                component = {seed}
                frontier = [seed]
                while frontier:
                    current = frontier.pop()
                    for neighbour in adjacency[current] & unseen:
                        unseen.remove(neighbour)
                        component.add(neighbour)
                        frontier.append(neighbour)
                if 3 <= len(component) <= 6:
                    groups.append(tuple(sorted(component)))
            if len(groups) >= 2:
                self.rigid_groups = groups
                for group in groups:
                    reference = np.asarray([self.tracks[track_id].state[:3] for track_id in group])
                    self.group_reference[group] = reference
                    self.group_last_targets[group] = reference.copy()
                    self.group_last_time[group] = self.host_time_s

    def _apply_rigid_groups(self, updated_track_ids: set[int]) -> None:
        for group in self.rigid_groups:
            if any(track_id not in self.tracks for track_id in group):
                continue
            observed = [track_id for track_id in group if track_id in updated_track_ids]
            if len(observed) < 3:
                continue
            group_indices = {track_id: index for index, track_id in enumerate(group)}
            source = np.asarray([self.group_reference[group][group_indices[track_id]] for track_id in observed])
            target = np.asarray([self.tracks[track_id].state[:3] for track_id in observed])
            reference_distances = np.linalg.norm(source[:, None, :] - source[None, :, :], axis=2)
            measured_distances = np.linalg.norm(target[:, None, :] - target[None, :, :], axis=2)
            if float(np.max(np.abs(reference_distances - measured_distances))) > 0.045:
                continue
            rotation, translation = SpatiotemporalMarkerTracker._fit_rigid_transform(source, target)
            fitted_observed = (rotation @ source.T).T + translation
            residuals = np.linalg.norm(fitted_observed - target, axis=1)
            if float(np.median(residuals)) > 0.035 or float(np.max(residuals)) > 0.075:
                # A proposed assignment that breaks a learned rigid body is not
                # allowed to drag the other markers into a cross-match.
                continue
            targets = (rotation @ self.group_reference[group].T).T + translation
            for index, track_id in enumerate(group):
                track = self.tracks[track_id]
                blend = 0.12 if track_id in updated_track_ids else 0.72
                track.state[:3] = (1.0 - blend) * track.state[:3] + blend * targets[index]
                if track_id not in updated_track_ids:
                    track.covariance[:3, :3] *= 0.72
            self.group_last_targets[group] = targets
            self.group_last_time[group] = self.host_time_s

    def _rigid_candidate_is_valid(self, track_id: int, candidate_position: np.ndarray) -> bool:
        for group in self.rigid_groups:
            if track_id not in group or any(other_id not in self.tracks for other_id in group):
                continue
            index = group.index(track_id)
            errors = []
            for other_index, other_id in enumerate(group):
                if other_id == track_id:
                    continue
                reference_distance = float(np.linalg.norm(
                    self.group_reference[group][index] - self.group_reference[group][other_index]
                ))
                measured_distance = float(np.linalg.norm(
                    candidate_position - self.tracks[other_id].state[:3]
                ))
                errors.append(abs(measured_distance - reference_distance))
            if len(errors) >= 2:
                # A rigid body can translate/rotate arbitrarily, but its marker
                # distances cannot. Median gating tolerates one temporarily
                # biased neighbour without allowing a wholesale identity swap.
                return float(np.median(errors)) <= 0.055 and float(np.max(errors)) <= 0.11
        return True

    def _select_birth_bundle(self) -> list[AnonymousCaptureEvent] | None:
        if any(not history for history in self.frame_history.values()):
            return None
        anchor = min(history[-1].estimated_capture_s for history in self.frame_history.values())
        selected = [
            min(history, key=lambda event: abs(event.estimated_capture_s - anchor))
            for history in self.frame_history.values()
        ]
        if max(abs(event.estimated_capture_s - anchor) for event in selected) > 0.022:
            return None
        return selected

    def _bootstrap_positions(self) -> tuple[list[np.ndarray], float]:
        selected = self._select_birth_bundle()
        if selected is None:
            return [], self.host_time_s
        camera_points = {
            event.camera_id: np.asarray([candidate.uv for candidate in event.candidates], dtype=np.float64).reshape(-1, 2)
            for event in selected
        }
        camera_timestamps = {event.camera_id: event.estimated_capture_s for event in selected}
        tracker = SpatiotemporalMarkerTracker(AssociationConfig(
            epipolar_gate_px=3.5,
            bootstrap_reprojection_gate_px=3.5,
            maximum_reprojection_rmse_px=2.8,
            ambiguity_margin_px=1.1,
            minimum_bootstrap_views=3,
            minimum_ray_angle_deg=1.5,
            maximum_position_innovation=0.30,
            maximum_speed=5.0,
            measurement_sigma=0.012,
            confirmation_hits=1,
        ))
        points, _ = tracker.update(camera_points, self.intrinsics, self.extrinsics, camera_timestamps)
        timestamp = max(camera_timestamps.values())
        return [
            np.array([point.x, point.y, point.z]) for point in points
            if self._inside_world(np.array([point.x, point.y, point.z]))
        ], timestamp

    def _reacquire_stale_tracks(self, positions: list[np.ndarray], timestamp_s: float) -> list[np.ndarray]:
        # Anonymous reacquisition cannot be made identity-safe from a single
        # independently triangulated point. Keep live identities coasting and
        # let subsequent gated camera events correct them; unmatched positions
        # remain available to the conservative multi-view birth path.
        return positions

    def _update_birth_candidates(self) -> None:
        # Once acquisition has been quiet for 0.8 s, avoid repeatedly solving
        # the combinatorial birth problem. It is re-enabled if active tracks
        # fall below the expected scene density.
        active = len(self.tracks)
        if self.host_time_s - self.last_bootstrap_s < 0.075:
            return
        if active >= 10 and self.host_time_s - self.last_birth_s > 0.15:
            return
        self.last_bootstrap_s = self.host_time_s
        positions, timestamp = self._bootstrap_positions()
        positions = self._reacquire_stale_tracks(positions, timestamp)
        positions = [
            position for position in positions
            if all(np.linalg.norm(track.state[:3] - position) > 0.11 for track in self.tracks.values())
        ]
        if not positions:
            self.birth_candidates = [
                item for item in self.birth_candidates if timestamp - item.timestamp_s <= 0.22
            ]
            return
        if self.birth_candidates:
            costs = np.linalg.norm(
                np.asarray([item.position for item in self.birth_candidates])[:, None, :]
                - np.asarray(positions)[None, :, :], axis=2,
            )
            rows, columns = linear_sum_assignment(costs)
            matched_positions = set()
            for row, column in zip(rows, columns):
                if costs[row, column] > 0.22:
                    continue
                candidate = self.birth_candidates[row]
                dt = max(1e-3, timestamp - candidate.timestamp_s)
                velocity = (positions[column] - candidate.position) / dt
                candidate.velocity = 0.5 * candidate.velocity + 0.5 * velocity
                candidate.position = positions[column]
                candidate.timestamp_s = timestamp
                candidate.hits += 1
                matched_positions.add(column)
            positions = [position for index, position in enumerate(positions) if index not in matched_positions]
        self.birth_candidates.extend(BirthCandidate(position, timestamp) for position in positions)
        retained = [
            candidate for candidate in self.birth_candidates
            if candidate.hits < 2 and timestamp - candidate.timestamp_s <= 0.22
        ]
        confirmed = [candidate for candidate in self.birth_candidates if candidate.hits >= 2]
        states = []
        for candidate in confirmed:
            state = np.r_[candidate.position, np.clip(candidate.velocity, -4.0, 4.0)]
            state[:3] += state[3:] * max(0.0, self.host_time_s - candidate.timestamp_s)
            states.append(state)

        for candidate, state in zip(confirmed, states):
            if self.retired_tracks:
                # Identity-safe reacquisition requires a separate rigid-group
                # hypothesis. Do not guess an old or new ID from one anonymous
                # triangulated point while retired identities are unresolved.
                retained.append(candidate)
                continue
            track = KinematicTrack(
                self.next_track_id, state,
                np.diag([0.025**2] * 3 + [0.8**2] * 3),
                self.host_time_s, self.host_time_s, candidate.timestamp_s,
                hits=2, confirmed=True,
            )
            self.tracks[track.track_id] = track
            self.next_track_id += 1
            self.births += 1
            self.last_birth_s = self.host_time_s
        self.birth_candidates = retained

    def process(self, event: AnonymousCaptureEvent) -> tuple[Snapshot, list[AssignmentRecord]]:
        self.host_time_s = max(self.host_time_s, event.arrival_s)
        for track in self.tracks.values():
            _predict_track(track, self.host_time_s, self.acceleration_sigma)
        for track in self.retired_tracks.values():
            _predict_track(track, self.host_time_s, self.acceleration_sigma)
        self.frame_history[event.camera_id].append(event)
        assignments: list[AssignmentRecord] = []
        updated_track_ids: set[int] = set()
        track_ids = sorted(
            track_id for track_id, track in self.tracks.items()
            if self.host_time_s - track.last_observed_host_s <= self.reacquisition_threshold_s
        )
        if track_ids and event.candidates:
            camera = self.cameras[event.camera_id]
            costs = np.full((len(track_ids), len(event.candidates)), np.inf)
            residuals = np.full_like(costs, np.inf)
            cache = {}
            observed_uv = np.asarray([candidate.uv for candidate in event.candidates])
            for row, track_id in enumerate(track_ids):
                track = self.tracks[track_id]
                measurement_dt = event.estimated_capture_s - self.host_time_s
                position = track.state[:3] + track.state[3:] * measurement_dt
                projection = projection_with_jacobian(camera, position)
                if projection is None:
                    continue
                expected, jacobian_position = projection
                h = np.zeros((2, 6))
                h[:, :3] = jacobian_position
                h[:, 3:] = jacobian_position * measurement_dt
                # The projected covariance is track/camera specific, not
                # candidate specific. Use one 2x2 inverse for the assignment
                # gate, then recompute the selected candidate's exact noise for
                # the Kalman correction. This removes O(tracks*candidates)
                # tiny pseudo-inverses from the hot path.
                gate_sigma = max(0.45, camera.profile.centroid_sigma_px + 0.65)
                gate_covariance = h @ track.covariance @ h.T + np.eye(2) * gate_sigma**2
                gate_inverse = np.linalg.pinv(gate_covariance)
                innovations = observed_uv - expected
                mahalanobis = np.einsum("ni,ij,nj->n", innovations, gate_inverse, innovations)
                pixel_residuals = np.linalg.norm(innovations, axis=1)
                angular_gate = 6.5 * camera.profile.width / 640.0
                eligible = (mahalanobis <= 12.0) & (pixel_residuals <= angular_gate)
                costs[row, eligible] = mahalanobis[eligible]
                residuals[row, eligible] = pixel_residuals[eligible]
                cache[row] = (h, innovations)
            finite = np.isfinite(costs)
            selected_pairs = []
            if np.any(finite):
                if self.assignment == "hungarian":
                    rows, columns = linear_sum_assignment(np.where(finite, costs, 1e9))
                    selected_pairs = list(zip(rows, columns))
                else:
                    used_rows, used_columns = set(), set()
                    for _, row, column in sorted(
                        (costs[row, column], row, column)
                        for row, column in zip(*np.where(finite))
                    ):
                        if row not in used_rows and column not in used_columns:
                            selected_pairs.append((row, column))
                            used_rows.add(row)
                            used_columns.add(column)
            for row, column in selected_pairs:
                if not np.isfinite(costs[row, column]):
                    continue
                row_other = np.delete(residuals[row], column)
                column_other = np.delete(residuals[:, column], row)
                row_second = np.min(row_other) if np.any(np.isfinite(row_other)) else np.inf
                column_second = np.min(column_other) if np.any(np.isfinite(column_other)) else np.inf
                margin = min(row_second - residuals[row, column], column_second - residuals[row, column])
                if margin < self.ambiguity_margin_px:
                    self.ambiguity_rejections += 1
                    continue
                track = self.tracks[track_ids[row]]
                h, innovations = cache[row]
                innovation = innovations[column]
                sigma = max(0.18, event.candidates[column].sigma_px)
                innovation_covariance = h @ track.covariance @ h.T + np.eye(2) * sigma**2
                prior_state = track.state.copy()
                prior_covariance = track.covariance.copy()
                gain = track.covariance @ h.T @ np.linalg.pinv(innovation_covariance)
                track.state = track.state + gain @ innovation
                residual_factor = np.eye(6) - gain @ h
                measurement = np.eye(2) * max(0.18, event.candidates[column].sigma_px)**2
                track.covariance = residual_factor @ track.covariance @ residual_factor.T + gain @ measurement @ gain.T
                track.covariance = 0.5 * (track.covariance + track.covariance.T)
                if (
                    not self._inside_world(track.state[:3])
                    or np.linalg.norm(track.state[3:]) > 5.5
                    or not self._rigid_candidate_is_valid(track.track_id, track.state[:3])
                ):
                    track.state = prior_state
                    track.covariance = prior_covariance
                    self.gate_rejections += 1
                    continue
                track.last_observed_host_s = self.host_time_s
                track.last_capture_s = event.true_capture_s
                track.hits += 1
                track.camera_hits.add(event.camera_id)
                track.confirmed = track.confirmed or (track.hits >= 3 and len(track.camera_hits) >= 2)
                updated_track_ids.add(track.track_id)
                candidate = event.candidates[column]
                assignments.append(AssignmentRecord(
                    self.host_time_s, event.true_capture_s, track.track_id,
                    candidate.truth_id, candidate.source,
                ))
        elif event.candidates:
            self.gate_rejections += len(event.candidates)

        self._update_birth_candidates()
        self._learn_rigid_groups()
        # Discovery is recorded for analysis, but an inferred rigid constraint
        # is not injected into the state without a separate group-consistency
        # confidence test. A wrong early grouping is more damaging than letting
        # the conservative per-marker filter coast.
        for track_id in list(self.tracks):
            if self.host_time_s - self.tracks[track_id].last_observed_host_s > self.maximum_coast_s:
                self.retired_tracks[track_id] = self.tracks.pop(track_id)
                self.deleted_tracks += 1
        for track_id in list(self.retired_tracks):
            if self.host_time_s - self.retired_tracks[track_id].last_observed_host_s > 1.65:
                del self.retired_tracks[track_id]
        return self._snapshot(), assignments


class FrameGroupedTracker:
    """Conventional frame grouping, anonymous DLT, then 3-D assignment."""

    def __init__(
        self,
        cameras: Sequence[CameraModel],
        method: str,
        consensus_views: int = 3,
        use_hungarian: bool = True,
    ) -> None:
        self.cameras = {camera.camera_id: camera for camera in cameras}
        self.intrinsics = {
            camera.camera_id: IntrinsicParams(camera.intrinsic, np.zeros(5)) for camera in cameras
        }
        self.extrinsics = {
            camera.camera_id: ExtrinsicParams(t=camera.translation, R=camera.rotation) for camera in cameras
        }
        self.method = method
        self.consensus_views = consensus_views
        self.use_hungarian = use_hungarian
        self.buffers = {camera.camera_id: deque(maxlen=6) for camera in cameras}
        slowest_camera_ids = {
            camera.camera_id for camera in cameras
            if camera.profile.fps == min(item.profile.fps for item in cameras)
        }
        self.anchor_camera_id = min(slowest_camera_ids)
        self.bundle_tolerance_s = 1.10 / min(item.profile.fps for item in cameras)
        self.tracks: dict[int, KinematicTrack] = {}
        self.next_track_id = 0
        self.last_bundle_anchor_s = -np.inf
        self.host_time_s = 0.0
        self.births = 0
        self.deleted_tracks = 0
        self.bundles = 0
        self.persistent_reconstructor = None
        self.previous_persistent_ids: set[int] = set()
        if consensus_views >= 3 and use_hungarian:
            self.persistent_reconstructor = SpatiotemporalMarkerTracker(AssociationConfig(
                epipolar_gate_px=4.0,
                bootstrap_reprojection_gate_px=4.0,
                track_reprojection_gate_px=12.0,
                maximum_reprojection_rmse_px=3.2,
                ambiguity_margin_px=1.25,
                minimum_bootstrap_views=3,
                minimum_ray_angle_deg=1.25,
                maximum_position_innovation=0.30,
                maximum_speed=5.0,
                maximum_coast_seconds=0.72,
                process_acceleration_sigma=7.0,
                measurement_sigma=0.015,
                confirmation_hits=2,
            ))

    def _snapshot(self) -> Snapshot:
        return Snapshot(self.host_time_s, tuple(
            TrackSnapshot(track.track_id, track.state[:3].copy(), track.state[3:].copy(), track.last_capture_s)
            for track in sorted(self.tracks.values(), key=lambda item: item.track_id)
            if track.confirmed
        ))

    def _bundle(self, event: AnonymousCaptureEvent) -> list[AnonymousCaptureEvent] | None:
        self.buffers[event.camera_id].append(event)
        if event.camera_id != self.anchor_camera_id or any(not values for values in self.buffers.values()):
            return None
        anchor = event.estimated_capture_s
        if anchor <= self.last_bundle_anchor_s + 1e-6:
            return None
        selected = [min(values, key=lambda item: abs(item.estimated_capture_s - anchor)) for values in self.buffers.values()]
        if max(abs(item.estimated_capture_s - anchor) for item in selected) > self.bundle_tolerance_s:
            return None
        self.last_bundle_anchor_s = anchor
        return selected

    def process(self, event: AnonymousCaptureEvent) -> tuple[Snapshot | None, list[AssignmentRecord], float | None]:
        selected = self._bundle(event)
        if selected is None:
            return None, [], None
        started = perf_counter()
        self.bundles += 1
        self.host_time_s = max(item.arrival_s for item in selected)
        for track in self.tracks.values():
            _predict_track(track, self.host_time_s, 7.0)
        # A conventional software-sync pipeline treats the nearest frames as if
        # they shared one capture time, exposing motion skew in mixed-rate data.
        anchor = self.last_bundle_anchor_s
        camera_points = {
            item.camera_id: np.asarray([candidate.uv for candidate in item.candidates], dtype=np.float64).reshape(-1, 2)
            for item in selected
        }
        timestamps = {item.camera_id: anchor for item in selected}
        if self.persistent_reconstructor is not None:
            points, _ = self.persistent_reconstructor.update(
                camera_points, self.intrinsics, self.extrinsics, timestamps,
            )
            current_ids = set(self.persistent_reconstructor.tracks)
            self.births += len(current_ids - self.previous_persistent_ids)
            self.deleted_tracks += len(self.previous_persistent_ids - current_ids)
            self.previous_persistent_ids = current_ids
            snapshot_tracks = []
            assignments = []
            for point in points:
                velocity = np.zeros(3) if point.velocity is None else np.asarray(point.velocity)
                position = np.array([point.x, point.y, point.z]) + velocity * max(0.0, self.host_time_s - anchor)
                snapshot_tracks.append(TrackSnapshot(
                    int(point.track_id), position, velocity.copy(), anchor,
                ))
                if point.observed:
                    assignments.append(AssignmentRecord(
                        self.host_time_s, anchor, int(point.track_id), None, "triangulated",
                    ))
            compute_ms = (perf_counter() - started) * 1000.0
            return Snapshot(self.host_time_s, tuple(snapshot_tracks)), assignments, compute_ms
        reconstructor = SpatiotemporalMarkerTracker(AssociationConfig(
            epipolar_gate_px=5.0,
            bootstrap_reprojection_gate_px=5.0,
            maximum_reprojection_rmse_px=4.0,
            ambiguity_margin_px=1.0 if self.consensus_views >= 3 else 0.0,
            minimum_bootstrap_views=self.consensus_views,
            minimum_ray_angle_deg=1.0,
            maximum_position_innovation=0.35,
            maximum_speed=5.0,
            measurement_sigma=0.015,
            confirmation_hits=1,
        ))
        reconstructed, _ = reconstructor.update(camera_points, self.intrinsics, self.extrinsics, timestamps)
        measurements = [
            np.array([point.x, point.y, point.z]) for point in reconstructed
            if AsyncAnonymousTracker._inside_world(np.array([point.x, point.y, point.z]))
        ]
        assignments = []
        matched_measurements = set()
        track_ids = sorted(self.tracks)
        if track_ids and measurements:
            costs = np.linalg.norm(
                np.asarray([self.tracks[track_id].state[:3] for track_id in track_ids])[:, None, :]
                - np.asarray(measurements)[None, :, :], axis=2,
            )
            gates = np.asarray([
                0.18 + 2.2 * max(0.0, self.host_time_s - self.tracks[track_id].last_observed_host_s)
                for track_id in track_ids
            ])
            costs[costs > gates[:, None]] = np.inf
            finite = np.isfinite(costs)
            pairs = []
            if np.any(finite):
                if self.use_hungarian:
                    rows, columns = linear_sum_assignment(np.where(finite, costs, 1e9))
                    pairs = list(zip(rows, columns))
                else:
                    used_rows, used_columns = set(), set()
                    for _, row, column in sorted((costs[row, column], row, column) for row, column in zip(*np.where(finite))):
                        if row not in used_rows and column not in used_columns:
                            pairs.append((row, column))
                            used_rows.add(row)
                            used_columns.add(column)
            for row, column in pairs:
                if not np.isfinite(costs[row, column]):
                    continue
                track = self.tracks[track_ids[row]]
                measurement = measurements[column]
                h = np.column_stack((np.eye(3), np.zeros((3, 3))))
                innovation = measurement - track.state[:3]
                innovation_covariance = h @ track.covariance @ h.T + np.eye(3) * 0.015**2
                gain = track.covariance @ h.T @ np.linalg.pinv(innovation_covariance)
                track.state += gain @ innovation
                track.covariance = (np.eye(6) - gain @ h) @ track.covariance
                track.last_observed_host_s = self.host_time_s
                track.last_capture_s = anchor
                track.hits += 1
                track.confirmed = track.hits >= 2
                matched_measurements.add(column)
                assignments.append(AssignmentRecord(self.host_time_s, anchor, track.track_id, None, "triangulated"))
        for index, measurement in enumerate(measurements):
            if index in matched_measurements:
                continue
            self.tracks[self.next_track_id] = KinematicTrack(
                self.next_track_id, np.r_[measurement, np.zeros(3)],
                np.diag([0.025**2] * 3 + [1.0**2] * 3),
                self.host_time_s, self.host_time_s, anchor,
            )
            self.next_track_id += 1
            self.births += 1
        for track_id in list(self.tracks):
            if self.host_time_s - self.tracks[track_id].last_observed_host_s > 0.72:
                del self.tracks[track_id]
                self.deleted_tracks += 1
        compute_ms = (perf_counter() - started) * 1000.0
        return self._snapshot(), assignments, compute_ms


def run_async_tracker(
    events: Sequence[AnonymousCaptureEvent], cameras: Sequence[CameraModel],
    method: str = "async_conservative",
) -> TrackerRun:
    if method == "async_conservative":
        tracker = AsyncAnonymousTracker(cameras, ambiguity_margin_px=1.25, assignment="hungarian")
    elif method == "async_forced_assignment":
        tracker = AsyncAnonymousTracker(cameras, ambiguity_margin_px=0.0, assignment="greedy")
    else:
        raise ValueError(method)
    run = TrackerRun(method, [], [], [], [])
    for event in events:
        started = perf_counter()
        snapshot, assignments = tracker.process(event)
        compute_ms = (perf_counter() - started) * 1000.0
        run.snapshots.append(snapshot)
        run.assignments.extend(assignments)
        run.compute_ms.append(compute_ms)
        run.correction_latency_ms.extend(
            (assignment.host_time_s - assignment.capture_time_s) * 1000.0 + compute_ms
            for assignment in assignments
        )
    run.ambiguity_rejections = tracker.ambiguity_rejections
    run.gate_rejections = tracker.gate_rejections
    run.births = tracker.births
    run.deleted_tracks = tracker.deleted_tracks
    run.rigid_group_count = len(tracker.rigid_groups)
    run.reidentified_tracks = tracker.reidentified_tracks
    return run


def run_frame_tracker(
    events: Sequence[AnonymousCaptureEvent], cameras: Sequence[CameraModel],
    method: str = "frame_consensus_hungarian",
) -> TrackerRun:
    if method == "frame_consensus_hungarian":
        tracker = FrameGroupedTracker(cameras, method, consensus_views=3, use_hungarian=True)
    elif method == "frame_epipolar_greedy":
        tracker = FrameGroupedTracker(cameras, method, consensus_views=2, use_hungarian=False)
    else:
        raise ValueError(method)
    run = TrackerRun(method, [], [], [], [])
    for event in events:
        snapshot, assignments, compute_ms = tracker.process(event)
        if snapshot is None:
            continue
        run.snapshots.append(snapshot)
        run.assignments.extend(assignments)
        run.compute_ms.append(float(compute_ms))
        run.correction_latency_ms.extend(
            (assignment.host_time_s - assignment.capture_time_s) * 1000.0 + float(compute_ms)
            for assignment in assignments
        )
    run.births = tracker.births
    run.deleted_tracks = tracker.deleted_tracks
    run.bundles = tracker.bundles
    return run


def _summary(values: Iterable[float]) -> dict:
    array = np.asarray(list(values), dtype=np.float64)
    array = array[np.isfinite(array)]
    if not len(array):
        return {"mean": None, "median": None, "p95": None, "p99": None, "maximum": None}
    return {
        "mean": float(np.mean(array)),
        "median": float(np.median(array)),
        "p95": float(np.percentile(array, 95)),
        "p99": float(np.percentile(array, 99)),
        "maximum": float(np.max(array)),
    }


def evaluate_tracker_run(
    run: TrackerRun,
    scenario: AnonymousScenario,
    cameras: Sequence[CameraModel],
    duration_s: float,
    evaluation_hz: float = 200.0,
    warmup_s: float = 0.8,
    match_gate_m: float = 0.18,
) -> dict:
    sample_times = np.arange(warmup_s, duration_s, 1.0 / evaluation_hz)
    snapshot_times = np.asarray([snapshot.host_time_s for snapshot in run.snapshots])
    matched_by_truth: dict[int, list[tuple[float, int | None]]] = {truth_id: [] for truth_id in range(TRUTH_COUNT)}
    errors_mm = []
    total_predictions = 0
    total_matches = 0
    total_truth = 0
    total_observable_truth = 0
    observable_matches = 0
    false_outputs = 0
    info_ages_ms = []
    prediction_truth_matches: dict[int, list[int]] = defaultdict(list)
    for timestamp in sample_times:
        index = int(np.searchsorted(snapshot_times, timestamp, side="right") - 1)
        truth = truth_positions(timestamp)
        observable = observable_truth_ids(timestamp, scenario, cameras)
        total_truth += TRUTH_COUNT
        total_observable_truth += len(observable)
        if index < 0:
            for truth_id in range(TRUTH_COUNT):
                matched_by_truth[truth_id].append((timestamp, None))
            continue
        snapshot = run.snapshots[index]
        predicted = []
        for track in snapshot.tracks:
            dt = max(0.0, timestamp - snapshot.host_time_s)
            predicted.append(track.position + track.velocity * dt)
        total_predictions += len(predicted)
        matches = {}
        if predicted:
            distances = np.linalg.norm(np.asarray(predicted)[:, None, :] - truth[None, :, :], axis=2)
            rows, columns = linear_sum_assignment(distances)
            for row, column in zip(rows, columns):
                if distances[row, column] > match_gate_m:
                    continue
                track = snapshot.tracks[row]
                matches[int(column)] = track.track_id
                total_matches += 1
                errors_mm.append(float(distances[row, column] * 1000.0))
                info_ages_ms.append(max(0.0, timestamp - track.last_capture_s) * 1000.0)
                prediction_truth_matches[track.track_id].append(int(column))
                if column in observable:
                    observable_matches += 1
        false_outputs += len(predicted) - len(matches)
        for truth_id in range(TRUTH_COUNT):
            matched_by_truth[truth_id].append((timestamp, matches.get(truth_id)))

    id_switches = 0
    fragmentations = 0
    id_switch_events = []
    fragmentation_events = []
    for truth_id, history in matched_by_truth.items():
        previous_id = None
        was_matched = False
        had_match = False
        gap_after_match = False
        for timestamp, track_id in history:
            if track_id is None:
                if was_matched:
                    gap_after_match = True
                was_matched = False
                continue
            if previous_id is not None and track_id != previous_id:
                id_switches += 1
                id_switch_events.append({
                    "truth_id": truth_id,
                    "timestamp_s": timestamp,
                    "previous_track_id": previous_id,
                    "new_track_id": track_id,
                })
            if gap_after_match and had_match:
                fragmentations += 1
                fragmentation_events.append({"truth_id": truth_id, "timestamp_s": timestamp})
                gap_after_match = False
            previous_id = track_id
            was_matched = True
            had_match = True

    track_dominant_truth = {}
    unique_false_tracks = 0
    for track_id in {track.track_id for snapshot in run.snapshots for track in snapshot.tracks}:
        identities = prediction_truth_matches.get(track_id, [])
        if not identities:
            unique_false_tracks += 1
            continue
        counts = np.bincount(identities, minlength=TRUTH_COUNT)
        track_dominant_truth[track_id] = int(np.argmax(counts))
    direct_cross_updates = 0
    direct_false_updates = 0
    direct_true_updates = 0
    for assignment in run.assignments:
        if assignment.candidate_truth_id is None:
            if assignment.candidate_source != "triangulated":
                direct_false_updates += 1
            continue
        direct_true_updates += 1
        dominant = track_dominant_truth.get(assignment.track_id)
        if dominant is not None and dominant != assignment.candidate_truth_id:
            direct_cross_updates += 1

    reacquisition_any_ms = []
    reacquisition_same_id_ms = []
    reacquisition_failures = 0
    identity_preservation_failures = 0
    for episode in complete_occlusion_episodes(scenario):
        history = matched_by_truth[episode["truth_id"]]
        before = [track_id for timestamp, track_id in history if timestamp < episode["start_s"] and track_id is not None]
        after = [(timestamp, track_id) for timestamp, track_id in history if timestamp >= episode["end_s"] and track_id is not None]
        if not after:
            reacquisition_failures += 1
            identity_preservation_failures += 1
            continue
        reacquisition_any_ms.append((after[0][0] - episode["end_s"]) * 1000.0)
        previous_id = before[-1] if before else None
        same = [timestamp for timestamp, track_id in after if previous_id is not None and track_id == previous_id]
        if same:
            reacquisition_same_id_ms.append((same[0] - episode["end_s"]) * 1000.0)
        else:
            identity_preservation_failures += 1

    error_summary = _summary(errors_mm)
    rmse_mm = float(np.sqrt(np.mean(np.square(errors_mm)))) if errors_mm else None
    output_duration_s = max(1e-9, duration_s - warmup_s)
    return {
        "method": run.method,
        "scenario": scenario.key,
        "rmse_mm": rmse_mm,
        "mean_error_mm": error_summary["mean"],
        "median_error_mm": error_summary["median"],
        "p95_error_mm": error_summary["p95"],
        "precision": total_matches / max(1, total_predictions),
        "recall_all": total_matches / max(1, total_truth),
        "recall_observable": observable_matches / max(1, total_observable_truth),
        "false_track_outputs": false_outputs,
        "false_track_outputs_per_s": false_outputs / output_duration_s,
        "unique_false_tracks": unique_false_tracks,
        "id_switches": id_switches,
        "id_switch_events": id_switch_events,
        "fragmentations": fragmentations,
        "fragmentation_events": fragmentation_events,
        "direct_cross_match_updates": direct_cross_updates,
        "direct_false_candidate_updates": direct_false_updates,
        "direct_true_candidate_updates": direct_true_updates,
        "reacquisition_any_ms": _summary(reacquisition_any_ms),
        "reacquisition_same_id_ms": _summary(reacquisition_same_id_ms),
        "reacquisition_failures": reacquisition_failures,
        "identity_preservation_failures": identity_preservation_failures,
        "information_age_ms": _summary(info_ages_ms),
        "end_to_end_correction_latency_ms": _summary(run.correction_latency_ms),
        "host_compute_ms": _summary(run.compute_ms),
        "native_output_hz": len(run.snapshots) / max(1e-9, duration_s),
        "accepted_corrections_hz": len(run.assignments) / max(1e-9, duration_s),
        "ambiguity_rejections": run.ambiguity_rejections,
        "gate_rejections": run.gate_rejections,
        "track_births": run.births,
        "deleted_tracks": run.deleted_tracks,
        "frame_bundles": run.bundles,
        "discovered_rigid_groups": run.rigid_group_count,
        "reidentified_tracks": run.reidentified_tracks,
        "evaluated_samples": len(sample_times),
    }
