"""Create paired primary-comparison statistics and a reproducibility manifest."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
from collections import defaultdict
from pathlib import Path

import numpy as np


ASYNC = "async_delayed_measurement_ekf"
SYNC = "hardware_sync_dlt_kf"


def mean(rows: list[dict], field: str) -> float | None:
    values = [float(row[field]) for row in rows if row.get(field) not in (None, "")]
    return float(np.mean(values)) if values else None


def paired_summary(pairs: list[dict], rng: np.random.Generator, repetitions: int) -> dict:
    async_rmse = np.asarray([pair["async_current_rmse_mm"] for pair in pairs])
    sync_rmse = np.asarray([pair["sync_current_rmse_mm"] for pair in pairs])
    async_hz = np.asarray([pair["async_state_corrections_hz"] for pair in pairs])
    sync_hz = np.asarray([pair["sync_state_corrections_hz"] for pair in pairs])
    indices = rng.integers(0, len(pairs), size=(repetitions, len(pairs)))
    boot_async = async_rmse[indices].mean(axis=1)
    boot_sync = sync_rmse[indices].mean(axis=1)
    reductions = 100.0 * (1.0 - boot_async / boot_sync)
    differences = boot_sync - boot_async
    rate_ratios = async_hz[indices].mean(axis=1) / sync_hz[indices].mean(axis=1)
    return {
        "matched_trials": len(pairs),
        "async_current_rmse_mm": float(async_rmse.mean()),
        "sync_current_rmse_mm": float(sync_rmse.mean()),
        "rmse_reduction_pct": float(100.0 * (1.0 - async_rmse.mean() / sync_rmse.mean())),
        "rmse_reduction_pct_ci95": [float(np.percentile(reductions, 2.5)), float(np.percentile(reductions, 97.5))],
        "paired_error_difference_mm": float((sync_rmse - async_rmse).mean()),
        "paired_error_difference_mm_ci95": [float(np.percentile(differences, 2.5)), float(np.percentile(differences, 97.5))],
        "async_win_trials": int(np.sum(async_rmse < sync_rmse)),
        "async_state_corrections_hz": float(async_hz.mean()),
        "sync_3d_solutions_hz": float(sync_hz.mean()),
        "correction_rate_ratio": float(async_hz.mean() / sync_hz.mean()),
        "correction_rate_ratio_ci95": [float(np.percentile(rate_ratios, 2.5)), float(np.percentile(rate_ratios, 97.5))],
    }


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path, nargs="?", default=Path("outputs/tracking_algorithm_comparison"))
    parser.add_argument("--bootstrap", type=int, default=20_000)
    parser.add_argument("--seed", type=int, default=20260809)
    args = parser.parse_args()

    with (args.output / "per_trial.csv").open(newline="", encoding="utf-8") as stream:
        rows = list(csv.DictReader(stream))
    by_trial: dict[tuple[str, str, str], dict[str, dict]] = defaultdict(dict)
    for row in rows:
        by_trial[(row["condition"], row["configuration"], row["trial"])][row["method"]] = row

    pairs = []
    for (condition, configuration, trial), methods in sorted(by_trial.items()):
        if ASYNC not in methods or SYNC not in methods:
            continue
        async_row = methods[ASYNC]
        sync_row = methods[SYNC]
        pairs.append({
            "condition": condition,
            "configuration": configuration,
            "trial": int(trial),
            "seed": int(async_row["seed"]),
            "async_current_rmse_mm": float(async_row["current_rmse_mm"]),
            "sync_current_rmse_mm": float(sync_row["current_rmse_mm"]),
            "async_current_p95_mm": float(async_row["current_p95_mm"]),
            "sync_current_p95_mm": float(sync_row["current_p95_mm"]),
            "async_state_corrections_hz": float(async_row["state_corrections_hz"]),
            "sync_state_corrections_hz": float(sync_row["state_corrections_hz"]),
            "async_better": float(async_row["current_rmse_mm"]) < float(sync_row["current_rmse_mm"]),
        })

    rng = np.random.default_rng(args.seed)
    dynamic = [pair for pair in pairs if pair["condition"] != "current_bright_static"]
    analysis = {
        "primary_methods": {"proposed": ASYNC, "conventional": SYNC},
        "all_scenarios": paired_summary(pairs, rng, args.bootstrap),
        "dynamic_scenarios": paired_summary(dynamic, rng, args.bootstrap),
        "static_scenario": paired_summary([pair for pair in pairs if pair["condition"] == "current_bright_static"], rng, args.bootstrap),
        "by_condition": {},
        "by_configuration": {},
        "by_condition_configuration": [],
        "method_macro_means": {},
    }
    for condition in sorted({pair["condition"] for pair in pairs}):
        selected = [pair for pair in pairs if pair["condition"] == condition]
        analysis["by_condition"][condition] = paired_summary(selected, rng, args.bootstrap)
    for configuration in sorted({pair["configuration"] for pair in pairs}):
        selected = [pair for pair in pairs if pair["configuration"] == configuration]
        analysis["by_configuration"][configuration] = paired_summary(selected, rng, args.bootstrap)
    for condition in sorted({pair["condition"] for pair in pairs}):
        for configuration in sorted({pair["configuration"] for pair in pairs}):
            selected = [pair for pair in pairs if pair["condition"] == condition and pair["configuration"] == configuration]
            analysis["by_condition_configuration"].append({
                "condition": condition,
                "configuration": configuration,
                **paired_summary(selected, rng, args.bootstrap),
            })
    for method in sorted({row["method"] for row in rows}):
        selected = [row for row in rows if row["method"] == method]
        analysis["method_macro_means"][method] = {
            "current_rmse_mm": mean(selected, "current_rmse_mm"),
            "current_p95_mm": mean(selected, "current_p95_mm"),
            "reconstruction_rmse_mm": mean(selected, "reconstruction_rmse_mm"),
            "successful_3d_solutions_hz": mean(selected, "successful_3d_solutions_hz"),
            "state_corrections_hz": mean(selected, "state_corrections_hz"),
            "current_output_valid_fraction": mean(selected, "current_output_valid_fraction"),
            "release_latency_p95_ms": mean(selected, "release_latency_p95_ms"),
            "tracker_compute_per_packet_us": mean(selected, "tracker_compute_per_packet_us"),
            "triangulation_compute_p95_us": mean(selected, "triangulation_compute_p95_us"),
        }

    analysis_path = args.output / "analysis.json"
    analysis_path.write_text(json.dumps(analysis, indent=2), encoding="utf-8")
    pair_path = args.output / "paired_primary.csv"
    with pair_path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(pairs[0]))
        writer.writeheader()
        writer.writerows(pairs)

    summary_report = json.loads((args.output / "summary.json").read_text(encoding="utf-8"))
    files = ["per_trial.csv", "per_trial.json", "summary.csv", "summary.json", "analysis.json", "paired_primary.csv"]
    manifest = {
        "benchmark": "tracking_algorithm_comparison",
        "methodology": summary_report["methodology"],
        "row_counts": {"method_trials": len(rows), "matched_primary_trials": len(pairs)},
        "analysis_bootstrap_repetitions": args.bootstrap,
        "analysis_seed": args.seed,
        "files": {
            name: {"bytes": (args.output / name).stat().st_size, "sha256": sha256(args.output / name)}
            for name in files
        },
    }
    (args.output / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    print(json.dumps({
        "matched_trials": len(pairs),
        "dynamic": analysis["dynamic_scenarios"],
        "static": analysis["static_scenario"],
    }, indent=2))


if __name__ == "__main__":
    main()
