"""Factorial ablations for spatial resolution, cadence, and motion speed."""

from __future__ import annotations

import argparse
import csv
import json
from dataclasses import replace
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import PROFILES, ResolutionProfile, run_trial


MOTIONS = ("static", "smooth", "fast", "maneuver", "chirp")


def summarize(values) -> dict:
    array = np.asarray(values, dtype=np.float64)
    return {
        "min": float(np.min(array)),
        "mean": float(np.mean(array)),
        "median": float(np.median(array)),
        "p95": float(np.percentile(array, 95)),
        "max": float(np.max(array)),
    }


def aggregate(condition: str, results) -> dict:
    errors = np.concatenate([item.errors_mm for item in results])
    interval_arrays = [item.update_intervals_ms for item in results if item.update_intervals_ms.size]
    interval_summary = (
        summarize(np.concatenate(interval_arrays))
        if interval_arrays else {"min": None, "mean": None, "median": None, "p95": None, "max": None}
    )
    return {
        "condition": condition,
        "position_error_mm": summarize(errors),
        "accepted_updates_hz": float(np.mean([item.metrics["accepted_updates_hz"] for item in results])),
        "update_interval_ms": interval_summary,
        "runs": len(results),
    }


def run_replicates(keys, motion, trials, duration_s, evaluation_hz, base_seed, process_jerk_sigma):
    return [
        run_trial(
            keys,
            motion,
            duration_s=duration_s,
            evaluation_hz=evaluation_hz,
            seed=base_seed + trial * 997,
            include_clutter=False,
            process_jerk_sigma=process_jerk_sigma,
        )
        for trial in range(trials)
    ]


def write_rows(path: Path, rows: list[dict]) -> None:
    flat = []
    for row in rows:
        flat.append({
            **{key: value for key, value in row.items() if key not in ("position_error_mm", "update_interval_ms")},
            **{f"error_{key}_mm": value for key, value in row["position_error_mm"].items()},
            **{f"gap_{key}_ms": value for key, value in row["update_interval_ms"].items()},
        })
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(flat[0]))
        writer.writeheader()
        writer.writerows(flat)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/multirate_ablation"))
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--duration", type=float, default=6.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--seed", type=int, default=20260808)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    originals = dict(PROFILES)
    equal_fps_rows = []
    fps_sweep_rows = []
    crossover_rows = []
    try:
        motion_jerk_sigma = {
            "static": 0.5,
            "smooth": 100.0,
            "fast": 2000.0,
            "maneuver": 3000.0,
            "chirp": 2500.0,
        }
        # Spatial-only ablation: same 30 FPS, exposure, pixel-domain centroid
        # uncertainty, jitter, and dropout. Only the image grid/focal length changes.
        for profile_index, key in enumerate(("720p", "480p", "240p")):
            source = originals[key]
            PROFILES[key] = replace(
                source,
                fps=30.0,
                centroid_sigma_px=0.24,
                exposure_ms=2.0,
                cadence_jitter_ms=0.15,
                detector_dropout=0.014,
                frame_skip=0.003,
            )
            for motion_index, motion in enumerate(MOTIONS):
                results = run_replicates(
                    (key,) * 4, motion, args.trials, args.duration, args.evaluation_hz,
                    args.seed + profile_index * 100_003 + motion_index * 10_007,
                    motion_jerk_sigma[motion],
                )
                row = aggregate(f"{key}@30", results)
                row.update({"resolution": key, "fps": 30.0, "motion": motion})
                equal_fps_rows.append(row)
            PROFILES[key] = originals[key]

        # Temporal-only ablation: QVGA image grid and detector noise stay fixed.
        for rate_index, fps in enumerate((20.0, 30.0, 60.0, 90.0, 120.0)):
            PROFILES["240p"] = replace(
                originals["240p"], fps=fps, exposure_ms=1.2,
                cadence_jitter_ms=0.08, detector_dropout=0.020, frame_skip=0.005,
            )
            for motion_index, motion in enumerate(MOTIONS):
                results = run_replicates(
                    ("240p",) * 4, motion, args.trials, args.duration, args.evaluation_hz,
                    args.seed + 500_000 + rate_index * 100_003 + motion_index * 10_007,
                    motion_jerk_sigma[motion],
                )
                row = aggregate(f"240p@{int(fps)}", results)
                row.update({"resolution": "240p", "fps": fps, "motion": motion})
                fps_sweep_rows.append(row)
        PROFILES["240p"] = originals["240p"]

        # Realistic profile sweep: scale the same fast path from stationary to
        # twice its nominal temporal frequency and compare pure/mixed systems.
        configurations = {
            "4x720p": ("720p",) * 4,
            "4x480p": ("480p",) * 4,
            "2x720p+2x240p": ("720p", "720p", "240p", "240p"),
            "1x720p+3x240p": ("720p", "240p", "240p", "240p"),
            "4x240p": ("240p",) * 4,
        }
        speed_factors = (0.0, 0.10, 0.20, 0.35, 0.50, 0.75, 1.0, 1.25, 1.50, 2.0)
        for speed_index, speed_factor in enumerate(speed_factors):
            motion = "static" if speed_factor == 0.0 else f"fast_x{speed_factor}"
            for config_index, (name, keys) in enumerate(configurations.items()):
                results = run_replicates(
                    keys, motion, args.trials, args.duration, args.evaluation_hz,
                    args.seed + 1_000_000 + speed_index * 100_003 + config_index * 10_007,
                    max(0.5, 2000.0 * speed_factor**3),
                )
                row = aggregate(f"{name}@{speed_factor:.2f}x", results)
                row.update({"configuration": name, "speed_factor": speed_factor})
                crossover_rows.append(row)
    finally:
        PROFILES.clear()
        PROFILES.update(originals)

    # Linear interpolation of the median-error delta finds the first empirical
    # point where QVGA becomes more accurate than 720p on the common output grid.
    by_speed = {}
    for row in crossover_rows:
        by_speed.setdefault(row["speed_factor"], {})[row["configuration"]] = row
    deltas = []
    for speed, rows in sorted(by_speed.items()):
        deltas.append((speed, rows["4x240p"]["position_error_mm"]["median"] - rows["4x720p"]["position_error_mm"]["median"]))
    crossover = None
    for (speed_a, delta_a), (speed_b, delta_b) in zip(deltas, deltas[1:]):
        if delta_a >= 0.0 and delta_b < 0.0:
            crossover = speed_a + (speed_b - speed_a) * delta_a / (delta_a - delta_b)
            break

    report = {
        "method": {
            "trials": args.trials,
            "duration_s": args.duration,
            "evaluation_hz": args.evaluation_hz,
            "primary_metric": "current-time Euclidean 3-D position error on a common output timeline",
            "association": "established correct marker association; clutter disabled",
        },
        "equal_fps": equal_fps_rows,
        "qvga_fps_sweep": fps_sweep_rows,
        "motion_crossover": crossover_rows,
        "estimated_qvga_beats_720p_speed_factor": crossover,
    }
    (args.output / "ablation_summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    write_rows(args.output / "equal_fps.csv", equal_fps_rows)
    write_rows(args.output / "qvga_fps_sweep.csv", fps_sweep_rows)
    write_rows(args.output / "motion_crossover.csv", crossover_rows)
    print(json.dumps({"estimated_crossover": crossover, "conditions": {
        "equal_fps": len(equal_fps_rows),
        "fps_sweep": len(fps_sweep_rows),
        "motion_crossover": len(crossover_rows),
    }}, indent=2))


if __name__ == "__main__":
    main()
