"""Statistical and practical-Pareto analysis for OV9281 mixed-mode arrays."""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

import numpy as np

from irtracking.multirate_fusion import PROFILES, run_trial
from scripts.run_sensor_mode_pareto import (
    CONDITIONS,
    MOTION_JERK,
    SENSOR_FAMILIES,
    camera_compositions,
)


def bootstrap_mean(values: np.ndarray, rng: np.random.Generator, repetitions: int) -> np.ndarray:
    indices = rng.integers(0, len(values), size=(repetitions, len(values)))
    return values[indices].mean(axis=1)


def interval(samples: np.ndarray) -> list[float]:
    return [float(np.percentile(samples, 2.5)), float(np.percentile(samples, 97.5))]


def practical_frontier(rows: list[dict], epsilon: float) -> list[str]:
    """Return configurations not practically dominated at a relative epsilon.

    Another configuration dominates when it is within epsilon on both metrics
    and exceeds the candidate by more than epsilon on at least one metric.
    This deliberately treats changes below epsilon as practically equivalent.
    """
    frontier = []
    for row in rows:
        dominated = any(
            other is not row
            and other["error_mean_mm"] <= row["error_mean_mm"] * (1.0 + epsilon)
            and other["accepted_updates_mean_hz"] >= row["accepted_updates_mean_hz"] * (1.0 - epsilon)
            and (
                other["error_mean_mm"] < row["error_mean_mm"] * (1.0 - epsilon)
                or other["accepted_updates_mean_hz"] > row["accepted_updates_mean_hz"] * (1.0 + epsilon)
            )
            for other in rows
        )
        if not dominated:
            frontier.append(row["configuration"])
    return frontier


def choose_with_accuracy_budget(rows: list[dict], relative_loss: float) -> dict:
    accuracy_anchor = min(rows, key=lambda row: row["error_mean_mm"])
    eligible = [
        row for row in rows
        if row["error_mean_mm"] <= accuracy_anchor["error_mean_mm"] * (1.0 + relative_loss)
    ]
    return max(eligible, key=lambda row: row["accepted_updates_mean_hz"])


def choose_with_rate_budget(rows: list[dict], relative_loss: float) -> dict:
    rate_anchor = max(rows, key=lambda row: row["accepted_updates_mean_hz"])
    eligible = [
        row for row in rows
        if row["accepted_updates_mean_hz"] >= rate_anchor["accepted_updates_mean_hz"] * (1.0 - relative_loss)
    ]
    return min(eligible, key=lambda row: row["error_mean_mm"])


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/ov9281_tradeoff_analysis"))
    parser.add_argument("--trials", type=int, default=12)
    parser.add_argument("--duration", type=float, default=5.0)
    parser.add_argument("--evaluation-hz", type=float, default=250.0)
    parser.add_argument("--bootstrap", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20260812)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)

    family = SENSOR_FAMILIES["ov9281"]
    profiles = family["profiles"]
    configurations = camera_compositions(tuple(profiles))
    originals = dict(PROFILES)
    trial_rows = []

    try:
        PROFILES.clear()
        PROFILES.update(profiles)
        for condition_index, (condition, label, scene, motion) in enumerate(CONDITIONS):
            print(f"{condition_index + 1}/{len(CONDITIONS)} {condition}", flush=True)
            spatial_scale = max(scene.trajectory_xy_scale, scene.trajectory_z_scale)
            for configuration, keys in configurations:
                for trial in range(args.trials):
                    # Use the same seed schedule across configurations to reduce
                    # between-configuration Monte Carlo variance.
                    seed = args.seed + condition_index * 1_000_003 + trial * 997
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
                    trial_rows.append({
                        "condition": condition,
                        "condition_label": label,
                        "configuration": configuration,
                        "trial": trial,
                        "seed": seed,
                        "error_median_mm": float(np.median(result.errors_mm)),
                        "error_p95_mm": float(np.percentile(result.errors_mm, 95)),
                        "accepted_updates_hz": float(result.metrics["accepted_updates_hz"]),
                        "candidate_yield_fraction": float(result.metrics["candidate_yield_fraction"]),
                        "median_update_interval_ms": result.metrics["update_interval_ms"]["median"],
                    })
    finally:
        PROFILES.clear()
        PROFILES.update(originals)

    rng = np.random.default_rng(args.seed ^ 0xB0057A9)
    condition_reports = []
    summary_rows = []
    for condition_index, (condition, label, _, _) in enumerate(CONDITIONS):
        condition_trials = [row for row in trial_rows if row["condition"] == condition]
        rows = []
        bootstraps = {}
        for configuration, _ in configurations:
            selected = [row for row in condition_trials if row["configuration"] == configuration]
            errors = np.asarray([row["error_median_mm"] for row in selected])
            rates = np.asarray([row["accepted_updates_hz"] for row in selected])
            yields = np.asarray([row["candidate_yield_fraction"] for row in selected])
            error_bootstrap = bootstrap_mean(errors, rng, args.bootstrap)
            rate_bootstrap = bootstrap_mean(rates, rng, args.bootstrap)
            bootstraps[configuration] = (error_bootstrap, rate_bootstrap)
            row = {
                "configuration": configuration,
                "mixed": "+" in configuration,
                "error_mean_mm": float(errors.mean()),
                "error_ci95_mm": interval(error_bootstrap),
                "accepted_updates_mean_hz": float(rates.mean()),
                "accepted_updates_ci95_hz": interval(rate_bootstrap),
                "candidate_yield_mean_fraction": float(yields.mean()),
                "trials": len(selected),
            }
            rows.append(row)
            summary_rows.append({"condition": condition, **row})

        configurations_ordered = [name for name, _ in configurations]
        knee_counts = {name: 0 for name in configurations_ordered}
        for bootstrap_index in range(args.bootstrap):
            errors = np.asarray([bootstraps[name][0][bootstrap_index] for name in configurations_ordered])
            rates = np.asarray([bootstraps[name][1][bootstrap_index] for name in configurations_ordered])
            error_span = max(1e-12, float(errors.max() - errors.min()))
            rate_span = max(1e-12, float(rates.max() - rates.min()))
            normalized_error = (errors - errors.min()) / error_span
            normalized_rate_loss = (rates.max() - rates) / rate_span
            winner = configurations_ordered[int(np.argmin(np.hypot(normalized_error, normalized_rate_loss)))]
            knee_counts[winner] += 1

        accuracy_anchor = min(rows, key=lambda row: row["error_mean_mm"])
        rate_anchor = max(rows, key=lambda row: row["accepted_updates_mean_hz"])
        for row in rows:
            row["rate_gain_vs_accuracy_anchor_pct"] = float(
                100.0 * (row["accepted_updates_mean_hz"] / accuracy_anchor["accepted_updates_mean_hz"] - 1.0)
            )
            row["error_loss_vs_accuracy_anchor_pct"] = float(
                100.0 * (row["error_mean_mm"] / accuracy_anchor["error_mean_mm"] - 1.0)
            )
            row["rate_loss_vs_rate_anchor_pct"] = float(
                100.0 * (1.0 - row["accepted_updates_mean_hz"] / rate_anchor["accepted_updates_mean_hz"])
            )
            row["error_improvement_vs_rate_anchor_pct"] = float(
                100.0 * (1.0 - row["error_mean_mm"] / rate_anchor["error_mean_mm"])
            )

        condition_reports.append({
            "condition": condition,
            "condition_label": label,
            "configurations": rows,
            "practical_frontiers": {
                f"{int(epsilon * 100)}pct": practical_frontier(rows, epsilon)
                for epsilon in (0.02, 0.05, 0.10)
            },
            "balanced_knee_probability": {
                name: knee_counts[name] / args.bootstrap for name in configurations_ordered
            },
            "accuracy_loss_budgets": {
                f"{int(budget * 100)}pct": choose_with_accuracy_budget(rows, budget)["configuration"]
                for budget in (0.05, 0.10, 0.20, 0.30)
            },
            "rate_loss_budgets": {
                f"{int(budget * 100)}pct": choose_with_rate_budget(rows, budget)["configuration"]
                for budget in (0.05, 0.10, 0.20)
            },
        })

    report = {
        "hardware_basis": {
            "family": "ov9281",
            "profiles": {key: profile.label for key, profile in profiles.items()},
            "scope": "manufacturer sensor modes; not ESP32-S3 end-to-end throughput",
        },
        "method": {
            "trials_per_configuration": args.trials,
            "duration_s": args.duration,
            "evaluation_hz": args.evaluation_hz,
            "bootstrap_repetitions": args.bootstrap,
            "confidence_interval": "percentile bootstrap of the mean across trial-level metrics",
            "balanced_knee": "minimum Euclidean distance to the normalized ideal of minimum error and maximum accepted rate",
            "practical_dominance": "within relative epsilon on both metrics and better by more than epsilon on at least one",
            "association": "established correct marker association; clutter disabled",
        },
        "conditions": condition_reports,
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
    print(json.dumps({
        "output": str(args.output),
        "simulation_runs": len(trial_rows),
        "conditions": len(condition_reports),
        "bootstrap_repetitions": args.bootstrap,
    }, indent=2), flush=True)


if __name__ == "__main__":
    main()
