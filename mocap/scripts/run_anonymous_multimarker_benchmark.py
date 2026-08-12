"""Matched Stage-B benchmark for anonymous multi-marker association."""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path

import numpy as np

from irtracking.anonymous_benchmark import (
    SCENARIOS,
    complete_occlusion_episodes,
    evaluate_tracker_run,
    generate_anonymous_events,
    run_async_tracker,
    run_frame_tracker,
)
from irtracking.multirate_fusion import PROFILES, make_cameras
from scripts.run_mixed_sensor_cost_benefit import combined_profiles


CONFIGURATIONS = {
    "4xov5640_hd60": ("ov5640_hd",) * 4,
    "2xov5640_hd60+2xov9281_1mp120": ("ov5640_hd",) * 2 + ("ov9281_1mp",) * 2,
    "4xov9281_1mp120": ("ov9281_1mp",) * 4,
}
METHODS = (
    "async_conservative",
    "async_forced_assignment",
    "frame_consensus_hungarian",
    "frame_epipolar_greedy",
)


def flatten(context: dict, metrics: dict, diagnostics: dict) -> dict:
    def nested(group: str, field: str):
        value = metrics.get(group, {})
        return value.get(field) if isinstance(value, dict) else None

    return {
        **context,
        "method": metrics["method"],
        "rmse_mm": metrics["rmse_mm"],
        "mean_error_mm": metrics["mean_error_mm"],
        "median_error_mm": metrics["median_error_mm"],
        "p95_error_mm": metrics["p95_error_mm"],
        "precision": metrics["precision"],
        "recall_all": metrics["recall_all"],
        "recall_observable": metrics["recall_observable"],
        "false_track_outputs": metrics["false_track_outputs"],
        "false_track_outputs_per_s": metrics["false_track_outputs_per_s"],
        "unique_false_tracks": metrics["unique_false_tracks"],
        "id_switches": metrics["id_switches"],
        "fragmentations": metrics["fragmentations"],
        "direct_cross_match_updates": metrics["direct_cross_match_updates"],
        "direct_false_candidate_updates": metrics["direct_false_candidate_updates"],
        "direct_true_candidate_updates": metrics["direct_true_candidate_updates"],
        "reacquisition_any_median_ms": nested("reacquisition_any_ms", "median"),
        "reacquisition_any_p95_ms": nested("reacquisition_any_ms", "p95"),
        "reacquisition_same_id_median_ms": nested("reacquisition_same_id_ms", "median"),
        "reacquisition_same_id_p95_ms": nested("reacquisition_same_id_ms", "p95"),
        "reacquisition_failures": metrics["reacquisition_failures"],
        "identity_preservation_failures": metrics["identity_preservation_failures"],
        "information_age_median_ms": nested("information_age_ms", "median"),
        "information_age_p95_ms": nested("information_age_ms", "p95"),
        "end_to_end_latency_median_ms": nested("end_to_end_correction_latency_ms", "median"),
        "end_to_end_latency_p95_ms": nested("end_to_end_correction_latency_ms", "p95"),
        "end_to_end_latency_p99_ms": nested("end_to_end_correction_latency_ms", "p99"),
        "end_to_end_latency_max_ms": nested("end_to_end_correction_latency_ms", "maximum"),
        "host_compute_median_ms": nested("host_compute_ms", "median"),
        "host_compute_p95_ms": nested("host_compute_ms", "p95"),
        "host_compute_p99_ms": nested("host_compute_ms", "p99"),
        "host_compute_max_ms": nested("host_compute_ms", "maximum"),
        "native_output_hz": metrics["native_output_hz"],
        "accepted_corrections_hz": metrics["accepted_corrections_hz"],
        "ambiguity_rejections": metrics["ambiguity_rejections"],
        "gate_rejections": metrics["gate_rejections"],
        "track_births": metrics["track_births"],
        "deleted_tracks": metrics["deleted_tracks"],
        "frame_bundles": metrics["frame_bundles"],
        "discovered_rigid_groups": metrics["discovered_rigid_groups"],
        "reidentified_tracks": metrics["reidentified_tracks"],
        "received_frames": diagnostics.get("received_frames", 0),
        "received_candidates": diagnostics.get("received_candidates", 0),
        "clutter_candidates": diagnostics.get("clutter_candidates", 0),
        "merged_blobs": diagnostics.get("merged_blobs", 0),
        "coherent_reflections": diagnostics.get("coherent_reflections", 0),
        "near_reflections": diagnostics.get("near_reflections", 0),
        "partial_occlusion_detections": diagnostics.get("partial_occlusion_detections", 0),
        "complete_occlusion_episodes": diagnostics.get("complete_occlusion_episodes", 0),
    }


def bootstrap_interval(values: list[float], rng: np.random.Generator, repetitions: int) -> list[float] | None:
    array = np.asarray([value for value in values if value is not None and np.isfinite(value)])
    if not len(array):
        return None
    indices = rng.integers(0, len(array), size=(repetitions, len(array)))
    means = array[indices].mean(axis=1)
    return [float(np.percentile(means, 2.5)), float(np.percentile(means, 97.5))]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/anonymous_multimarker_benchmark"))
    parser.add_argument("--trials", type=int, default=4)
    parser.add_argument("--duration", type=float, default=5.2)
    parser.add_argument("--evaluation-hz", type=float, default=200.0)
    parser.add_argument("--bootstrap", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20260810)
    parser.add_argument("--scenarios", nargs="+", choices=[scenario.key for scenario in SCENARIOS])
    parser.add_argument("--configurations", nargs="+", choices=list(CONFIGURATIONS), default=["2xov5640_hd60+2xov9281_1mp120"])
    parser.add_argument("--methods", nargs="+", choices=list(METHODS))
    parser.add_argument("--rerun-methods", nargs="+", choices=list(METHODS))
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    selected_scenarios = [scenario for scenario in SCENARIOS if args.scenarios is None or scenario.key in args.scenarios]
    selected_configurations = {key: CONFIGURATIONS[key] for key in args.configurations}
    selected_methods = list(METHODS if args.methods is None else args.methods)
    methods_to_run = list(selected_methods if args.rerun_methods is None else args.rerun_methods)
    if not set(methods_to_run) <= set(selected_methods):
        parser.error("--rerun-methods must be a subset of --methods (or the default method set)")
    checkpoint_path = args.output / "checkpoint.jsonl"
    if args.resume and checkpoint_path.exists():
        rows = [json.loads(line) for line in checkpoint_path.read_text(encoding="utf-8").splitlines() if line]
    else:
        rows = []
        checkpoint_path.write_text("", encoding="utf-8")
    if args.rerun_methods is not None:
        rows = [row for row in rows if row["method"] not in set(methods_to_run)]
    grouped_methods = {}
    for row in rows:
        key = (row["scenario"], row["configuration"], row["trial"])
        grouped_methods.setdefault(key, set()).add(row["method"])
    completed = {key for key, methods in grouped_methods.items() if set(methods_to_run) <= methods}
    if args.rerun_methods is None:
        rows = [row for row in rows if (row["scenario"], row["configuration"], row["trial"]) in completed]
    if args.resume or args.rerun_methods is not None:
        with checkpoint_path.open("w", encoding="utf-8") as stream:
            for row in rows:
                stream.write(json.dumps(row) + "\n")

    original_profiles = dict(PROFILES)
    try:
        PROFILES.clear()
        PROFILES.update(combined_profiles())
        for scenario_index, scenario in enumerate(selected_scenarios):
            print(f"scenario {scenario_index + 1}/{len(selected_scenarios)}: {scenario.key}", flush=True)
            for configuration_index, (configuration, profile_keys) in enumerate(selected_configurations.items()):
                print(f"  configuration: {configuration}", flush=True)
                cameras = make_cameras(profile_keys)
                for trial in range(args.trials):
                    key = (scenario.key, configuration, trial)
                    if key in completed:
                        continue
                    seed = args.seed + scenario_index * 10_000_019 + configuration_index * 1_000_003 + trial * 997
                    events, diagnostics = generate_anonymous_events(cameras, scenario, args.duration, seed)
                    context = {
                        "scenario": scenario.key,
                        "scenario_label": scenario.label,
                        "configuration": configuration,
                        "trial": trial,
                        "seed": seed,
                        "truth_markers": 12,
                        "moving_constellations": 3,
                    }
                    new_rows = []
                    for method in methods_to_run:
                        print(f"    trial {trial + 1}/{args.trials}: {method}", flush=True)
                        if method.startswith("async_"):
                            run = run_async_tracker(events, cameras, method)
                        else:
                            run = run_frame_tracker(events, cameras, method)
                        metrics = evaluate_tracker_run(
                            run, scenario, cameras, args.duration,
                            evaluation_hz=args.evaluation_hz, warmup_s=0.8,
                        )
                        new_rows.append(flatten(context, metrics, diagnostics))
                    rows.extend(new_rows)
                    with checkpoint_path.open("a", encoding="utf-8") as stream:
                        for row in new_rows:
                            stream.write(json.dumps(row) + "\n")
    finally:
        PROFILES.clear()
        PROFILES.update(original_profiles)

    nonnumeric = {"scenario", "scenario_label", "configuration", "trial", "seed", "method"}
    row_fields = list(dict.fromkeys(field for row in rows for field in row))
    numeric_fields = [field for field in row_fields if field not in nonnumeric]
    rng = np.random.default_rng(args.seed ^ 0x51A6EB)
    summaries = []
    for scenario in selected_scenarios:
        for configuration in selected_configurations:
            for method in selected_methods:
                selected = [
                    row for row in rows
                    if row["scenario"] == scenario.key
                    and row["configuration"] == configuration
                    and row["method"] == method
                ]
                summary = {
                    "scenario": scenario.key,
                    "scenario_label": scenario.label,
                    "configuration": configuration,
                    "method": method,
                    "trials": len(selected),
                }
                for field in numeric_fields:
                    values = [row.get(field) for row in selected if row.get(field) is not None]
                    summary[field] = float(np.mean(values)) if values else None
                    summary[f"{field}_ci95"] = bootstrap_interval(values, rng, args.bootstrap)
                summaries.append(summary)

    report = {
        "methodology": {
            "trials_per_cell": args.trials,
            "duration_s": args.duration,
            "warmup_s": 0.8,
            "evaluation_hz": args.evaluation_hz,
            "bootstrap_repetitions": args.bootstrap,
            "truth_markers": 12,
            "moving_constellations": 3,
            "association": "anonymous identical markers; no truth identity is supplied to trackers",
            "proposed": "event-driven one-to-one Hungarian image assignment with ambiguity rejection, delayed 2-D EKF updates, conservative multi-view births, and bounded coasting",
            "strong_baseline": "nearest-timestamp frame groups at the slowest camera rate, persistent multi-view consensus, and 3-D Kalman tracking",
            "greedy_baseline": "nearest-timestamp frame groups, frame-local epipolar reconstruction, and greedy 3-D assignment",
            "latency": "simulated exposure midpoint-to-packet release plus measured Python host processing; excludes actuator latency",
            "identity_metrics": "CLEAR-MOT-style spatial assignment on a common causal evaluation timeline",
        },
        "configuration_profiles": {key: list(value) for key, value in selected_configurations.items()},
        "scenarios": [{
            "key": scenario.key,
            "label": scenario.label,
            "clutter_per_frame": scenario.clutter_per_frame,
            "partial_occlusion": scenario.partial_occlusion,
            "complete_occlusion_episodes": len(complete_occlusion_episodes(scenario)),
            "reflections": scenario.reflections,
            "merge_radius_vga_px": scenario.merge_radius_vga_px,
        } for scenario in selected_scenarios],
        "summaries": summaries,
    }
    (args.output / "summary.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    (args.output / "per_trial.json").write_text(json.dumps(rows, indent=2), encoding="utf-8")
    with (args.output / "per_trial.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=row_fields)
        writer.writeheader()
        writer.writerows(rows)
    with (args.output / "summary.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(summaries[0]))
        writer.writeheader()
        writer.writerows(summaries)
    print(json.dumps({
        "output": str(args.output),
        "matched_streams": len(rows) // len(selected_methods),
        "method_rows": len(rows),
        "summary_rows": len(summaries),
    }, indent=2), flush=True)


if __name__ == "__main__":
    main()
