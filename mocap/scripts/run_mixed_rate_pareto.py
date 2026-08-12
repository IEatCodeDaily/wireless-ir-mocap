"""Pareto benchmark for heterogeneous resolution/cadence camera arrays."""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import SceneModel, all_four_camera_compositions, run_trial


CONDITIONS = (
    (
        "current_bright_static",
        "Current 6.4 m · 30 mm · static",
        SceneModel(name="current_30mm", effective_marker_diameter_mm=30.0),
        "static",
    ),
    (
        "current_bright_fast",
        "Current 6.4 m · 30 mm · fast",
        SceneModel(name="current_30mm", effective_marker_diameter_mm=30.0),
        "fast",
    ),
    (
        "full_6m_smooth",
        "Full 6.4 m · 20 mm · smooth",
        SceneModel(
            name="full_6m_20mm", trajectory_xy_scale=2.5,
            trajectory_z_scale=1.5, effective_marker_diameter_mm=20.0,
        ),
        "smooth",
    ),
    (
        "room_10m_bright_smooth",
        "10 m room · 30 mm · smooth",
        SceneModel(
            name="room_10m_30mm", camera_half_extent_m=5.0,
            camera_height_m=3.2, camera_target_z_m=1.2,
            trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
            trajectory_center_z_m=1.2, effective_marker_diameter_mm=30.0,
        ),
        "smooth",
    ),
    (
        "room_10m_small_fast",
        "10 m room · 15 mm · fast",
        SceneModel(
            name="room_10m_15mm", camera_half_extent_m=5.0,
            camera_height_m=3.2, camera_target_z_m=1.2,
            trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
            trajectory_center_z_m=1.2, effective_marker_diameter_mm=15.0,
        ),
        "fast",
    ),
    (
        "hall_14m_bright_smooth",
        "14 m hall · 30 mm · smooth",
        SceneModel(
            name="hall_14m_30mm", camera_half_extent_m=7.0,
            camera_height_m=4.0, camera_target_z_m=1.3,
            trajectory_xy_scale=4.0, trajectory_z_scale=2.0,
            trajectory_center_z_m=1.3, effective_marker_diameter_mm=30.0,
        ),
        "smooth",
    ),
)

MOTION_JERK = {"static": 0.5, "smooth": 100.0, "fast": 2000.0}


def summarize(values) -> dict:
    values = np.asarray(values, dtype=np.float64)
    return {
        "mean": float(np.mean(values)),
        "median": float(np.median(values)),
        "p95": float(np.percentile(values, 95)),
        "max": float(np.max(values)),
    }


def camera_counts(keys) -> dict:
    return {profile: keys.count(profile) for profile in ("720p", "480p", "240p")}


def is_mixed(keys) -> bool:
    return len(set(keys)) > 1


def mark_pareto(rows: list[dict]) -> None:
    for row in rows:
        dominated = any(
            other is not row
            and other["accepted_updates_hz"] >= row["accepted_updates_hz"]
            and other["position_error_mm"]["median"] <= row["position_error_mm"]["median"]
            and (
                other["accepted_updates_hz"] > row["accepted_updates_hz"]
                or other["position_error_mm"]["median"] < row["position_error_mm"]["median"]
            )
            for other in rows
        )
        row["pareto_optimal"] = not dominated


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/mixed_rate_pareto"))
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--seed", type=int, default=20260810)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)

    configurations = all_four_camera_compositions()
    all_rows = []
    condition_metadata = []
    for condition_index, (condition, label, scene, motion) in enumerate(CONDITIONS):
        condition_rows = []
        for config_index, (configuration, keys) in enumerate(configurations):
            spatial_scale = max(scene.trajectory_xy_scale, scene.trajectory_z_scale)
            results = [
                run_trial(
                    keys,
                    motion,
                    duration_s=args.duration,
                    evaluation_hz=args.evaluation_hz,
                    seed=(
                        args.seed + condition_index * 1_000_003
                        + config_index * 10_007 + trial * 997
                    ),
                    include_clutter=False,
                    process_jerk_sigma=MOTION_JERK[motion] * spatial_scale,
                    scene=scene,
                )
                for trial in range(args.trials)
            ]
            errors = np.concatenate([result.errors_mm for result in results])
            visible = sum(result.metrics["visible_marker_opportunities"] for result in results)
            candidates = sum(result.metrics["true_candidates"] for result in results)
            row = {
                "condition": condition,
                "condition_label": label,
                "motion": motion,
                "configuration": configuration,
                "camera_counts": camera_counts(keys),
                "mixed": is_mixed(keys),
                "nominal_capture_hz": float(sum(result.metrics["nominal_capture_hz"] for result in results) / len(results)),
                "accepted_updates_hz": float(sum(result.metrics["accepted_updates_hz"] for result in results) / len(results)),
                "candidate_yield_fraction": float(candidates / max(1, visible)),
                "position_error_mm": summarize(errors),
                "runs": len(results),
            }
            condition_rows.append(row)
            all_rows.append(row)
        mark_pareto(condition_rows)
        condition_metadata.append({
            "condition": condition,
            "label": label,
            "camera_square_m": 2.0 * scene.camera_half_extent_m,
            "effective_marker_diameter_mm": scene.effective_marker_diameter_mm,
            "motion": motion,
            "pareto_configurations": [
                row["configuration"] for row in condition_rows if row["pareto_optimal"]
            ],
        })

    report = {
        "method": {
            "trials": args.trials,
            "duration_s": args.duration,
            "evaluation_hz": args.evaluation_hz,
            "profiles": {"720p": 20, "480p": 30, "240p": 120},
            "configuration_count": len(configurations),
            "association": "established correct marker association; clutter disabled",
            "accuracy_metric": "median current-time 3-D position error",
            "frequency_metric": "accepted EKF camera observations per second",
        },
        "conditions": condition_metadata,
        "results": all_rows,
    }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")

    flat = []
    for row in all_rows:
        flat.append({
            "condition": row["condition"],
            "condition_label": row["condition_label"],
            "motion": row["motion"],
            "configuration": row["configuration"],
            "cameras_720p": row["camera_counts"]["720p"],
            "cameras_480p": row["camera_counts"]["480p"],
            "cameras_240p": row["camera_counts"]["240p"],
            "mixed": row["mixed"],
            "pareto_optimal": row["pareto_optimal"],
            "nominal_capture_hz": row["nominal_capture_hz"],
            "accepted_updates_hz": row["accepted_updates_hz"],
            "candidate_yield_fraction": row["candidate_yield_fraction"],
            "error_median_mm": row["position_error_mm"]["median"],
            "error_mean_mm": row["position_error_mm"]["mean"],
            "error_p95_mm": row["position_error_mm"]["p95"],
            "error_max_mm": row["position_error_mm"]["max"],
        })
    with (args.output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(flat[0]))
        writer.writeheader()
        writer.writerows(flat)

    print(json.dumps({
        "conditions": len(CONDITIONS),
        "configurations_per_condition": len(configurations),
        "runs": len(all_rows) * args.trials,
        "output": str(args.output),
    }, indent=2))


if __name__ == "__main__":
    main()
