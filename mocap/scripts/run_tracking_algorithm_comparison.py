"""Matched benchmark of asynchronous EKF and synchronized triangulation trackers."""

from __future__ import annotations

import argparse
import csv
import json
import sys
from pathlib import Path
from time import perf_counter

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from irtracking.algorithm_benchmark import (
    hardware_synchronized_dlt,
    kalman_filter_series,
    software_synchronized_dlt,
    summarize_series,
    timestamp_window_dlt,
)
from irtracking.multirate_fusion import PROFILES, generate_events, make_cameras, run_trial
from scripts.run_mixed_sensor_cost_benefit import combined_profiles
from scripts.run_sensor_mode_pareto import CONDITIONS, MOTION_JERK


CONFIGURATIONS = {
    "4xov5640_hd60": ("ov5640_hd",) * 4,
    "2xov5640_hd60+2xov9281_1mp120": ("ov5640_hd",) * 2 + ("ov9281_1mp",) * 2,
    "4xov9281_1mp120": ("ov9281_1mp",) * 4,
    "2xov5640_hd60+2xov9281_vga180": ("ov5640_hd",) * 2 + ("ov9281_vga",) * 2,
    "4xov9281_vga180": ("ov9281_vga",) * 4,
}

METHODS = (
    "async_delayed_measurement_ekf",
    "hardware_sync_dlt_kf",
    "hardware_sync_dlt_cv",
    "software_sync_dlt_kf",
    "software_sync_dlt_cv",
    "timestamp_window_dlt_cv",
    "timestamp_motion_dlt_cv",
)


def _numeric_summary(values: np.ndarray) -> dict:
    values = np.asarray(values, dtype=np.float64)
    values = values[np.isfinite(values)]
    if not values.size:
        return {"rmse": None, "mean": None, "median": None, "p95": None, "max": None}
    return {
        "rmse": float(np.sqrt(np.mean(np.square(values)))),
        "mean": float(values.mean()),
        "median": float(np.median(values)),
        "p95": float(np.percentile(values, 95)),
        "max": float(values.max()),
    }


def async_metrics(result, duration_s: float, warmup_s: float, wall_clock_ms: float) -> dict:
    accepted = result.accepted_update_times_s
    bounded = accepted[(accepted >= warmup_s) & (accepted < duration_s)]
    intervals = np.diff(bounded) * 1000.0
    errors = np.asarray(result.errors_mm)
    return {
        "method": "async_delayed_measurement_ekf",
        "current_time_error_mm": _numeric_summary(errors),
        "reconstruction_time_error_mm": _numeric_summary(np.asarray([])),
        "successful_3d_solutions_hz": None,
        "successful_3d_solutions": None,
        "state_corrections_hz": len(bounded) / (duration_s - warmup_s),
        "expected_opportunity_hz": result.metrics["nominal_capture_hz"],
        "solution_success_fraction": None,
        "candidate_observation_yield": result.metrics["candidate_yield_fraction"],
        "current_output_valid_fraction": 1.0,
        "update_interval_ms": _numeric_summary(intervals),
        "state_age_ms": _numeric_summary(np.asarray([])),
        "release_latency_ms": {
            **result.metrics["network_latency_ms"],
            "rmse": None,
        },
        "capture_skew_ms": _numeric_summary(np.asarray([])),
        "reprojection_rmse_px": _numeric_summary(np.asarray([])),
        "triangulation_compute_us": _numeric_summary(np.asarray([])),
        "tracker_compute_per_packet_us": result.metrics["tracker_compute_per_packet_us"],
        "tracker_compute_per_correction_us": result.metrics["tracker_compute_per_accepted_update_us"],
        "wall_clock_ms": wall_clock_ms,
    }


def flatten_metrics(context: dict, metrics: dict) -> dict:
    def value(group: str, key: str):
        item = metrics.get(group, {})
        return item.get(key) if isinstance(item, dict) else None

    return {
        **context,
        "method": metrics["method"],
        "current_rmse_mm": value("current_time_error_mm", "rmse"),
        "current_mean_mm": value("current_time_error_mm", "mean"),
        "current_median_mm": value("current_time_error_mm", "median"),
        "current_p95_mm": value("current_time_error_mm", "p95"),
        "current_max_mm": value("current_time_error_mm", "max"),
        "reconstruction_rmse_mm": value("reconstruction_time_error_mm", "rmse"),
        "reconstruction_median_mm": value("reconstruction_time_error_mm", "median"),
        "successful_3d_solutions_hz": metrics.get("successful_3d_solutions_hz"),
        "state_corrections_hz": metrics.get("state_corrections_hz", metrics.get("successful_3d_solutions_hz")),
        "expected_opportunity_hz": metrics.get("expected_opportunity_hz"),
        "solution_success_fraction": metrics.get("solution_success_fraction"),
        "candidate_observation_yield": metrics.get("candidate_observation_yield"),
        "current_output_valid_fraction": metrics.get("current_output_valid_fraction"),
        "update_interval_median_ms": value("update_interval_ms", "median"),
        "update_interval_p95_ms": value("update_interval_ms", "p95"),
        "state_age_median_ms": value("state_age_ms", "median"),
        "state_age_p95_ms": value("state_age_ms", "p95"),
        "release_latency_median_ms": value("release_latency_ms", "median"),
        "release_latency_p95_ms": value("release_latency_ms", "p95"),
        "capture_skew_median_ms": value("capture_skew_ms", "median"),
        "capture_skew_p95_ms": value("capture_skew_ms", "p95"),
        "reprojection_rmse_median_px": value("reprojection_rmse_px", "median"),
        "triangulation_compute_median_us": value("triangulation_compute_us", "median"),
        "triangulation_compute_p95_us": value("triangulation_compute_us", "p95"),
        "tracker_compute_per_packet_us": metrics.get("tracker_compute_per_packet_us"),
        "tracker_compute_per_correction_us": metrics.get("tracker_compute_per_correction_us"),
        "wall_clock_ms": metrics.get("wall_clock_ms"),
    }


def bootstrap_mean_interval(values: list[float], rng: np.random.Generator, repetitions: int) -> list[float] | None:
    array = np.asarray([value for value in values if value is not None and np.isfinite(value)])
    if not array.size:
        return None
    indices = rng.integers(0, len(array), size=(repetitions, len(array)))
    samples = array[indices].mean(axis=1)
    return [float(np.percentile(samples, 2.5)), float(np.percentile(samples, 97.5))]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/tracking_algorithm_comparison"))
    parser.add_argument("--trials", type=int, default=8)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--bootstrap", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20260809)
    parser.add_argument("--conditions", nargs="+", choices=[item[0] for item in CONDITIONS])
    parser.add_argument("--configurations", nargs="+", choices=list(CONFIGURATIONS))
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    warmup_s = 1.0
    profiles = combined_profiles()
    selected_conditions = [item for item in CONDITIONS if args.conditions is None or item[0] in args.conditions]
    selected_configurations = {
        key: value for key, value in CONFIGURATIONS.items()
        if args.configurations is None or key in args.configurations
    }
    originals = dict(PROFILES)
    checkpoint_path = args.output / "checkpoint.jsonl"
    if args.resume and checkpoint_path.exists():
        trial_rows = [json.loads(line) for line in checkpoint_path.read_text(encoding="utf-8").splitlines() if line]
    else:
        trial_rows = []
        checkpoint_path.write_text("", encoding="utf-8")
    checkpoint_methods = {}
    for row in trial_rows:
        key = (row["condition"], row["configuration"], row["trial"])
        checkpoint_methods.setdefault(key, set()).add(row["method"])
    completed_trials = {
        key for key, methods in checkpoint_methods.items()
        if methods == set(METHODS)
    }
    # A process interruption during the seven-row append can leave a partial
    # trial. Discard it so resume recomputes the whole matched trial.
    trial_rows = [
        row for row in trial_rows
        if (row["condition"], row["configuration"], row["trial"]) in completed_trials
    ]
    if args.resume:
        with checkpoint_path.open("w", encoding="utf-8") as checkpoint:
            for row in trial_rows:
                checkpoint.write(json.dumps(row) + "\n")

    try:
        PROFILES.clear()
        PROFILES.update(profiles)
        for condition_index, (condition, condition_label, scene, motion) in enumerate(selected_conditions):
            print(f"condition {condition_index + 1}/{len(selected_conditions)}: {condition}", flush=True)
            spatial_scale = max(scene.trajectory_xy_scale, scene.trajectory_z_scale)
            for configuration_index, (configuration, keys) in enumerate(selected_configurations.items()):
                print(f"  configuration {configuration_index + 1}/{len(selected_configurations)}: {configuration}", flush=True)
                for trial in range(args.trials):
                    if (condition, configuration, trial) in completed_trials:
                        continue
                    seed = args.seed + condition_index * 10_000_019 + configuration_index * 1_000_003 + trial * 997
                    cameras = make_cameras(keys, scene)
                    events, _ = generate_events(cameras, motion, args.duration, seed, include_clutter=False, scene=scene)
                    context = {
                        "condition": condition,
                        "condition_label": condition_label,
                        "motion": motion,
                        "configuration": configuration,
                        "trial": trial,
                        "seed": seed,
                        "minimum_camera_fps": min(PROFILES[key].fps for key in keys),
                        "summed_camera_fps": sum(PROFILES[key].fps for key in keys),
                    }

                    started = perf_counter()
                    async_result = run_trial(
                        keys, motion, duration_s=args.duration, evaluation_hz=args.evaluation_hz,
                        seed=seed, include_clutter=False,
                        process_jerk_sigma=MOTION_JERK[motion] * spatial_scale, scene=scene,
                    )
                    wall_clock_ms = (perf_counter() - started) * 1000.0
                    new_rows = [flatten_metrics(
                        context, async_metrics(async_result, args.duration, warmup_s, wall_clock_ms),
                    )]

                    hardware_sync = hardware_synchronized_dlt(cameras, motion, args.duration, seed, scene)
                    software_sync = software_synchronized_dlt(events, cameras, args.duration)
                    # The simulated fast path reaches roughly 78 m/s² peak
                    # acceleration; keep the synchronized filter responsive
                    # enough that the comparison is not dominated by filter lag.
                    acceleration_sigma = max(0.01, MOTION_JERK[motion] * spatial_scale / 20.0)
                    baseline_series = [
                        kalman_filter_series(
                            hardware_sync, "hardware_sync_dlt_kf", acceleration_sigma,
                        ),
                        hardware_sync,
                        kalman_filter_series(
                            software_sync, "software_sync_dlt_kf", acceleration_sigma,
                        ),
                        software_sync,
                        timestamp_window_dlt(events, cameras, args.duration, compensate_timestamps=False),
                        timestamp_window_dlt(events, cameras, args.duration, compensate_timestamps=True),
                    ]
                    for series in baseline_series:
                        started = perf_counter()
                        metrics = summarize_series(
                            series, motion, scene, args.duration, args.evaluation_hz, warmup_s,
                        )
                        metrics["state_corrections_hz"] = metrics["successful_3d_solutions_hz"]
                        metrics["wall_clock_ms"] = (perf_counter() - started) * 1000.0
                        new_rows.append(flatten_metrics(context, metrics))
                    trial_rows.extend(new_rows)
                    with checkpoint_path.open("a", encoding="utf-8") as checkpoint:
                        for row in new_rows:
                            checkpoint.write(json.dumps(row) + "\n")
    finally:
        PROFILES.clear()
        PROFILES.update(originals)

    numeric_fields = [
        key for key in trial_rows[0]
        if key not in {"condition", "condition_label", "motion", "configuration", "trial", "seed", "method"}
    ]
    rng = np.random.default_rng(args.seed ^ 0xB00757A9)
    summaries = []
    comparisons = []
    for condition, condition_label, _, _ in selected_conditions:
        for configuration in selected_configurations:
            grouped = {}
            for method in METHODS:
                selected = [
                    row for row in trial_rows
                    if row["condition"] == condition and row["configuration"] == configuration and row["method"] == method
                ]
                summary = {
                    "condition": condition,
                    "condition_label": condition_label,
                    "configuration": configuration,
                    "method": method,
                    "trials": len(selected),
                }
                for field in numeric_fields:
                    values = [row[field] for row in selected if row[field] is not None]
                    summary[field] = float(np.mean(values)) if values else None
                    summary[f"{field}_ci95"] = bootstrap_mean_interval(values, rng, args.bootstrap)
                summaries.append(summary)
                grouped[method] = summary

            async_row = grouped["async_delayed_measurement_ekf"]
            sync_row = grouped["hardware_sync_dlt_kf"]
            async_rmse = async_row["current_rmse_mm"]
            sync_rmse = sync_row["current_rmse_mm"]
            async_hz = async_row["state_corrections_hz"]
            sync_hz = sync_row["state_corrections_hz"]
            comparisons.append({
                "condition": condition,
                "condition_label": condition_label,
                "configuration": configuration,
                "async_vs_hardware_sync": {
                    "current_rmse_reduction_pct": (
                        100.0 * (1.0 - async_rmse / sync_rmse)
                        if async_rmse is not None and sync_rmse not in (None, 0.0)
                        else None
                    ),
                    "correction_rate_ratio": (
                        async_hz / sync_hz
                        if async_hz is not None and sync_hz not in (None, 0.0)
                        else None
                    ),
                    "sync_3d_solution_hz": sync_row["successful_3d_solutions_hz"],
                    "async_camera_correction_hz": async_hz,
                },
            })

    report = {
        "methodology": {
            "trials_per_method_configuration_condition": args.trials,
            "duration_s": args.duration,
            "warmup_s": warmup_s,
            "evaluation_hz": args.evaluation_hz,
            "bootstrap_repetitions": args.bootstrap,
            "association": "correct established marker association; clutter disabled",
            "current_time_metric": f"all methods queried on the same {args.evaluation_hz:g} Hz host timeline using causal state estimates",
            "sync_baseline": "common hardware trigger at slowest camera FPS, calibrated multi-view DLT, causal 3-D constant-velocity Kalman filter",
            "software_sync_baseline": "nearest estimated capture to common frame bins at slowest camera FPS",
            "timestamp_window_baselines": "DLT after each arriving detection using recent distinct-camera observations, with and without constant-velocity timestamp compensation",
            "compute_timing": "Python microbenchmark only; excludes embedded detection, radio transport, and production scheduling",
        },
        "profiles": {key: profile.label for key, profile in profiles.items()},
        "configurations": {key: list(value) for key, value in selected_configurations.items()},
        "summaries": summaries,
        "primary_comparisons": comparisons,
    }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    (args.output / "per_trial.json").write_text(json.dumps(trial_rows, indent=2), encoding="utf-8")
    with (args.output / "per_trial.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(trial_rows[0]))
        writer.writeheader()
        writer.writerows(trial_rows)
    with (args.output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(summaries[0]))
        writer.writeheader()
        writer.writerows(summaries)
    print(json.dumps({
        "output": str(args.output),
        "simulation_trials": len(trial_rows) // len(METHODS),
        "method_rows": len(trial_rows),
        "summary_rows": len(summaries),
    }, indent=2), flush=True)


if __name__ == "__main__":
    main()
