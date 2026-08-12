"""Compare RLE moment tracking with bounded known-radius correction.

Usage (from project root):
    .venv\Scripts\python scripts\run_occlusion_tracking_simulation.py
"""

from __future__ import annotations

import csv
import json
import sys
import time
from collections import defaultdict
from pathlib import Path

import cv2
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from irtracking.occlusion_tracking import OcclusionAwareTracker, TrackMeasurement
from irtracking.synthetic_centroids import SCENARIOS, render_frame

OUTPUT = ROOT / "outputs" / "occlusion_tracking_simulation"
SCENARIO_NAMES = ("dark_bar_occlusion", "circle_occluder", "bright_overlap", "three_way_merge", "scale_sweep", "false_glints")
FRAME_COUNT = 72
FPS = 24


def _scenario(name: str):
    return next(item for item in SCENARIOS if item.name == name)


def _initial_tracks(truth: dict) -> list[tuple[int, float, float, float]]:
    return [(m["marker_id"], m["x"], m["y"], m["radius_x"]) for m in truth["markers"]]


def _measurement_map(measurements: list[TrackMeasurement]) -> dict[int, TrackMeasurement]:
    return {measurement.marker_id: measurement for measurement in measurements}


def _binary_panel(frame: np.ndarray, title: str) -> np.ndarray:
    gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
    panel = cv2.cvtColor((gray >= 220).astype(np.uint8) * 255, cv2.COLOR_GRAY2BGR)
    cv2.rectangle(panel, (0, 0), (319, 23), (0, 0, 0), -1)
    cv2.putText(panel, title, (6, 17), cv2.FONT_HERSHEY_SIMPLEX, 0.5, (255, 255, 255), 1, cv2.LINE_AA)
    return panel


def _draw_measurements(panel: np.ndarray, measurements: dict[int, TrackMeasurement], *, method: str) -> None:
    for marker_id, measured in measurements.items():
        if method == "moment":
            colour, label = (255, 190, 0), "M"
        else:
            colour = {"moment": (255, 190, 0), "radius_fit": (255, 70, 255), "coast": (0, 120, 255)}[measured.source]
            label = {"moment": "M", "radius_fit": "R", "coast": "C"}[measured.source]
        mx, my = round(measured.x), round(measured.y)
        cv2.circle(panel, (mx, my), max(3, round(measured.radius)), colour, 1, cv2.LINE_AA)
        cv2.drawMarker(panel, (mx, my), colour, cv2.MARKER_TILTED_CROSS, 7, 1, cv2.LINE_AA)
        cv2.putText(panel, f"{marker_id}:{label} r{measured.radius:.1f}", (mx + 5, my - 5), cv2.FONT_HERSHEY_SIMPLEX, 0.34, colour, 1, cv2.LINE_AA)


def _draw_truth(panel: np.ndarray, truth: dict) -> None:
    for marker in truth["markers"]:
        marker_id = marker["marker_id"]
        tx, ty = round(marker["x"]), round(marker["y"])
        cv2.drawMarker(panel, (tx, ty), (0, 210, 0), cv2.MARKER_CROSS, 13, 1, cv2.LINE_AA)
        cv2.circle(panel, (tx, ty), max(3, round(marker["radius_x"])), (0, 210, 0), 1, cv2.LINE_AA)
        cv2.putText(panel, f"{marker_id}: truth r{marker['radius_x']:.1f}", (tx + 5, ty - 5), cv2.FONT_HERSHEY_SIMPLEX, 0.34, (0, 210, 0), 1, cv2.LINE_AA)


def _summarise(records: list[dict], method: str) -> dict:
    errors = [record[f"{method}_error_px"] for record in records]
    by_scenario = {}
    for scenario in SCENARIO_NAMES:
        subset = [record[f"{method}_error_px"] for record in records if record["scenario"] == scenario]
        by_scenario[scenario] = {
            "count": len(subset),
            "mean_error_px": float(np.mean(subset)),
            "median_error_px": float(np.median(subset)),
            "p95_error_px": float(np.percentile(subset, 95)),
        }
    source_counts = defaultdict(int)
    if method == "aware":
        for record in records:
            source_counts[record["aware_source"]] += 1
    return {
        "count": len(errors),
        "mean_error_px": float(np.mean(errors)),
        "median_error_px": float(np.median(errors)),
        "p95_error_px": float(np.percentile(errors, 95)),
        "within_2px": float(np.mean(np.asarray(errors) <= 2.0)),
        "by_scenario": by_scenario,
        "source_counts": dict(source_counts),
    }


def main() -> None:
    OUTPUT.mkdir(parents=True, exist_ok=True)
    video = cv2.VideoWriter(
        str(OUTPUT / "occlusion_tracking_comparison.mp4"),
        cv2.VideoWriter_fourcc(*"mp4v"), FPS, (1280, 240), True,
    )
    records: list[dict] = []
    runtime_ns = defaultdict(int)
    runtime_frames = defaultdict(int)

    for name in SCENARIO_NAMES:
        scenario = _scenario(name)
        first, first_truth = render_frame(scenario, 0, FRAME_COUNT)
        initial = _initial_tracks(first_truth)
        baseline = OcclusionAwareTracker(initial, moment_only=True)
        aware = OcclusionAwareTracker(initial, moment_only=False)
        for frame_index in range(FRAME_COUNT):
            frame, truth = render_frame(scenario, frame_index, FRAME_COUNT)
            started = time.perf_counter_ns()
            baseline_measurements = _measurement_map(baseline.step(frame))
            runtime_ns["rle_moment"] += time.perf_counter_ns() - started
            runtime_frames["rle_moment"] += 1
            started = time.perf_counter_ns()
            aware_measurements = _measurement_map(aware.step(frame))
            runtime_ns["rle_track_aware"] += time.perf_counter_ns() - started
            runtime_frames["rle_track_aware"] += 1
            for marker in truth["markers"]:
                marker_id = marker["marker_id"]
                base = baseline_measurements[marker_id]
                corrected = aware_measurements[marker_id]
                records.append(
                    {
                        "scenario": name,
                        "frame": frame_index,
                        "marker_id": marker_id,
                        "visible_fraction": marker["geometric_visible_fraction"],
                        "rle_moment_error_px": float(np.hypot(base.x - marker["x"], base.y - marker["y"])),
                        "aware_error_px": float(np.hypot(corrected.x - marker["x"], corrected.y - marker["y"])),
                        "aware_source": corrected.source,
                        "aware_support": corrected.support,
                        "aware_radius_px": corrected.radius,
                    }
                )
            input_panel = _binary_panel(frame, "Thresholded input")
            moment_panel = _binary_panel(frame, "RLE moment output (cyan)")
            aware_panel = _binary_panel(frame, "Track-aware output: M / R / C")
            truth_panel = _binary_panel(frame, "Ground-truth reference (green)")
            _draw_measurements(moment_panel, baseline_measurements, method="moment")
            _draw_measurements(aware_panel, aware_measurements, method="aware")
            _draw_truth(truth_panel, truth)
            cv2.putText(aware_panel, "M=moment  R=radius fit  C=coast", (5, 236), cv2.FONT_HERSHEY_SIMPLEX, 0.34, (210, 210, 210), 1, cv2.LINE_AA)
            video.write(np.hstack((input_panel, moment_panel, aware_panel, truth_panel)))
    video.release()

    with (OUTPUT / "per_marker_measurements.csv").open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(records[0]))
        writer.writeheader()
        writer.writerows(records)
    results = {
        "protocol": {
            "frame_size": [320, 240],
            "threshold": 220,
            "scenarios": list(SCENARIO_NAMES),
            "initialization": "Known marker IDs, centres, and radii from unobstructed frame 0 only; no truth after initialization.",
            "comparison": "Both methods use the same RLE components and constant-velocity association. The aware method adapts radius from clean, unshared circular components and freezes it during clipped/shared components, when it enables a bounded +-6px known-radius perimeter search.",
            "timing_note": "Host Python timing is diagnostic only; use the ESP32-S3 firmware benchmark for hardware timing.",
        },
        "rle_moment": _summarise(records, "rle_moment"),
        "rle_track_aware": _summarise(records, "aware"),
        "host_python_ms_per_frame": {
            name: runtime_ns[name] / runtime_frames[name] / 1_000_000 for name in runtime_ns
        },
    }
    (OUTPUT / "results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
