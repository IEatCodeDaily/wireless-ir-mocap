"""Create an auditable cross-scenario analysis for the Stage-B benchmark."""

from __future__ import annotations

import argparse
import hashlib
import json
from collections import defaultdict
from pathlib import Path

import numpy as np


METRICS = (
    "rmse_mm", "precision", "recall_all", "false_track_outputs_per_s",
    "id_switches", "fragmentations", "direct_cross_match_updates",
    "identity_preservation_failures", "reacquisition_any_p95_ms",
    "end_to_end_latency_p95_ms", "host_compute_p95_ms", "native_output_hz",
)
BASELINES = (
    "async_forced_assignment",
    "frame_consensus_hungarian",
    "frame_epipolar_greedy",
)


def mean(values: list[float | None]) -> float | None:
    finite = [float(value) for value in values if value is not None and np.isfinite(value)]
    return float(np.mean(finite)) if finite else None


def paired_ci(values: list[float], rng: np.random.Generator, repetitions: int) -> list[float] | None:
    if not values:
        return None
    array = np.asarray(values)
    samples = array[rng.integers(0, len(array), size=(repetitions, len(array)))].mean(axis=1)
    return [float(np.percentile(samples, 2.5)), float(np.percentile(samples, 97.5))]


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", type=Path, default=Path("outputs/anonymous_multimarker_benchmark"))
    parser.add_argument("--bootstrap", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20260810)
    args = parser.parse_args()

    rows = json.loads((args.input / "per_trial.json").read_text(encoding="utf-8"))
    by_method: dict[str, list[dict]] = defaultdict(list)
    by_cell: dict[tuple[str, str, int], dict[str, dict]] = defaultdict(dict)
    for row in rows:
        by_method[row["method"]].append(row)
        by_cell[(row["scenario"], row["configuration"], row["trial"])][row["method"]] = row

    macro = {
        method: {
            "streams": len(method_rows),
            **{metric: mean([row.get(metric) for row in method_rows]) for metric in METRICS},
            "total_id_switches": int(sum(row["id_switches"] for row in method_rows)),
            "total_fragmentations": int(sum(row["fragmentations"] for row in method_rows)),
            "total_direct_cross_match_updates": int(sum(row["direct_cross_match_updates"] for row in method_rows)),
        }
        for method, method_rows in by_method.items()
    }

    rng = np.random.default_rng(args.seed)
    paired = {}
    for baseline in BASELINES:
        paired[baseline] = {}
        for metric in METRICS:
            differences = []
            for methods in by_cell.values():
                proposed = methods.get("async_conservative", {}).get(metric)
                reference = methods.get(baseline, {}).get(metric)
                if proposed is not None and reference is not None:
                    differences.append(float(proposed - reference))
            paired[baseline][metric] = {
                "mean_proposed_minus_baseline": mean(differences),
                "ci95": paired_ci(differences, rng, args.bootstrap),
                "matched_streams": len(differences),
            }

    proposed_rows = by_method["async_conservative"]
    claims = {
        "zero_cross_matches_supported": (
            sum(row["id_switches"] for row in proposed_rows) == 0
            and sum(row["direct_cross_match_updates"] for row in proposed_rows) == 0
        ),
        "sub_10_ms_end_to_end_p95_supported": max(
            row["end_to_end_latency_p95_ms"] for row in proposed_rows
            if row["end_to_end_latency_p95_ms"] is not None
        ) < 10.0,
        "all_streams_present": len(by_cell) == 24 and all(len(methods) == 4 for methods in by_cell.values()),
    }
    source_paths = [
        args.input / "checkpoint.jsonl",
        args.input / "per_trial.json",
        args.input / "summary.json",
        Path("irtracking/anonymous_benchmark.py"),
        Path("scripts/run_anonymous_multimarker_benchmark.py"),
    ]
    analysis = {
        "methodology": {
            "matched_streams": len(by_cell),
            "methods": sorted(by_method),
            "bootstrap_repetitions": args.bootstrap,
            "paired_difference_sign": "proposed minus baseline; negative is better for error, latency, and failure counts",
        },
        "macro_all_scenarios": macro,
        "paired_comparisons": paired,
        "claim_checks": claims,
        "sha256": {str(path): digest(path) for path in source_paths},
    }
    (args.input / "analysis.json").write_text(json.dumps(analysis, indent=2), encoding="utf-8")
    print(json.dumps({"output": str(args.input / "analysis.json"), "claim_checks": claims}, indent=2))


if __name__ == "__main__":
    main()
