"""Run the four-camera mixed-resolution asynchronous fusion experiment."""

from __future__ import annotations

import argparse
import csv
import json
from collections import Counter, defaultdict
from pathlib import Path

import cv2
import numpy as np

from irtracking.multirate_fusion import (
    PROFILES,
    TRAJECTORIES,
    all_four_camera_compositions,
    generate_events,
    make_cameras,
    run_trial,
    trajectory_position,
)


def _summary(values) -> dict:
    array = np.asarray(values, dtype=np.float64)
    return {
        "min": float(array.min()),
        "mean": float(array.mean()),
        "median": float(np.median(array)),
        "p95": float(np.percentile(array, 95)),
        "max": float(array.max()),
    }


def _flatten_trial(config_name: str, trial: int, metrics: dict) -> dict:
    error = metrics["position_error_mm"]
    intervals = metrics["update_interval_ms"]
    return {
        "configuration": config_name,
        "trajectory": metrics["trajectory"],
        "trial": trial,
        "nominal_capture_hz": metrics["nominal_capture_hz"],
        "packet_arrival_hz": metrics["packet_arrival_hz"],
        "accepted_updates_hz": metrics["accepted_updates_hz"],
        "error_min_mm": error["min"],
        "error_mean_mm": error["mean"],
        "error_median_mm": error["median"],
        "error_p95_mm": error["p95"],
        "error_max_mm": error["max"],
        "update_interval_median_ms": intervals["median"],
        "update_interval_p95_ms": intervals["p95"],
        "update_interval_max_ms": intervals["max"],
        "true_candidate_acceptance": metrics["true_candidate_acceptance"],
        "false_candidate_rejection": metrics["false_candidate_rejection"],
        "false_accepts_per_minute": metrics["false_accepts_per_minute"],
        "network_latency_median_ms": metrics["network_latency_ms"]["median"],
        "network_latency_p95_ms": metrics["network_latency_ms"]["p95"],
        "network_latency_max_ms": metrics["network_latency_ms"]["max"],
        "timestamp_error_median_us": metrics["timestamp_error_us"]["median"],
        "timestamp_error_p95_us": metrics["timestamp_error_us"]["p95"],
        "timestamp_error_max_us": metrics["timestamp_error_us"]["max"],
        "network_drop_fraction": metrics["network_drop_fraction"],
        "frame_skip_fraction": metrics["frame_skip_fraction"],
        "false_candidates": metrics["false_candidates"],
        "false_accepted": metrics["false_accepted"],
    }


def run_experiment(output: Path, trials: int, duration_s: float, evaluation_hz: float, seed: int) -> dict:
    configurations = all_four_camera_compositions()
    aggregate = defaultdict(lambda: {
        "errors": [],
        "intervals": [],
        "trial_metrics": [],
        "true_candidates": 0,
        "true_accepted": 0,
        "false_candidates": 0,
        "false_accepted": 0,
        "accepted_by_profile": Counter(),
    })
    trial_rows = []
    total_runs = len(configurations) * len(TRAJECTORIES) * trials
    completed = 0
    for config_index, (config_name, base_keys) in enumerate(configurations):
        for trajectory_index, trajectory in enumerate(TRAJECTORIES):
            for trial in range(trials):
                trial_seed = seed + 100_003 * config_index + 10_007 * trajectory_index + 997 * trial
                placement_rng = np.random.default_rng(trial_seed ^ 0xA55A5AA5)
                keys = tuple(np.asarray(base_keys)[placement_rng.permutation(4)].tolist())
                result = run_trial(
                    keys,
                    trajectory,
                    duration_s=duration_s,
                    evaluation_hz=evaluation_hz,
                    seed=trial_seed,
                    # Isolate resolution/cadence fusion from the separate
                    # clutter-association failure mode measured below.
                    include_clutter=False,
                )
                bucket = aggregate[config_name]
                bucket["errors"].append(result.errors_mm)
                if result.update_intervals_ms.size:
                    bucket["intervals"].append(result.update_intervals_ms)
                bucket["trial_metrics"].append(result.metrics)
                bucket["true_candidates"] += result.metrics["true_candidates"]
                bucket["true_accepted"] += result.metrics["true_accepted"]
                bucket["false_candidates"] += result.metrics["false_candidates"]
                bucket["false_accepted"] += result.metrics["false_accepted"]
                bucket["accepted_by_profile"].update(result.metrics["accepted_by_profile"])
                trial_rows.append(_flatten_trial(config_name, trial, result.metrics))
                completed += 1
                if completed % max(1, total_runs // 10) == 0:
                    print(f"completed {completed}/{total_runs}", flush=True)

    summaries = []
    for config_name, keys in configurations:
        bucket = aggregate[config_name]
        metrics = bucket["trial_metrics"]
        errors = np.concatenate(bucket["errors"])
        intervals = np.concatenate(bucket["intervals"]) if bucket["intervals"] else np.empty(0)
        counts = Counter(keys)
        false_candidates = bucket["false_candidates"]
        total_simulated_minutes = trials * len(TRAJECTORIES) * duration_s / 60.0
        summaries.append({
            "configuration": config_name,
            "camera_counts": {key: counts[key] for key in ("720p", "480p", "240p")},
            "nominal_capture_hz": float(sum(PROFILES[key].fps for key in keys)),
            "position_error_mm": _summary(errors),
            "accepted_updates_hz": float(np.mean([item["accepted_updates_hz"] for item in metrics])),
            "packet_arrival_hz": float(np.mean([item["packet_arrival_hz"] for item in metrics])),
            "update_interval_ms": _summary(intervals),
            "true_candidate_acceptance": float(bucket["true_accepted"] / max(1, bucket["true_candidates"])),
            "false_candidate_rejection": (
                float((false_candidates - bucket["false_accepted"]) / false_candidates)
                if false_candidates else None
            ),
            "false_candidates": int(false_candidates),
            "false_accepted": int(bucket["false_accepted"]),
            "false_accepts_per_minute": float(bucket["false_accepted"] / max(1e-9, total_simulated_minutes)),
            "network_latency_ms": {
                key: float(np.mean([item["network_latency_ms"][key] for item in metrics]))
                for key in ("median", "p95", "max")
            },
            "timestamp_error_us": {
                key: float(np.mean([item["timestamp_error_us"][key] for item in metrics]))
                for key in ("median", "p95", "max")
            },
            "network_drop_fraction": float(np.mean([item["network_drop_fraction"] for item in metrics])),
            "frame_skip_fraction": float(np.mean([item["frame_skip_fraction"] for item in metrics])),
            "accepted_updates_by_profile": dict(bucket["accepted_by_profile"]),
        })

    summaries.sort(key=lambda item: item["accepted_updates_hz"])
    report = {
        "assumptions": {
            "camera_count": 4,
            "profiles": {key: profile.__dict__ for key, profile in PROFILES.items()},
            "configuration_count": len(configurations),
            "trajectories": list(TRAJECTORIES),
            "trials_per_trajectory": trials,
            "duration_s_per_trial": duration_s,
            "evaluation_hz": evaluation_hz,
            "centroid_quantization_px": 1 / 16,
            "horizontal_fov_deg": 66.0,
            "node_clock_offset_range_ms": [-10.0, 10.0],
            "node_clock_drift_range_ppm": [-25.0, 25.0],
            "clock_model_offset_residual_sigma_us": 120.0,
            "clock_model_drift_residual_sigma_ppm": 1.5,
            "network_baseline": "Wi-Fi UDP, approximately 0.8 ms median with rare 3-10 ms tails",
            "estimator": "arrival-order delayed-measurement constant-velocity EKF with angularly normalized reprojection gating",
            "clutter": "resolution-scaled uniform glints plus occasional 3-22 px near-marker reflections",
            "primary_comparison_association": "established marker identity; clutter disabled to isolate resolution and cadence",
        },
        "summary": summaries,
    }
    output.mkdir(parents=True, exist_ok=True)
    (output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    with (output / "trial_metrics.csv").open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(trial_rows[0]))
        writer.writeheader()
        writer.writerows(trial_rows)
    summary_rows = []
    for item in summaries:
        summary_rows.append({
            "configuration": item["configuration"],
            "cameras_720p": item["camera_counts"]["720p"],
            "cameras_480p": item["camera_counts"]["480p"],
            "cameras_240p": item["camera_counts"]["240p"],
            "nominal_capture_hz": item["nominal_capture_hz"],
            "accepted_updates_hz": item["accepted_updates_hz"],
            "error_min_mm": item["position_error_mm"]["min"],
            "error_mean_mm": item["position_error_mm"]["mean"],
            "error_median_mm": item["position_error_mm"]["median"],
            "error_p95_mm": item["position_error_mm"]["p95"],
            "error_max_mm": item["position_error_mm"]["max"],
            "update_interval_median_ms": item["update_interval_ms"]["median"],
            "update_interval_p95_ms": item["update_interval_ms"]["p95"],
            "update_interval_max_ms": item["update_interval_ms"]["max"],
            "true_candidate_acceptance": item["true_candidate_acceptance"],
            "false_candidate_rejection": item["false_candidate_rejection"],
            "false_accepts_per_minute": item["false_accepts_per_minute"],
            "network_latency_median_ms": item["network_latency_ms"]["median"],
            "network_latency_p95_ms": item["network_latency_ms"]["p95"],
            "timestamp_error_p95_us": item["timestamp_error_us"]["p95"],
        })
    with (output / "summary.csv").open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(summary_rows[0]))
        writer.writeheader()
        writer.writerows(summary_rows)
    return report


def run_clutter_stress(output: Path, trials: int, duration_s: float, seed: int) -> dict:
    selected = {
        "4x720p": ("720p",) * 4,
        "2x720p+2x240p": ("720p", "720p", "240p", "240p"),
        "4x240p": ("240p",) * 4,
    }
    report = {}
    for config_index, (name, keys) in enumerate(selected.items()):
        results = []
        for trajectory_index, trajectory in enumerate(TRAJECTORIES):
            for trial in range(trials):
                trial_seed = seed + 700_001 + config_index * 100_003 + trajectory_index * 10_007 + trial * 997
                result = run_trial(keys, trajectory, duration_s=duration_s, evaluation_hz=250.0, seed=trial_seed, include_clutter=True)
                results.append(result.metrics)
        false_candidates = sum(item["false_candidates"] for item in results)
        false_accepted = sum(item["false_accepted"] for item in results)
        lost_trials = sum(item["position_error_mm"]["max"] > 500.0 for item in results)
        report[name] = {
            "runs": len(results),
            "false_candidates": false_candidates,
            "false_accepted": false_accepted,
            "false_candidate_rejection": (false_candidates - false_accepted) / max(1, false_candidates),
            "track_loss_runs": lost_trials,
            "track_loss_fraction": lost_trials / len(results),
            "median_of_run_median_error_mm": float(np.median([item["position_error_mm"]["median"] for item in results])),
            "maximum_error_mm": float(max(item["position_error_mm"]["max"] for item in results)),
        }
    (output / "clutter_stress.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    return report


def _draw_native_point(panel: np.ndarray, event, camera) -> None:
    height, width = panel.shape[:2]
    scale = min(width / camera.profile.width, height / camera.profile.height)
    content_w = camera.profile.width * scale
    content_h = camera.profile.height * scale
    offset = np.array([(width - content_w) / 2.0, (height - content_h) / 2.0])
    x0, y0 = np.round(offset).astype(int)
    x1, y1 = np.round(offset + [content_w, content_h]).astype(int)
    cv2.rectangle(panel, (x0, y0), (x1 - 1, y1 - 1), (32, 32, 32), 1)
    for candidate in event.candidates:
        xy = np.round(offset + candidate.uv * scale).astype(int)
        color = (245, 245, 245) if candidate.is_true else (105, 105, 105)
        radius = 5 if candidate.is_true else 2
        cv2.circle(panel, tuple(xy), radius, color, -1, cv2.LINE_AA)


def generate_async_mosaic(output: Path, seed: int) -> None:
    keys = ("720p", "720p", "240p", "240p")
    cameras = make_cameras(keys)
    events, _ = generate_events(cameras, "fast", 3.0, seed, include_clutter=True)
    events_by_camera = {camera_id: [] for camera_id in range(4)}
    for event in events:
        events_by_camera[event.camera_id].append(event)
    panel_w, panel_h = 480, 270
    writer = cv2.VideoWriter(
        str(output / "async_2x720p_2x240p_camera_mosaic.mp4"),
        cv2.VideoWriter_fourcc(*"mp4v"),
        60.0,
        (panel_w * 2, panel_h * 2),
    )
    if not writer.isOpened():
        raise RuntimeError("Could not create asynchronous camera mosaic")
    cursors = [0, 0, 0, 0]
    latest = [None, None, None, None]
    for frame_index in range(180):
        display_time = frame_index / 60.0
        mosaic = np.zeros((panel_h * 2, panel_w * 2, 3), dtype=np.uint8)
        for camera_id, camera in enumerate(cameras):
            stream = events_by_camera[camera_id]
            while cursors[camera_id] < len(stream) and stream[cursors[camera_id]].arrival_s <= display_time:
                latest[camera_id] = stream[cursors[camera_id]]
                cursors[camera_id] += 1
            row, column = divmod(camera_id, 2)
            panel = mosaic[row * panel_h:(row + 1) * panel_h, column * panel_w:(column + 1) * panel_w]
            event = latest[camera_id]
            if event is not None:
                _draw_native_point(panel, event, camera)
                age_ms = max(0.0, display_time - event.true_capture_s) * 1000.0
                detail = f"seq {event.sequence:04d}  age {age_ms:5.1f} ms"
            else:
                detail = "waiting for first UDP packet"
            cv2.rectangle(panel, (0, 0), (panel_w, 46), (0, 0, 0), -1)
            cv2.putText(panel, f"Camera {camera_id + 1}  {camera.profile.label}", (8, 18), cv2.FONT_HERSHEY_SIMPLEX, 0.48, (255, 255, 255), 1, cv2.LINE_AA)
            cv2.putText(panel, detail, (8, 38), cv2.FONT_HERSHEY_SIMPLEX, 0.42, (190, 190, 190), 1, cv2.LINE_AA)
        writer.write(mosaic)
    writer.release()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/multirate_fusion"))
    parser.add_argument("--trials", type=int, default=8)
    parser.add_argument("--duration", type=float, default=8.0)
    parser.add_argument("--evaluation-hz", type=float, default=500.0)
    parser.add_argument("--seed", type=int, default=20260807)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    report = run_experiment(args.output, args.trials, args.duration, args.evaluation_hz, args.seed)
    clutter_report = run_clutter_stress(args.output, args.trials, args.duration, args.seed)
    generate_async_mosaic(args.output, args.seed + 77)
    print(json.dumps({"summary": report["summary"], "clutter_stress": clutter_report}, indent=2))


if __name__ == "__main__":
    main()
