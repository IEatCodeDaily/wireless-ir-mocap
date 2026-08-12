"""Pareto sweeps using published camera-sensor mode tables.

The frame rates in this experiment are sensor output capabilities. They are not
claims about ESP32-S3 capture, centroid-processing, or network throughput.
"""

from __future__ import annotations

import argparse
import csv
from dataclasses import asdict
from itertools import combinations_with_replacement
import json
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import (
    PROFILES,
    ResolutionProfile,
    SceneModel,
    run_trial,
)


CONDITIONS = (
    ("current_bright_static", "Current 6.4 m · 30 mm · static", SceneModel(name="current_30mm", effective_marker_diameter_mm=30.0), "static"),
    ("current_bright_fast", "Current 6.4 m · 30 mm · fast", SceneModel(name="current_30mm", effective_marker_diameter_mm=30.0), "fast"),
    (
        "full_6m_smooth", "Full 6.4 m · 20 mm · smooth",
        SceneModel(name="full_6m_20mm", trajectory_xy_scale=2.5, trajectory_z_scale=1.5, effective_marker_diameter_mm=20.0),
        "smooth",
    ),
    (
        "room_10m_bright_smooth", "10 m room · 30 mm · smooth",
        SceneModel(
            name="room_10m_30mm", camera_half_extent_m=5.0, camera_height_m=3.2,
            camera_target_z_m=1.2, trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
            trajectory_center_z_m=1.2, effective_marker_diameter_mm=30.0,
        ),
        "smooth",
    ),
    (
        "room_10m_small_fast", "10 m room · 15 mm · fast",
        SceneModel(
            name="room_10m_15mm", camera_half_extent_m=5.0, camera_height_m=3.2,
            camera_target_z_m=1.2, trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
            trajectory_center_z_m=1.2, effective_marker_diameter_mm=15.0,
        ),
        "fast",
    ),
    (
        "hall_14m_bright_smooth", "14 m hall · 30 mm · smooth",
        SceneModel(
            name="hall_14m_30mm", camera_half_extent_m=7.0, camera_height_m=4.0,
            camera_target_z_m=1.3, trajectory_xy_scale=4.0, trajectory_z_scale=2.0,
            trajectory_center_z_m=1.3, effective_marker_diameter_mm=30.0,
        ),
        "smooth",
    ),
)

MOTION_JERK = {"static": 0.5, "smooth": 100.0, "fast": 2000.0}


# Resolution, maximum frame rate, and shutter type are taken from the cited
# manufacturer mode tables. Noise/dropout/jitter fields remain declared
# simulation assumptions and are not manufacturer specifications.
SENSOR_FAMILIES = {
    "ov5640": {
        "label": "OV5640 sensor-native modes (rolling shutter)",
        "source": "https://files.waveshare.com/upload/d/da/OV5640_DataSheet.pdf",
        "shutter": "rolling",
        "platform_scope": "sensor maximum; not ESP32-S3 end-to-end",
        "profiles": {
            "hd": ResolutionProfile("hd", "1280×720 @ 60 FPS", 1280, 720, 60.0, 0.28, 1.0, 0.20, 0.012, 0.004, 0.55),
            "vga": ResolutionProfile("vga", "640×480 @ 90 FPS", 640, 480, 90.0, 0.24, 0.8, 0.12, 0.014, 0.003, 0.22),
            "qvga": ResolutionProfile("qvga", "320×240 @ 120 FPS", 320, 240, 120.0, 0.20, 0.6, 0.08, 0.020, 0.005, 0.08),
        },
    },
    "ov9281": {
        "label": "OV9281 sensor-native modes (global shutter)",
        "source": "https://www.ovt.com/products/ov9281/",
        "shutter": "global",
        "platform_scope": "sensor maximum; not ESP32-S3 end-to-end",
        "profiles": {
            "1mp": ResolutionProfile("1mp", "1280×800 @ 120 FPS", 1280, 800, 120.0, 0.22, 0.7, 0.08, 0.010, 0.003, 0.25),
            "vga": ResolutionProfile("vga", "640×480 @ 180 FPS", 640, 480, 180.0, 0.20, 0.5, 0.05, 0.012, 0.003, 0.12),
        },
    },
}


def camera_compositions(profile_keys: tuple[str, ...], count: int = 4) -> list[tuple[str, tuple[str, ...]]]:
    """Return all unordered profile compositions for a fixed camera count."""
    configurations = []
    for indices in combinations_with_replacement(range(len(profile_keys)), count):
        keys = tuple(profile_keys[index] for index in indices)
        counts = {key: keys.count(key) for key in profile_keys}
        name = "+".join(f"{counts[key]}x{key}" for key in profile_keys if counts[key])
        configurations.append((name, keys))
    return configurations


def summarize(values) -> dict:
    values = np.asarray(values, dtype=np.float64)
    return {
        "mean": float(np.mean(values)),
        "median": float(np.median(values)),
        "p95": float(np.percentile(values, 95)),
        "max": float(np.max(values)),
    }


def mark_pareto(rows: list[dict]) -> None:
    for row in rows:
        row["pareto_optimal"] = not any(
            other is not row
            and other["accepted_updates_hz"] >= row["accepted_updates_hz"]
            and other["position_error_mm"]["median"] <= row["position_error_mm"]["median"]
            and (
                other["accepted_updates_hz"] > row["accepted_updates_hz"]
                or other["position_error_mm"]["median"] < row["position_error_mm"]["median"]
            )
            for other in rows
        )


def run_family(family_key: str, family: dict, args) -> dict:
    profiles = family["profiles"]
    profile_keys = tuple(profiles)
    configurations = camera_compositions(profile_keys)
    all_rows = []
    condition_metadata = []

    originals = dict(PROFILES)
    try:
        PROFILES.clear()
        PROFILES.update(profiles)
        for condition_index, (condition, label, scene, motion) in enumerate(CONDITIONS):
            print(f"[{family_key}] {condition_index + 1}/{len(CONDITIONS)} {condition}", flush=True)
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
                            args.seed + (0 if family_key == "ov5640" else 20_000_033)
                            + condition_index * 1_000_003 + config_index * 10_007
                            + trial * 997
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
                    "camera_counts": {key: keys.count(key) for key in profile_keys},
                    "mixed": len(set(keys)) > 1,
                    "nominal_capture_hz": float(np.mean([result.metrics["nominal_capture_hz"] for result in results])),
                    "accepted_updates_hz": float(np.mean([result.metrics["accepted_updates_hz"] for result in results])),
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
                "pareto_configurations": [row["configuration"] for row in condition_rows if row["pareto_optimal"]],
            })
    finally:
        PROFILES.clear()
        PROFILES.update(originals)

    return {
        "hardware_basis": {
            "family": family_key,
            "label": family["label"],
            "source": family["source"],
            "shutter": family["shutter"],
            "platform_scope": family["platform_scope"],
            "profiles": {key: asdict(profile) for key, profile in profiles.items()},
            "profile_noise_note": "centroid noise, exposure, jitter, dropout, skips, and clutter are simulation assumptions",
        },
        "method": {
            "trials": args.trials,
            "duration_s": args.duration,
            "evaluation_hz": args.evaluation_hz,
            "configuration_count": len(configurations),
            "association": "established correct marker association; clutter disabled",
            "accuracy_metric": "median current-time 3-D position error",
            "frequency_metric": "accepted EKF camera observations per second",
        },
        "conditions": condition_metadata,
        "results": all_rows,
    }


def write_report(output: Path, report: dict) -> None:
    output.mkdir(parents=True, exist_ok=True)
    (output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    rows = []
    profile_keys = tuple(report["hardware_basis"]["profiles"])
    for row in report["results"]:
        flat = {
            "condition": row["condition"],
            "condition_label": row["condition_label"],
            "motion": row["motion"],
            "configuration": row["configuration"],
            "mixed": row["mixed"],
            "pareto_optimal": row["pareto_optimal"],
            "nominal_capture_hz": row["nominal_capture_hz"],
            "accepted_updates_hz": row["accepted_updates_hz"],
            "candidate_yield_fraction": row["candidate_yield_fraction"],
            "error_median_mm": row["position_error_mm"]["median"],
            "error_mean_mm": row["position_error_mm"]["mean"],
            "error_p95_mm": row["position_error_mm"]["p95"],
            "error_max_mm": row["position_error_mm"]["max"],
        }
        flat.update({f"cameras_{key}": row["camera_counts"][key] for key in profile_keys})
        rows.append(flat)
    with (output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/sensor_mode_pareto"))
    parser.add_argument("--family", choices=("all", *SENSOR_FAMILIES), default="all")
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--seed", type=int, default=20260811)
    args = parser.parse_args()

    selected = SENSOR_FAMILIES if args.family == "all" else {args.family: SENSOR_FAMILIES[args.family]}
    totals = {}
    for family_key, family in selected.items():
        report = run_family(family_key, family, args)
        write_report(args.output / family_key, report)
        totals[family_key] = {
            "conditions": len(report["conditions"]),
            "configurations_per_condition": report["method"]["configuration_count"],
            "runs": len(report["results"]) * args.trials,
        }
    print(json.dumps({"output": str(args.output), "families": totals}, indent=2), flush=True)


if __name__ == "__main__":
    main()
