"""Baselines for comparing event-driven and frame-synchronized 3-D tracking."""

from __future__ import annotations

from dataclasses import dataclass, field
from time import perf_counter
from typing import Sequence

import numpy as np

from irtracking.multirate_fusion import (
    CameraModel,
    CaptureEvent,
    SceneModel,
    _centroid_sigma,
    apparent_marker_diameter_px,
    project,
    scene_trajectory_position,
)


@dataclass(frozen=True)
class TimedObservation:
    camera_id: int
    uv: np.ndarray
    true_capture_s: float
    estimated_capture_s: float
    arrival_s: float


@dataclass(frozen=True)
class Reconstruction:
    reference_s: float
    release_s: float
    position_m: np.ndarray
    velocity_m_s: np.ndarray
    camera_count: int
    capture_skew_ms: float
    reprojection_rmse_px: float
    compute_us: float


@dataclass
class ReconstructionSeries:
    method: str
    expected_opportunities: int
    reconstructions: list[Reconstruction] = field(default_factory=list)
    candidate_observations: int = 0
    possible_observations: int = 0


def _true_observation(event: CaptureEvent) -> TimedObservation | None:
    candidate = next((candidate for candidate in event.candidates if candidate.is_true), None)
    if candidate is None:
        return None
    return TimedObservation(
        camera_id=event.camera_id,
        uv=candidate.uv,
        true_capture_s=event.true_capture_s,
        estimated_capture_s=event.estimated_capture_s,
        arrival_s=event.arrival_s,
    )


def triangulate_dlt(
    observations: Sequence[TimedObservation],
    cameras: Sequence[CameraModel],
    reference_s: float,
    velocity_m_s: np.ndarray | None = None,
    compensate_timestamps: bool = False,
) -> tuple[np.ndarray | None, float | None]:
    """Calibrated multi-view DLT with optional constant-velocity time compensation."""
    if len(observations) < 2:
        return None, None
    velocity = np.zeros(3) if velocity_m_s is None else np.asarray(velocity_m_s, dtype=np.float64)
    rows = []
    for observation in observations:
        camera = cameras[observation.camera_id]
        dt = observation.estimated_capture_s - reference_s if compensate_timestamps else 0.0
        adjusted_translation = camera.translation + camera.rotation @ (velocity * dt)
        projection = camera.intrinsic @ np.column_stack((camera.rotation, adjusted_translation))
        u, v = observation.uv
        rows.append(u * projection[2] - projection[0])
        rows.append(v * projection[2] - projection[1])
    design = np.asarray(rows)
    _, eigenvectors = np.linalg.eigh(design.T @ design)
    homogeneous = eigenvectors[:, 0]
    if abs(homogeneous[3]) < 1e-12:
        return None, None
    point = homogeneous[:3] / homogeneous[3]
    if not np.all(np.isfinite(point)):
        return None, None

    errors = []
    for observation in observations:
        camera = cameras[observation.camera_id]
        dt = observation.estimated_capture_s - reference_s if compensate_timestamps else 0.0
        point_at_capture = point + velocity * dt
        projected = project(camera, point_at_capture)
        if projected is None:
            return None, None
        errors.append(np.linalg.norm(projected - observation.uv) * 640.0 / camera.profile.width)
    return point, float(np.sqrt(np.mean(np.square(errors))))


def _next_velocity(series: ReconstructionSeries, reference_s: float, position_m: np.ndarray) -> np.ndarray:
    if not series.reconstructions:
        return np.zeros(3)
    previous = series.reconstructions[-1]
    dt = reference_s - previous.reference_s
    if dt <= 1e-4:
        return previous.velocity_m_s.copy()
    instantaneous = (position_m - previous.position_m) / dt
    speed = float(np.linalg.norm(instantaneous))
    if speed > 15.0:
        instantaneous *= 15.0 / speed
    if len(series.reconstructions) == 1:
        return instantaneous
    return 0.65 * previous.velocity_m_s + 0.35 * instantaneous


def _append(
    series: ReconstructionSeries,
    observations: Sequence[TimedObservation],
    reference_s: float,
    release_s: float,
    point: np.ndarray,
    reprojection_rmse_px: float,
    compute_us: float,
) -> None:
    captures = np.asarray([observation.true_capture_s for observation in observations])
    velocity = _next_velocity(series, reference_s, point)
    series.reconstructions.append(Reconstruction(
        reference_s=float(reference_s),
        release_s=float(release_s),
        position_m=np.asarray(point),
        velocity_m_s=velocity,
        camera_count=len(observations),
        capture_skew_ms=float((captures.max() - captures.min()) * 1000.0),
        reprojection_rmse_px=float(reprojection_rmse_px),
        compute_us=float(compute_us),
    ))


def kalman_filter_series(
    source: ReconstructionSeries,
    method: str,
    acceleration_sigma_m_s2: float,
    measurement_sigma_m: float = 0.003,
) -> ReconstructionSeries:
    """Causal constant-velocity 3-D Kalman filter for triangulated frame positions."""
    target = ReconstructionSeries(
        method=method,
        expected_opportunities=source.expected_opportunities,
        candidate_observations=source.candidate_observations,
        possible_observations=source.possible_observations,
    )
    state = None
    covariance = None
    state_time = None
    identity = np.eye(6)
    observation_matrix = np.zeros((3, 6))
    observation_matrix[:, :3] = np.eye(3)
    for reconstruction in source.reconstructions:
        started = perf_counter()
        if state is None:
            state = np.r_[reconstruction.position_m, np.zeros(3)]
            covariance = np.diag([0.02**2] * 3 + [1.0**2] * 3)
            state_time = reconstruction.reference_s
        else:
            dt = max(0.0, reconstruction.reference_s - state_time)
            transition = np.eye(6)
            transition[:3, 3:] = np.eye(3) * dt
            gain_noise = np.vstack((np.eye(3) * (0.5 * dt * dt), np.eye(3) * dt))
            process_noise = acceleration_sigma_m_s2**2 * (gain_noise @ gain_noise.T)
            state = transition @ state
            covariance = transition @ covariance @ transition.T + process_noise + np.eye(6) * 1e-12
            state_time = reconstruction.reference_s

            innovation = reconstruction.position_m - observation_matrix @ state
            innovation_covariance = (
                observation_matrix @ covariance @ observation_matrix.T
                + np.eye(3) * measurement_sigma_m**2
            )
            kalman_gain = covariance @ observation_matrix.T @ np.linalg.inv(innovation_covariance)
            state = state + kalman_gain @ innovation
            residual = identity - kalman_gain @ observation_matrix
            covariance = (
                residual @ covariance @ residual.T
                + kalman_gain @ (np.eye(3) * measurement_sigma_m**2) @ kalman_gain.T
            )
            covariance = 0.5 * (covariance + covariance.T)
        filter_compute_us = (perf_counter() - started) * 1e6
        target.reconstructions.append(Reconstruction(
            reference_s=reconstruction.reference_s,
            release_s=reconstruction.release_s,
            position_m=state[:3].copy(),
            velocity_m_s=state[3:].copy(),
            camera_count=reconstruction.camera_count,
            capture_skew_ms=reconstruction.capture_skew_ms,
            reprojection_rmse_px=reconstruction.reprojection_rmse_px,
            compute_us=reconstruction.compute_us + filter_compute_us,
        ))
    return target


def software_synchronized_dlt(
    events: Sequence[CaptureEvent],
    cameras: Sequence[CameraModel],
    duration_s: float,
) -> ReconstructionSeries:
    """Nearest-frame batching at the slowest camera rate, followed by DLT."""
    common_fps = min(camera.profile.fps for camera in cameras)
    period = 1.0 / common_fps
    targets = np.arange(0.0, duration_s, period)
    by_camera: dict[int, list[TimedObservation]] = {camera.camera_id: [] for camera in cameras}
    for event in events:
        observation = _true_observation(event)
        if observation is not None:
            by_camera[event.camera_id].append(observation)
    for observations in by_camera.values():
        observations.sort(key=lambda observation: observation.estimated_capture_s)

    series = ReconstructionSeries("software_sync_dlt_cv", len(targets))
    used: dict[int, set[float]] = {camera.camera_id: set() for camera in cameras}
    tolerance = 0.52 * period
    for target in targets:
        selected = []
        for camera in cameras:
            candidates = by_camera[camera.camera_id]
            if not candidates:
                continue
            times = np.asarray([candidate.estimated_capture_s for candidate in candidates])
            index = int(np.searchsorted(times, target))
            choices = [choice for choice in (index - 1, index) if 0 <= choice < len(candidates)]
            if not choices:
                continue
            best = min(choices, key=lambda choice: abs(candidates[choice].estimated_capture_s - target))
            observation = candidates[best]
            if (
                abs(observation.estimated_capture_s - target) <= tolerance
                and observation.true_capture_s not in used[camera.camera_id]
            ):
                selected.append(observation)
                used[camera.camera_id].add(observation.true_capture_s)
        series.possible_observations += len(cameras)
        series.candidate_observations += len(selected)
        if len(selected) < 2:
            continue
        started = perf_counter()
        point, reprojection = triangulate_dlt(selected, cameras, target)
        compute_us = (perf_counter() - started) * 1e6
        if point is not None:
            _append(series, selected, target, max(item.arrival_s for item in selected), point, reprojection, compute_us)
    return series


def timestamp_window_dlt(
    events: Sequence[CaptureEvent],
    cameras: Sequence[CameraModel],
    duration_s: float,
    compensate_timestamps: bool,
) -> ReconstructionSeries:
    """Triangulate after every arriving detection using a recent multi-camera window."""
    window_s = 1.10 / min(camera.profile.fps for camera in cameras)
    method = "timestamp_motion_dlt_cv" if compensate_timestamps else "timestamp_window_dlt_cv"
    true_events = [(event, _true_observation(event)) for event in events if event.arrival_s < duration_s]
    series = ReconstructionSeries(method, len(true_events))
    latest: dict[int, TimedObservation] = {}
    for event, observation in true_events:
        series.possible_observations += 1
        if observation is None:
            continue
        series.candidate_observations += 1
        latest[event.camera_id] = observation
        reference = max(item.estimated_capture_s for item in latest.values())
        active = [
            item for item in latest.values()
            if reference - item.estimated_capture_s <= window_s
        ]
        if len(active) < 2:
            continue
        prior_velocity = series.reconstructions[-1].velocity_m_s if series.reconstructions else np.zeros(3)
        started = perf_counter()
        point, reprojection = triangulate_dlt(
            active, cameras, reference,
            velocity_m_s=prior_velocity,
            compensate_timestamps=compensate_timestamps,
        )
        compute_us = (perf_counter() - started) * 1e6
        if point is not None:
            _append(series, active, reference, event.arrival_s, point, reprojection, compute_us)
    return series


def hardware_synchronized_dlt(
    cameras: Sequence[CameraModel],
    trajectory: str,
    duration_s: float,
    seed: int,
    scene: SceneModel,
) -> ReconstructionSeries:
    """Ideal common-trigger capture at the slowest camera's sensor rate."""
    rng = np.random.default_rng(seed ^ 0x51AC0DED)
    common_fps = min(camera.profile.fps for camera in cameras)
    targets = np.arange(0.0, duration_s, 1.0 / common_fps)
    series = ReconstructionSeries("hardware_sync_dlt_cv", len(targets))
    for target in targets:
        observations = []
        for camera in cameras:
            series.possible_observations += 1
            profile = camera.profile
            if rng.random() < profile.frame_skip or rng.random() < 0.003:
                continue
            true_position = scene_trajectory_position(target, trajectory, scene)
            true_uv = project(camera, true_position)
            occlusion_start = 2.15 + 0.58 * camera.camera_id
            occluded = occlusion_start <= target <= occlusion_start + 0.22 + 0.03 * camera.camera_id
            diameter = apparent_marker_diameter_px(camera, true_position, scene)
            if diameter is None:
                survived_sampling = True
            else:
                probability = 1.0 / (
                    1.0 + np.exp(-scene.detection_slope_per_px * (diameter - scene.detection_midpoint_px))
                )
                survived_sampling = rng.random() < probability
            present = (
                true_uv is not None
                and not occluded
                and survived_sampling
                and rng.random() >= profile.detector_dropout
            )
            if not present:
                continue
            sigma = _centroid_sigma(camera, target, trajectory, scene)
            measured = np.round((true_uv + rng.normal(0.0, sigma, 2)) * 16.0) / 16.0
            latency = 0.00048 + rng.lognormal(np.log(0.00034), 0.42)
            if rng.random() < 0.007:
                latency += rng.uniform(0.003, 0.010)
            observations.append(TimedObservation(
                camera.camera_id, measured, target, target, target + latency,
            ))
        series.candidate_observations += len(observations)
        if len(observations) < 2:
            continue
        started = perf_counter()
        point, reprojection = triangulate_dlt(observations, cameras, target)
        compute_us = (perf_counter() - started) * 1e6
        if point is not None:
            _append(series, observations, target, max(item.arrival_s for item in observations), point, reprojection, compute_us)
    return series


def summarize_series(
    series: ReconstructionSeries,
    trajectory: str,
    scene: SceneModel,
    duration_s: float,
    evaluation_hz: float,
    warmup_s: float = 1.0,
) -> dict:
    reconstructions = sorted(series.reconstructions, key=lambda item: item.release_s)
    scored = [item for item in reconstructions if warmup_s <= item.reference_s < duration_s]
    scored_duration = duration_s - warmup_s
    reconstruction_errors = np.asarray([
        np.linalg.norm(item.position_m - scene_trajectory_position(item.reference_s, trajectory, scene)) * 1000.0
        for item in scored
    ])
    sample_times = np.arange(warmup_s, duration_s, 1.0 / evaluation_hz)
    release_times = np.asarray([item.release_s for item in reconstructions])
    current_errors = []
    ages_ms = []
    for sample in sample_times:
        index = int(np.searchsorted(release_times, sample, side="right") - 1)
        if index < 0:
            continue
        reconstruction = reconstructions[index]
        estimate = reconstruction.position_m + reconstruction.velocity_m_s * (sample - reconstruction.reference_s)
        truth = scene_trajectory_position(sample, trajectory, scene)
        current_errors.append(np.linalg.norm(estimate - truth) * 1000.0)
        ages_ms.append((sample - reconstruction.reference_s) * 1000.0)

    def summary(values: Sequence[float]) -> dict:
        array = np.asarray(values, dtype=np.float64)
        if not array.size:
            return {"rmse": None, "mean": None, "median": None, "p95": None, "max": None}
        return {
            "rmse": float(np.sqrt(np.mean(np.square(array)))),
            "mean": float(array.mean()),
            "median": float(np.median(array)),
            "p95": float(np.percentile(array, 95)),
            "max": float(array.max()),
        }

    update_times = np.asarray([item.release_s for item in scored])
    intervals_ms = np.diff(update_times) * 1000.0
    latency_ms = [(item.release_s - item.reference_s) * 1000.0 for item in scored]
    return {
        "method": series.method,
        "current_time_error_mm": summary(current_errors),
        "reconstruction_time_error_mm": summary(reconstruction_errors),
        "successful_3d_solutions_hz": len(scored) / scored_duration,
        "successful_3d_solutions": len(scored),
        "expected_opportunity_hz": series.expected_opportunities / duration_s,
        "solution_success_fraction": len(series.reconstructions) / max(1, series.expected_opportunities),
        "candidate_observation_yield": series.candidate_observations / max(1, series.possible_observations),
        "current_output_valid_fraction": len(current_errors) / max(1, len(sample_times)),
        "update_interval_ms": summary(intervals_ms),
        "state_age_ms": summary(ages_ms),
        "release_latency_ms": summary(latency_ms),
        "capture_skew_ms": summary([item.capture_skew_ms for item in scored]),
        "reprojection_rmse_px": summary([item.reprojection_rmse_px for item in scored]),
        "triangulation_compute_us": summary([item.compute_us for item in scored]),
        "evaluation_hz": evaluation_hz,
    }
