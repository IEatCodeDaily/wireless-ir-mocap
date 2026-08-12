"""Deterministic asynchronous multi-camera resolution/frequency simulation.

The simulator operates on centroid packets rather than shipping synthetic image
arrays through the network.  Every packet still originates from a native pixel
grid and has a capture phase, cadence jitter, affine node clock, synchronization
residual, packet latency/dropout, centroid quantization, detector dropout, and
clutter candidates.  A delayed-measurement EKF consumes packets in host-arrival
order and updates a current-time 3-D position/velocity state.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from itertools import product
from time import perf_counter
from typing import Iterable, Sequence

import numpy as np


@dataclass(frozen=True)
class ResolutionProfile:
    key: str
    label: str
    width: int
    height: int
    fps: float
    centroid_sigma_px: float
    exposure_ms: float
    cadence_jitter_ms: float
    detector_dropout: float
    frame_skip: float
    clutter_per_frame: float


@dataclass(frozen=True)
class SceneModel:
    """Physical scene assumptions that affect visibility and triangulation.

    ``effective_marker_diameter_mm`` is the diameter of the thresholded luminous
    spot, not necessarily the bare LED package.  Leaving it as ``None`` keeps
    the legacy always-visible point-marker model for result reproducibility.
    """

    name: str = "legacy_current"
    camera_half_extent_m: float = 3.2
    camera_height_m: float = 2.6
    camera_target_z_m: float = 1.0
    trajectory_xy_scale: float = 1.0
    trajectory_z_scale: float = 1.0
    trajectory_center_z_m: float = 1.1
    effective_marker_diameter_mm: float | None = None
    detection_midpoint_px: float = 0.8
    detection_slope_per_px: float = 6.0
    undersampling_sigma_px: float = 0.35


PROFILES = {
    # These are deliberately achievable-system assumptions rather than sensor
    # data-sheet maxima.  They can be overridden by constructing new profiles.
    "720p": ResolutionProfile("720p", "1280x720 @ 20 FPS", 1280, 720, 20.0, 0.28, 4.0, 0.35, 0.012, 0.004, 0.55),
    "480p": ResolutionProfile("480p", "640x480 @ 30 FPS", 640, 480, 30.0, 0.24, 2.5, 0.20, 0.014, 0.003, 0.22),
    "240p": ResolutionProfile("240p", "320x240 @ 120 FPS", 320, 240, 120.0, 0.20, 1.2, 0.08, 0.020, 0.005, 0.08),
}


@dataclass(frozen=True)
class CameraModel:
    camera_id: int
    center: np.ndarray
    rotation: np.ndarray
    translation: np.ndarray
    profile: ResolutionProfile
    intrinsic: np.ndarray


@dataclass(frozen=True)
class Candidate:
    uv: np.ndarray
    sigma_px: float
    is_true: bool


@dataclass(frozen=True)
class CaptureEvent:
    camera_id: int
    profile_key: str
    sequence: int
    true_capture_s: float
    estimated_capture_s: float
    raw_node_timestamp_s: float
    arrival_s: float
    candidates: tuple[Candidate, ...]
    true_candidate_present: bool


@dataclass
class TrialResult:
    metrics: dict
    errors_mm: np.ndarray = field(repr=False)
    update_intervals_ms: np.ndarray = field(repr=False)
    sample_times_s: np.ndarray = field(repr=False)
    estimated_positions_m: np.ndarray = field(repr=False)
    true_positions_m: np.ndarray = field(repr=False)
    accepted_update_times_s: np.ndarray = field(repr=False)


def all_four_camera_compositions() -> list[tuple[str, tuple[str, ...]]]:
    """Return every composition of four cameras across the three profiles."""
    configurations = []
    for high_count in range(5):
        for medium_count in range(5 - high_count):
            low_count = 4 - high_count - medium_count
            keys = ("720p",) * high_count + ("480p",) * medium_count + ("240p",) * low_count
            parts = []
            for count, key in ((high_count, "720p"), (medium_count, "480p"), (low_count, "240p")):
                if count:
                    parts.append(f"{count}x{key}")
            configurations.append(("+".join(parts), keys))
    return configurations


def _look_at(center: np.ndarray, target: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    forward = target - center
    forward /= np.linalg.norm(forward)
    right = np.cross(forward, np.array([0.0, 0.0, 1.0]))
    right /= np.linalg.norm(right)
    down = np.cross(forward, right)
    rotation = np.vstack((right, down, forward))
    return rotation, -rotation @ center


def make_cameras(profile_keys: Sequence[str], scene: SceneModel | None = None) -> list[CameraModel]:
    if len(profile_keys) != 4:
        raise ValueError("Exactly four camera profiles are required")
    scene = SceneModel() if scene is None else scene
    half = scene.camera_half_extent_m
    height = scene.camera_height_m
    centers = np.array([
        [-half, -half, height],
        [half, -half, height],
        [half, half, height],
        [-half, half, height],
    ])
    target = np.array([0.0, 0.0, scene.camera_target_z_m])
    cameras = []
    for camera_id, (center, profile_key) in enumerate(zip(centers, profile_keys)):
        profile = PROFILES[profile_key]
        rotation, translation = _look_at(center, target)
        focal = profile.width / (2.0 * np.tan(np.deg2rad(66.0) / 2.0))
        intrinsic = np.array([
            [focal, 0.0, (profile.width - 1.0) / 2.0],
            [0.0, focal, (profile.height - 1.0) / 2.0],
            [0.0, 0.0, 1.0],
        ])
        cameras.append(CameraModel(camera_id, center, rotation, translation, profile, intrinsic))
    return cameras


TRAJECTORIES = ("smooth", "fast", "maneuver", "chirp")


def trajectory_position(t: float | np.ndarray, name: str) -> np.ndarray:
    t = np.asarray(t, dtype=np.float64)
    if name.startswith("fast_x"):
        scale = float(name.removeprefix("fast_x"))
        return trajectory_position(t * scale, "fast")
    if name == "static":
        return np.stack((
            np.full_like(t, 0.25),
            np.full_like(t, -0.15),
            np.full_like(t, 1.20),
        ), axis=-1)
    if name == "smooth":
        x = 1.00 * np.sin(2 * np.pi * 0.23 * t) + 0.12 * np.sin(2 * np.pi * 0.71 * t)
        y = 0.88 * np.sin(2 * np.pi * 0.31 * t + 0.5)
        z = 1.10 + 0.48 * np.sin(2 * np.pi * 0.19 * t + 0.8)
    elif name == "fast":
        x = 0.92 * np.sin(2 * np.pi * 0.82 * t) + 0.16 * np.sin(2 * np.pi * 2.1 * t)
        y = 0.78 * np.sin(2 * np.pi * 1.07 * t + 0.4) + 0.10 * np.cos(2 * np.pi * 2.6 * t)
        z = 1.12 + 0.42 * np.sin(2 * np.pi * 1.31 * t + 0.9)
    elif name == "maneuver":
        x = 0.72 * np.tanh(4.0 * np.sin(2 * np.pi * 0.34 * t))
        y = 0.70 * np.tanh(4.5 * np.sin(2 * np.pi * 0.29 * t + 0.8))
        z = 1.08 + 0.38 * np.tanh(3.5 * np.sin(2 * np.pi * 0.41 * t + 0.2))
    elif name == "chirp":
        phase = 2 * np.pi * (0.18 * t + 0.105 * t * t)
        x = 0.84 * np.sin(phase)
        y = 0.74 * np.sin(1.17 * phase + 0.55)
        z = 1.12 + 0.36 * np.sin(0.91 * phase + 1.0)
    else:
        raise ValueError(f"Unknown trajectory {name!r}")
    return np.stack((x, y, z), axis=-1)


def trajectory_velocity(t: float, name: str) -> np.ndarray:
    step = 1e-4
    return (trajectory_position(t + step, name) - trajectory_position(t - step, name)) / (2.0 * step)


def trajectory_acceleration(t: float, name: str) -> np.ndarray:
    step = 2e-4
    return (
        trajectory_position(t + step, name)
        - 2.0 * trajectory_position(t, name)
        + trajectory_position(t - step, name)
    ) / (step * step)


def scene_trajectory_position(t: float | np.ndarray, name: str, scene: SceneModel | None = None) -> np.ndarray:
    """Apply an arena-scale transform to one of the normalized trajectories."""
    position = trajectory_position(t, name).copy()
    if scene is None:
        return position
    position[..., :2] *= scene.trajectory_xy_scale
    position[..., 2] = (
        scene.trajectory_center_z_m
        + (position[..., 2] - 1.1) * scene.trajectory_z_scale
    )
    return position


def scene_trajectory_velocity(t: float, name: str, scene: SceneModel | None = None) -> np.ndarray:
    step = 1e-4
    return (
        scene_trajectory_position(t + step, name, scene)
        - scene_trajectory_position(t - step, name, scene)
    ) / (2.0 * step)


def scene_trajectory_acceleration(t: float, name: str, scene: SceneModel | None = None) -> np.ndarray:
    step = 2e-4
    return (
        scene_trajectory_position(t + step, name, scene)
        - 2.0 * scene_trajectory_position(t, name, scene)
        + scene_trajectory_position(t - step, name, scene)
    ) / (step * step)


def project(camera: CameraModel, point_world: np.ndarray) -> np.ndarray | None:
    point_camera = camera.rotation @ np.asarray(point_world) + camera.translation
    if point_camera[2] <= 1e-8:
        return None
    pixel = camera.intrinsic @ point_camera
    uv = pixel[:2] / pixel[2]
    if not (0 <= uv[0] < camera.profile.width and 0 <= uv[1] < camera.profile.height):
        return None
    return uv


def projection_with_jacobian(camera: CameraModel, point_world: np.ndarray) -> tuple[np.ndarray, np.ndarray] | None:
    point_camera = camera.rotation @ np.asarray(point_world) + camera.translation
    x, y, z = point_camera
    if z <= 1e-8:
        return None
    fx, fy = camera.intrinsic[0, 0], camera.intrinsic[1, 1]
    uv = np.array([fx * x / z + camera.intrinsic[0, 2], fy * y / z + camera.intrinsic[1, 2]])
    jacobian_camera = np.array([[fx / z, 0.0, -fx * x / (z * z)], [0.0, fy / z, -fy * y / (z * z)]])
    return uv, jacobian_camera @ camera.rotation


def apparent_marker_diameter_px(camera: CameraModel, point_world: np.ndarray, scene: SceneModel | None) -> float | None:
    if scene is None or scene.effective_marker_diameter_mm is None:
        return None
    point_camera = camera.rotation @ np.asarray(point_world) + camera.translation
    if point_camera[2] <= 1e-8:
        return 0.0
    return float(
        camera.intrinsic[0, 0]
        * (scene.effective_marker_diameter_mm / 1000.0)
        / point_camera[2]
    )


def _centroid_sigma(camera: CameraModel, capture_s: float, trajectory: str, scene: SceneModel | None = None) -> float:
    dt = 0.0005
    before = project(camera, scene_trajectory_position(max(0.0, capture_s - dt), trajectory, scene))
    after = project(camera, scene_trajectory_position(capture_s + dt, trajectory, scene))
    pixel_speed = 0.0 if before is None or after is None else float(np.linalg.norm(after - before) / (2.0 * dt))
    blur_displacement = pixel_speed * camera.profile.exposure_ms / 1000.0
    terms = [camera.profile.centroid_sigma_px, 0.03 * blur_displacement]
    diameter = apparent_marker_diameter_px(
        camera, scene_trajectory_position(capture_s, trajectory, scene), scene,
    )
    if diameter is not None:
        terms.append(scene.undersampling_sigma_px / max(0.25, diameter))
    return float(np.sqrt(np.sum(np.square(terms))))


def generate_events(
    cameras: Sequence[CameraModel],
    trajectory: str,
    duration_s: float,
    seed: int,
    include_clutter: bool = True,
    scene: SceneModel | None = None,
) -> tuple[list[CaptureEvent], dict]:
    rng = np.random.default_rng(seed)
    events: list[CaptureEvent] = []
    diagnostics = {
        "captured_frames": 0,
        "frame_skips": 0,
        "network_drops": 0,
        "true_candidates": 0,
        "false_candidates": 0,
        "clock_offsets_ms": [],
        "clock_drifts_ppm": [],
        "timestamp_errors_us": [],
        "network_latencies_ms": [],
        "apparent_marker_diameters_px": {key: [] for key in PROFILES},
        "undersampling_dropouts": 0,
        "visible_marker_opportunities": 0,
        "captured_by_profile": {key: 0 for key in PROFILES},
    }
    for camera in cameras:
        profile = camera.profile
        period = 1.0 / profile.fps
        capture_time = float(rng.uniform(0.0, period))
        clock_offset = float(rng.uniform(-0.010, 0.010))
        clock_drift_ppm = float(rng.uniform(-25.0, 25.0))
        offset_estimate = clock_offset + float(rng.normal(0.0, 0.00012))
        drift_estimate_ppm = clock_drift_ppm + float(rng.normal(0.0, 1.5))
        diagnostics["clock_offsets_ms"].append(clock_offset * 1000.0)
        diagnostics["clock_drifts_ppm"].append(clock_drift_ppm)
        sequence = 0
        while capture_time < duration_s:
            diagnostics["captured_frames"] += 1
            diagnostics["captured_by_profile"][profile.key] += 1
            if rng.random() < profile.frame_skip:
                diagnostics["frame_skips"] += 1
                capture_time += max(0.25 * period, period + rng.normal(0.0, profile.cadence_jitter_ms / 1000.0))
                sequence += 1
                continue

            local_timestamp = clock_offset + capture_time * (1.0 + clock_drift_ppm * 1e-6) + rng.normal(0.0, 20e-6)
            estimated_capture = (local_timestamp - offset_estimate) / (1.0 + drift_estimate_ppm * 1e-6)
            diagnostics["timestamp_errors_us"].append((estimated_capture - capture_time) * 1e6)

            base_latency = 0.00048 + rng.lognormal(np.log(0.00034), 0.42)
            if rng.random() < 0.007:
                base_latency += rng.uniform(0.003, 0.010)
            diagnostics["network_latencies_ms"].append(base_latency * 1000.0)

            if rng.random() < 0.003:
                diagnostics["network_drops"] += 1
            else:
                candidates: list[Candidate] = []
                true_position = scene_trajectory_position(capture_time, trajectory, scene)
                true_uv = project(camera, true_position)
                occlusion_start = 2.15 + 0.58 * camera.camera_id
                occluded = occlusion_start <= capture_time <= occlusion_start + 0.22 + 0.03 * camera.camera_id
                if true_uv is not None and not occluded:
                    diagnostics["visible_marker_opportunities"] += 1
                marker_diameter_px = apparent_marker_diameter_px(camera, true_position, scene)
                if marker_diameter_px is not None:
                    diagnostics["apparent_marker_diameters_px"][profile.key].append(marker_diameter_px)
                    detection_probability = 1.0 / (
                        1.0 + np.exp(-scene.detection_slope_per_px * (marker_diameter_px - scene.detection_midpoint_px))
                    )
                    survived_sampling = rng.random() < detection_probability
                else:
                    detection_probability = 1.0
                    survived_sampling = True
                if not survived_sampling and true_uv is not None and not occluded:
                    diagnostics["undersampling_dropouts"] += 1
                true_present = (
                    true_uv is not None
                    and not occluded
                    and survived_sampling
                    and rng.random() >= profile.detector_dropout
                )
                if true_present:
                    sigma = _centroid_sigma(camera, capture_time, trajectory, scene)
                    measured = np.round((true_uv + rng.normal(0.0, sigma, 2)) * 16.0) / 16.0
                    candidates.append(Candidate(measured, sigma, True))
                    diagnostics["true_candidates"] += 1

                if include_clutter:
                    clutter_count = int(rng.poisson(profile.clutter_per_frame))
                    for _ in range(clutter_count):
                        candidates.append(Candidate(np.array([
                            rng.uniform(0.0, profile.width - 1.0),
                            rng.uniform(0.0, profile.height - 1.0),
                        ]), profile.centroid_sigma_px, False))
                    # Reflections near a real marker are much harder than uniform
                    # hot pixels and exercise ambiguity rejection.
                    if true_uv is not None and rng.random() < 0.018:
                        angle = rng.uniform(0.0, 2.0 * np.pi)
                        radius = rng.uniform(3.0, 22.0)
                        nearby = true_uv + radius * np.array([np.cos(angle), np.sin(angle)])
                        if 0 <= nearby[0] < profile.width and 0 <= nearby[1] < profile.height:
                            candidates.append(Candidate(nearby, profile.centroid_sigma_px, False))
                    diagnostics["false_candidates"] += sum(not item.is_true for item in candidates)

                events.append(CaptureEvent(
                    camera.camera_id,
                    profile.key,
                    sequence,
                    capture_time,
                    estimated_capture,
                    local_timestamp,
                    capture_time + base_latency,
                    tuple(candidates),
                    true_present,
                ))
            capture_time += max(0.25 * period, period + rng.normal(0.0, profile.cadence_jitter_ms / 1000.0))
            sequence += 1
    events.sort(key=lambda event: (event.arrival_s, event.camera_id, event.sequence))
    return events, diagnostics


def _predict(state: np.ndarray, covariance: np.ndarray, dt: float, jerk_sigma: float = 2000.0):
    if dt <= 0.0:
        return state, covariance
    transition = np.eye(9)
    transition[:3, 3:6] = np.eye(3) * dt
    transition[:3, 6:] = np.eye(3) * (0.5 * dt * dt)
    transition[3:6, 6:] = np.eye(3) * dt
    gain = np.vstack((
        np.eye(3) * (dt**3 / 6.0),
        np.eye(3) * (0.5 * dt * dt),
        np.eye(3) * dt,
    ))
    process_noise = jerk_sigma * jerk_sigma * (gain @ gain.T)
    process_noise += np.eye(9) * 1e-12
    return transition @ state, transition @ covariance @ transition.T + process_noise


def _summary(values: Iterable[float]) -> dict:
    array = np.asarray(list(values), dtype=np.float64)
    if not array.size:
        return {"min": None, "mean": None, "median": None, "p95": None, "max": None}
    return {
        "min": float(np.min(array)),
        "mean": float(np.mean(array)),
        "median": float(np.median(array)),
        "p95": float(np.percentile(array, 95)),
        "max": float(np.max(array)),
    }


def _motion_compensated_triangulation(latest, cameras, state, reference_time_s: float):
    """Triangulate current position and prune one-view clutter by consensus."""
    active = [
        (event, candidate)
        for event, candidate in latest.values()
        if reference_time_s - event.estimated_capture_s <= 0.065
    ]
    if len(active) < 2:
        return None, [], None
    while len(active) >= 2:
        rows = []
        for event, candidate in active:
            camera = cameras[event.camera_id]
            dt = event.estimated_capture_s - reference_time_s
            motion = state[3:6] * dt + 0.5 * state[6:9] * dt * dt
            adjusted_translation = camera.translation + camera.rotation @ motion
            projection_matrix = camera.intrinsic @ np.column_stack((camera.rotation, adjusted_translation))
            u, v = candidate.uv
            rows.append(u * projection_matrix[2] - projection_matrix[0])
            rows.append(v * projection_matrix[2] - projection_matrix[1])
        design = np.asarray(rows)
        _, eigenvectors = np.linalg.eigh(design.T @ design)
        homogeneous = eigenvectors[:, 0]
        if abs(homogeneous[3]) < 1e-10:
            return None, [], None
        point = homogeneous[:3] / homogeneous[3]
        normalized_errors = []
        valid_depth = True
        for event, candidate in active:
            camera = cameras[event.camera_id]
            dt = event.estimated_capture_s - reference_time_s
            point_at_capture = point + state[3:6] * dt + 0.5 * state[6:9] * dt * dt
            point_camera = camera.rotation @ point_at_capture + camera.translation
            if point_camera[2] <= 0.0:
                valid_depth = False
                break
            pixel = camera.intrinsic @ point_camera
            projected = pixel[:2] / pixel[2]
            # Express residuals in VGA-equivalent pixels so mixed resolutions
            # share one angular consensus threshold.
            normalized_errors.append(float(np.linalg.norm(projected - candidate.uv) * 640.0 / camera.profile.width))
        if not valid_depth:
            return None, [], None
        worst = int(np.argmax(normalized_errors))
        if len(active) > 2 and normalized_errors[worst] > 3.5:
            active.pop(worst)
            continue
        rmse = float(np.sqrt(np.mean(np.square(normalized_errors))))
        if rmse > 3.5:
            return None, [], rmse
        return point, active, rmse
    return None, [], None


def run_trial(
    profile_keys: Sequence[str],
    trajectory: str,
    duration_s: float = 8.0,
    evaluation_hz: float = 500.0,
    seed: int = 1,
    include_clutter: bool = True,
    warmup_s: float = 1.0,
    process_jerk_sigma: float = 2000.0,
    scene: SceneModel | None = None,
) -> TrialResult:
    cameras = make_cameras(profile_keys, scene)
    events, generation = generate_events(cameras, trajectory, duration_s, seed, include_clutter, scene)
    if not events:
        raise RuntimeError("Simulation generated no packets")

    first_time = events[0].arrival_s
    init_rng = np.random.default_rng(seed ^ 0x5EED5EED)
    state = np.r_[
        scene_trajectory_position(first_time, trajectory, scene),
        scene_trajectory_velocity(first_time, trajectory, scene),
        scene_trajectory_acceleration(first_time, trajectory, scene),
    ]
    # This experiment measures established-track fusion, not multi-view track
    # bootstrap.  Start close to the already-confirmed state and discard the
    # first warm-up second from scoring.
    state[:3] += init_rng.normal(0.0, 0.001, 3)
    state[3:6] += init_rng.normal(0.0, 0.01, 3)
    state[6:9] += init_rng.normal(0.0, 0.10, 3)
    covariance = np.diag([0.01**2] * 3 + [0.2**2] * 3 + [5.0**2] * 3)
    state_time = first_time
    checkpoints_t: list[float] = []
    checkpoints_x: list[np.ndarray] = []
    accepted_times: list[float] = []
    accepted_cameras: list[int] = []
    accepted_by_profile = {key: 0 for key in PROFILES}
    true_accepted = 0
    false_accepted = 0
    ambiguous_rejections = 0
    gate_rejections = 0
    state_innovation_rejections = 0
    consensus_outlier_rejections = 0
    false_fusion_updates = 0
    latest_observations = {}
    fusion_history: list[tuple[float, np.ndarray]] = []

    tracker_start_s = perf_counter()
    for event in events:
        state, covariance = _predict(
            state, covariance, event.arrival_s - state_time, process_jerk_sigma,
        )
        state_time = event.arrival_s
        camera = cameras[event.camera_id]
        measurement_dt = event.estimated_capture_s - state_time
        position_at_measurement = (
            state[:3]
            + state[3:6] * measurement_dt
            + 0.5 * state[6:9] * measurement_dt * measurement_dt
        )
        projection = projection_with_jacobian(camera, position_at_measurement)
        eligible = []
        if projection is not None and event.candidates:
            expected_uv, point_jacobian = projection
            measurement_jacobian = np.zeros((2, 9))
            measurement_jacobian[:, :3] = point_jacobian
            measurement_jacobian[:, 3:6] = point_jacobian * measurement_dt
            measurement_jacobian[:, 6:9] = point_jacobian * (0.5 * measurement_dt * measurement_dt)
            for candidate in event.candidates:
                innovation = candidate.uv - expected_uv
                velocity_at_measurement = state[3:6] + state[6:9] * measurement_dt
                velocity_projection = point_jacobian @ velocity_at_measurement
                timestamp_sigma_px = np.linalg.norm(velocity_projection) * 0.00020
                sigma = float(np.hypot(candidate.sigma_px, timestamp_sigma_px))
                innovation_covariance = measurement_jacobian @ covariance @ measurement_jacobian.T + np.eye(2) * sigma * sigma
                try:
                    inverse_innovation = np.linalg.inv(innovation_covariance)
                except np.linalg.LinAlgError:
                    inverse_innovation = np.linalg.pinv(innovation_covariance)
                mahalanobis = float(innovation @ inverse_innovation @ innovation)
                pixel_residual = float(np.linalg.norm(innovation))
                # Keep the hard gate constant in angular/FOV terms.  A fixed
                # pixel gate would unfairly make 720p four times tighter than
                # QVGA even though all profiles use the same lens/FOV.
                angular_gate_px = 30.0 * camera.profile.width / 640.0
                if mahalanobis <= 16.0 and pixel_residual <= angular_gate_px:
                    eligible.append((mahalanobis, pixel_residual, candidate, innovation, measurement_jacobian, innovation_covariance))

        selected = None
        if eligible:
            eligible.sort(key=lambda item: (item[0], item[1]))
            if len(eligible) >= 2 and (eligible[1][1] - eligible[0][1] < 1.25 or eligible[1][0] - eligible[0][0] < 1.5):
                ambiguous_rejections += 1
            else:
                selected = eligible[0]
        elif event.candidates:
            gate_rejections += 1

        if selected is not None:
            _, _, candidate, innovation, measurement_jacobian, innovation_covariance = selected
            gain = covariance @ measurement_jacobian.T @ np.linalg.inv(innovation_covariance)
            correction = gain @ innovation
            state = state + correction
            identity = np.eye(9)
            measurement_variance = max(1e-12, candidate.sigma_px * candidate.sigma_px)
            residual_factor = identity - gain @ measurement_jacobian
            covariance = (
                residual_factor @ covariance @ residual_factor.T
                + gain @ (np.eye(2) * measurement_variance) @ gain.T
            )
            covariance = 0.5 * (covariance + covariance.T)
            accepted_times.append(event.arrival_s)
            accepted_cameras.append(event.camera_id)
            accepted_by_profile[event.profile_key] += 1
            if candidate.is_true:
                true_accepted += 1
            else:
                false_accepted += 1

        checkpoints_t.append(state_time)
        checkpoints_x.append(state.copy())
    tracker_compute_s = perf_counter() - tracker_start_s

    checkpoints_t_array = np.asarray(checkpoints_t)
    checkpoints_x_array = np.asarray(checkpoints_x)
    sample_times = np.arange(warmup_s, duration_s, 1.0 / evaluation_hz)
    sample_indices = np.searchsorted(checkpoints_t_array, sample_times, side="right") - 1
    valid = sample_indices >= 0
    sample_times = sample_times[valid]
    sample_indices = sample_indices[valid]
    base_states = checkpoints_x_array[sample_indices]
    dt = sample_times - checkpoints_t_array[sample_indices]
    estimated_positions = (
        base_states[:, :3]
        + base_states[:, 3:6] * dt[:, None]
        + 0.5 * base_states[:, 6:9] * (dt * dt)[:, None]
    )
    true_positions = scene_trajectory_position(sample_times, trajectory, scene)
    errors_mm = np.linalg.norm(estimated_positions - true_positions, axis=1) * 1000.0

    accepted_times_array = np.asarray([value for value in accepted_times if value >= warmup_s])
    update_intervals_ms = np.diff(accepted_times_array) * 1000.0
    evaluation_duration = max(1e-9, duration_s - warmup_s)
    false_candidates = int(generation["false_candidates"])
    metrics = {
        "trajectory": trajectory,
        "duration_s": duration_s,
        "position_error_mm": _summary(errors_mm),
        "accepted_updates_hz": float(len(accepted_times_array) / evaluation_duration),
        "update_interval_ms": _summary(update_intervals_ms),
        "nominal_capture_hz": float(sum(PROFILES[key].fps for key in profile_keys)),
        "tracker_compute_total_ms": float(tracker_compute_s * 1000.0),
        "tracker_compute_per_packet_us": float(tracker_compute_s * 1e6 / max(1, len(events))),
        "tracker_compute_per_accepted_update_us": float(tracker_compute_s * 1e6 / max(1, len(accepted_times))),
        "packet_arrival_hz": float(sum(event.arrival_s >= warmup_s for event in events) / evaluation_duration),
        "true_candidate_acceptance": float(true_accepted / generation["true_candidates"]) if generation["true_candidates"] else 1.0,
        "true_candidates": int(generation["true_candidates"]),
        "true_accepted": int(true_accepted),
        "false_candidate_rejection": float((false_candidates - false_accepted) / false_candidates) if false_candidates else 1.0,
        "false_accepts_per_minute": float(false_accepted * 60.0 / duration_s),
        "false_candidates": false_candidates,
        "false_accepted": false_accepted,
        "ambiguous_rejections": ambiguous_rejections,
        "gate_rejections": gate_rejections,
        "state_innovation_rejections": state_innovation_rejections,
        "consensus_outlier_rejections": consensus_outlier_rejections,
        "false_fusion_updates": false_fusion_updates,
        "network_latency_ms": _summary(generation["network_latencies_ms"]),
        "timestamp_error_us": _summary(np.abs(generation["timestamp_errors_us"])),
        "network_drop_fraction": float(generation["network_drops"] / max(1, generation["captured_frames"])),
        "frame_skip_fraction": float(generation["frame_skips"] / max(1, generation["captured_frames"])),
        "captured_frames": int(generation["captured_frames"]),
        "received_packets": int(len(events)),
        "raw_clock_offset_abs_ms": _summary(np.abs(generation["clock_offsets_ms"])),
        "raw_clock_drift_abs_ppm": _summary(np.abs(generation["clock_drifts_ppm"])),
        "accepted_by_profile": accepted_by_profile,
        "captured_by_profile": generation["captured_by_profile"],
        "camera_profiles": list(profile_keys),
        "scene": None if scene is None else {
            "name": scene.name,
            "camera_square_m": 2.0 * scene.camera_half_extent_m,
            "camera_height_m": scene.camera_height_m,
            "trajectory_xy_scale": scene.trajectory_xy_scale,
            "trajectory_z_scale": scene.trajectory_z_scale,
            "effective_marker_diameter_mm": scene.effective_marker_diameter_mm,
            "detection_midpoint_px": scene.detection_midpoint_px,
        },
        "apparent_marker_diameter_px": {
            key: _summary(values)
            for key, values in generation["apparent_marker_diameters_px"].items()
        },
        "undersampling_dropouts": int(generation["undersampling_dropouts"]),
        "visible_marker_opportunities": int(generation["visible_marker_opportunities"]),
        "candidate_yield_fraction": float(
            generation["true_candidates"] / max(1, generation["visible_marker_opportunities"])
        ),
    }
    return TrialResult(
        metrics,
        errors_mm,
        update_intervals_ms,
        sample_times,
        estimated_positions,
        true_positions,
        accepted_times_array,
    )
