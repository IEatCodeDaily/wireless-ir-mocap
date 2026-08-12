"""Sweep arena size and effective marker diameter across camera profiles."""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import (
    SceneModel,
    apparent_marker_diameter_px,
    make_cameras,
    run_trial,
    scene_trajectory_position,
)


SCENARIOS = (
    SceneModel(name="current_30mm", effective_marker_diameter_mm=30.0),
    SceneModel(name="current_10mm", effective_marker_diameter_mm=10.0),
    SceneModel(
        name="full_6m_20mm", trajectory_xy_scale=2.5,
        trajectory_z_scale=1.5, effective_marker_diameter_mm=20.0,
    ),
    SceneModel(
        name="room_10m_30mm", camera_half_extent_m=5.0,
        camera_height_m=3.2, camera_target_z_m=1.2,
        trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
        trajectory_center_z_m=1.2, effective_marker_diameter_mm=30.0,
    ),
    SceneModel(
        name="room_10m_15mm", camera_half_extent_m=5.0,
        camera_height_m=3.2, camera_target_z_m=1.2,
        trajectory_xy_scale=3.0, trajectory_z_scale=1.6,
        trajectory_center_z_m=1.2, effective_marker_diameter_mm=15.0,
    ),
    SceneModel(
        name="hall_14m_30mm", camera_half_extent_m=7.0,
        camera_height_m=4.0, camera_target_z_m=1.3,
        trajectory_xy_scale=4.0, trajectory_z_scale=2.0,
        trajectory_center_z_m=1.3, effective_marker_diameter_mm=30.0,
    ),
    SceneModel(
        name="hall_14m_15mm", camera_half_extent_m=7.0,
        camera_height_m=4.0, camera_target_z_m=1.3,
        trajectory_xy_scale=4.0, trajectory_z_scale=2.0,
        trajectory_center_z_m=1.3, effective_marker_diameter_mm=15.0,
    ),
)

CONFIGURATIONS = {
    "4x720p": ("720p",) * 4,
    "4x480p": ("480p",) * 4,
    "2x720p+2x240p": ("720p", "720p", "240p", "240p"),
    "1x720p+3x240p": ("720p", "240p", "240p", "240p"),
    "4x240p": ("240p",) * 4,
}

MOTIONS = ("static", "smooth", "fast")
MOTION_JERK = {"static": 0.5, "smooth": 100.0, "fast": 2000.0}


def summarize(values) -> dict:
    values = np.asarray(values, dtype=np.float64)
    return {
        "min": float(np.min(values)),
        "mean": float(np.mean(values)),
        "median": float(np.median(values)),
        "p95": float(np.percentile(values, 95)),
        "max": float(np.max(values)),
    }


def describe_scene(scene: SceneModel, duration_s: float) -> dict:
    times = np.linspace(0.0, duration_s, 10_001)
    positions = np.concatenate([
        scene_trajectory_position(times, motion, scene)
        for motion in MOTIONS
    ])
    minimum = positions.min(axis=0)
    maximum = positions.max(axis=0)
    camera_distances = []
    diameter_by_profile = {}
    for key in ("720p", "480p", "240p"):
        cameras = make_cameras((key,) * 4, scene)
        diameters = []
        for camera in cameras:
            camera_distances.extend(np.linalg.norm(positions - camera.center, axis=1))
            diameters.extend(
                apparent_marker_diameter_px(camera, point, scene)
                for point in positions
            )
        diameter_by_profile[key] = summarize(diameters)
    return {
        "name": scene.name,
        "camera_square_m": 2.0 * scene.camera_half_extent_m,
        "camera_height_m": scene.camera_height_m,
        "active_volume_min_m": minimum.tolist(),
        "active_volume_max_m": maximum.tolist(),
        "active_volume_span_m": (maximum - minimum).tolist(),
        "effective_marker_diameter_mm": scene.effective_marker_diameter_mm,
        "camera_to_marker_distance_m": summarize(camera_distances),
        "apparent_marker_diameter_px": diameter_by_profile,
        "visibility_model": {
            "detection_probability": "logistic(apparent diameter)",
            "midpoint_px": scene.detection_midpoint_px,
            "slope_per_px": scene.detection_slope_per_px,
            "centroid_undersampling_sigma_px": f"{scene.undersampling_sigma_px}/max(0.25, diameter_px)",
        },
    }


def aggregate(scene, motion, configuration, results) -> dict:
    errors = np.concatenate([result.errors_mm for result in results])
    visible = sum(result.metrics["visible_marker_opportunities"] for result in results)
    candidates = sum(result.metrics["true_candidates"] for result in results)
    return {
        "scenario": scene.name,
        "motion": motion,
        "configuration": configuration,
        "camera_square_m": 2.0 * scene.camera_half_extent_m,
        "effective_marker_diameter_mm": scene.effective_marker_diameter_mm,
        "position_error_mm": summarize(errors),
        "accepted_updates_hz": float(np.mean([
            result.metrics["accepted_updates_hz"] for result in results
        ])),
        "candidate_yield_fraction": float(candidates / max(1, visible)),
        "track_loss_runs": int(sum(
            result.metrics["accepted_updates_hz"] < 1.0 for result in results
        )),
        "runs": len(results),
    }


def write_csv(path: Path, rows: list[dict]) -> None:
    flattened = []
    for row in rows:
        flattened.append({
            **{key: value for key, value in row.items() if key != "position_error_mm"},
            **{f"error_{key}_mm": value for key, value in row["position_error_mm"].items()},
        })
    with path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(flattened[0]))
        writer.writeheader()
        writer.writerows(flattened)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/resolution_area_scenarios"))
    parser.add_argument("--trials", type=int, default=2)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--seed", type=int, default=20260809)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)

    descriptions = [describe_scene(scene, args.duration) for scene in SCENARIOS]
    rows = []
    for scene_index, scene in enumerate(SCENARIOS):
        spatial_scale = max(scene.trajectory_xy_scale, scene.trajectory_z_scale)
        for motion_index, motion in enumerate(MOTIONS):
            for config_index, (configuration, keys) in enumerate(CONFIGURATIONS.items()):
                results = [
                    run_trial(
                        keys,
                        motion,
                        duration_s=args.duration,
                        evaluation_hz=args.evaluation_hz,
                        seed=(
                            args.seed
                            + scene_index * 1_000_003
                            + motion_index * 100_003
                            + config_index * 10_007
                            + trial * 997
                        ),
                        include_clutter=False,
                        process_jerk_sigma=MOTION_JERK[motion] * spatial_scale,
                        scene=scene,
                    )
                    for trial in range(args.trials)
                ]
                rows.append(aggregate(scene, motion, configuration, results))

    report = {
        "method": {
            "trials": args.trials,
            "duration_s": args.duration,
            "evaluation_hz": args.evaluation_hz,
            "association": "established correct marker association; clutter disabled",
            "profiles": "720p@20, VGA@30, QVGA@120 FPS",
            "marker_model": "effective luminous diameter projected through the shared 66-degree horizontal FOV",
        },
        "scenarios": descriptions,
        "results": rows,
    }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    write_csv(args.output / "summary.csv", rows)
    print(json.dumps({
        "scenarios": len(descriptions),
        "conditions": len(rows),
        "runs": len(rows) * args.trials,
        "output": str(args.output),
    }, indent=2))


if __name__ == "__main__":
    main()
