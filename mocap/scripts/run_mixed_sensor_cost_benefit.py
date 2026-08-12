"""Cost-benefit simulation for mixed OV5640 and OV9281 camera arrays."""

from __future__ import annotations

import argparse
import csv
from dataclasses import replace
import json
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import PROFILES, run_trial
from scripts.run_sensor_mode_pareto import CONDITIONS, MOTION_JERK, SENSOR_FAMILIES


POLICIES = {
    "quality_upgrade": {
        "label": "OV5640 HD/60 → OV9281 1 MP/120",
        "cheap": "ov5640_hd",
        "expensive": "ov9281_1mp",
    },
    "cadence_upgrade": {
        "label": "OV5640 HD/60 → OV9281 VGA/180",
        "cheap": "ov5640_hd",
        "expensive": "ov9281_vga",
    },
}

ARRAYS = {
    "4cheap": lambda cheap, expensive: (cheap,) * 4,
    "2cheap+2expensive": lambda cheap, expensive: (cheap,) * 2 + (expensive,) * 2,
    "4expensive": lambda cheap, expensive: (expensive,) * 4,
}


def combined_profiles() -> dict:
    ov5640 = SENSOR_FAMILIES["ov5640"]["profiles"]
    ov9281 = SENSOR_FAMILIES["ov9281"]["profiles"]
    return {
        "ov5640_hd": replace(ov5640["hd"], key="ov5640_hd", label="OV5640 1280×720 @ 60 FPS"),
        "ov9281_1mp": replace(ov9281["1mp"], key="ov9281_1mp", label="OV9281 1280×800 @ 120 FPS"),
        "ov9281_vga": replace(ov9281["vga"], key="ov9281_vga", label="OV9281 640×480 @ 180 FPS"),
    }


def bootstrap_interval(values: np.ndarray, rng: np.random.Generator, repetitions: int) -> list[float]:
    indices = rng.integers(0, len(values), size=(repetitions, len(values)))
    samples = values[indices].mean(axis=1)
    return [float(np.percentile(samples, 2.5)), float(np.percentile(samples, 97.5))]


def endpoint_fraction(cheap: float, mixed: float, expensive: float) -> float | None:
    span = expensive - cheap
    if abs(span) < 1e-12:
        return None
    return float((mixed - cheap) / span)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/mixed_sensor_cost_benefit"))
    parser.add_argument("--trials", type=int, default=12)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--bootstrap", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20260807)
    parser.add_argument("--cost-ratios", type=float, nargs="+", default=[1.5, 2.0, 3.0, 4.0, 5.0])
    parser.add_argument("--reuse-trials", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)

    profiles = combined_profiles()
    originals = dict(PROFILES)
    trial_path = args.output / "per_trial.json"
    if args.reuse_trials:
        trial_rows = json.loads(trial_path.read_text(encoding="utf-8"))
    else:
        trial_rows = []
        try:
            PROFILES.clear()
            PROFILES.update(profiles)
            for policy_index, (policy_key, policy) in enumerate(POLICIES.items()):
                print(f"policy {policy_index + 1}/{len(POLICIES)}: {policy_key}", flush=True)
                for condition_index, (condition, condition_label, scene, motion) in enumerate(CONDITIONS):
                    print(f"  condition {condition_index + 1}/{len(CONDITIONS)}: {condition}", flush=True)
                    spatial_scale = max(scene.trajectory_xy_scale, scene.trajectory_z_scale)
                    for array_name, builder in ARRAYS.items():
                        keys = builder(policy["cheap"], policy["expensive"])
                        for trial in range(args.trials):
                            seed = args.seed + policy_index * 10_000_019 + condition_index * 1_000_003 + trial * 997
                            result = run_trial(
                                keys,
                                motion,
                                duration_s=args.duration,
                                evaluation_hz=args.evaluation_hz,
                                seed=seed,
                                include_clutter=False,
                                process_jerk_sigma=MOTION_JERK[motion] * spatial_scale,
                                scene=scene,
                            )
                            accepted = result.accepted_update_times_s
                            bounded_count = int(((accepted >= 1.0) & (accepted < args.duration)).sum())
                            trial_rows.append({
                                "policy": policy_key,
                                "policy_label": policy["label"],
                                "condition": condition,
                                "condition_label": condition_label,
                                "array": array_name,
                                "trial": trial,
                                "seed": seed,
                                "nominal_camera_observations_hz": float(result.metrics["nominal_capture_hz"]),
                                "accepted_camera_observations_hz": bounded_count / (args.duration - 1.0),
                                "candidate_yield_fraction": float(result.metrics["candidate_yield_fraction"]),
                                "median_position_error_mm": float(np.median(result.errors_mm)),
                                "p95_position_error_mm": float(np.percentile(result.errors_mm, 95)),
                                "median_correction_interval_ms": float(result.metrics["update_interval_ms"]["median"]),
                            })
        finally:
            PROFILES.clear()
            PROFILES.update(originals)

    rng = np.random.default_rng(args.seed ^ 0xC057BEEF)
    reports = []
    summary_rows = []
    for policy_key, policy in POLICIES.items():
        for condition, condition_label, _, _ in CONDITIONS:
            rows = []
            for array_name in ARRAYS:
                selected = [
                    row for row in trial_rows
                    if row["policy"] == policy_key and row["condition"] == condition and row["array"] == array_name
                ]
                rates = np.asarray([row["accepted_camera_observations_hz"] for row in selected])
                errors = np.asarray([row["median_position_error_mm"] for row in selected])
                yields = np.asarray([row["candidate_yield_fraction"] for row in selected])
                row = {
                    "array": array_name,
                    "accepted_camera_observations_mean_hz": float(rates.mean()),
                    "accepted_camera_observations_ci95_hz": bootstrap_interval(rates, rng, args.bootstrap),
                    "median_position_error_mean_mm": float(errors.mean()),
                    "median_position_error_ci95_mm": bootstrap_interval(errors, rng, args.bootstrap),
                    "candidate_yield_mean_fraction": float(yields.mean()),
                    "trials": len(selected),
                }
                rows.append(row)
                summary_rows.append({"policy": policy_key, "condition": condition, **row})

            by_array = {row["array"]: row for row in rows}
            cheap = by_array["4cheap"]
            mixed = by_array["2cheap+2expensive"]
            expensive = by_array["4expensive"]
            rate_fraction = endpoint_fraction(
                cheap["accepted_camera_observations_mean_hz"],
                mixed["accepted_camera_observations_mean_hz"],
                expensive["accepted_camera_observations_mean_hz"],
            )
            error_fraction = endpoint_fraction(
                cheap["median_position_error_mean_mm"],
                mixed["median_position_error_mean_mm"],
                expensive["median_position_error_mean_mm"],
            )
            fractions_are_between_endpoints = (
                rate_fraction is not None
                and error_fraction is not None
                and 0.0 <= rate_fraction <= 1.0
                and 0.0 <= error_fraction <= 1.0
            )
            balanced_fraction = (
                float(np.mean([rate_fraction, error_fraction]))
                if fractions_are_between_endpoints else None
            )

            cost_sensitivity = {}
            for ratio in args.cost_ratios:
                costs = {
                    "4cheap": 4.0,
                    "2cheap+2expensive": 2.0 + 2.0 * ratio,
                    "4expensive": 4.0 * ratio,
                }
                cost_sensitivity[f"{ratio:g}x"] = {
                    name: {
                        "cost_in_cheap_camera_units": costs[name],
                        "accepted_observations_per_cost_unit": by_array[name]["accepted_camera_observations_mean_hz"] / costs[name],
                        "inverse_error_variance_per_cost_unit": 1.0 / (
                            costs[name] * by_array[name]["median_position_error_mean_mm"] ** 2
                        ),
                    }
                    for name in ARRAYS
                }

            reports.append({
                "policy": policy_key,
                "policy_label": policy["label"],
                "condition": condition,
                "condition_label": condition_label,
                "arrays": rows,
                "mixed_endpoint_capture": {
                    "rate_fraction": rate_fraction,
                    "error_fraction": error_fraction,
                    "balanced_fraction": balanced_fraction,
                    "upgrade_premium_fraction": 0.5,
                    "balanced_benefit_per_upgrade_premium": (
                        balanced_fraction / 0.5 if balanced_fraction is not None else None
                    ),
                },
                "cost_sensitivity": cost_sensitivity,
            })

    report = {
        "hardware_basis": {
            "profiles": {key: profile.label for key, profile in profiles.items()},
            "ov5640_shutter": "rolling; row-readout distortion not simulated",
            "ov9281_shutter": "global",
            "scope": "manufacturer sensor-output modes; not ESP32-S3 end-to-end throughput",
        },
        "cost_model": {
            "cheap_camera_unit": 1.0,
            "expensive_to_cheap_ratios": args.cost_ratios,
            "mixed_upgrade_premium_fraction": 0.5,
            "note": "Cost ratios are sensitivity inputs because interface-equivalent retail modules were not identified.",
        },
        "method": {
            "trials_per_array_condition": args.trials,
            "duration_s": args.duration,
            "scored_duration_s": args.duration - 1.0,
            "evaluation_hz": args.evaluation_hz,
            "bootstrap_repetitions": args.bootstrap,
            "association": "established correct marker association; clutter disabled",
            "frequency_metric": "bounded accepted single-camera EKF corrections per second",
        },
        "comparisons": reports,
    }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    (args.output / "per_trial.json").write_text(json.dumps(trial_rows, indent=2), encoding="utf-8")
    with (args.output / "per_trial.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(trial_rows[0]))
        writer.writeheader()
        writer.writerows(trial_rows)
    with (args.output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(summary_rows[0]))
        writer.writeheader()
        writer.writerows(summary_rows)
    print(json.dumps({"output": str(args.output), "simulation_runs": len(trial_rows)}, indent=2), flush=True)


if __name__ == "__main__":
    main()
