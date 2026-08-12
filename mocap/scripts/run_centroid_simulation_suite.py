"""Generate synthetic IR footage and evaluate centroid detectors against it."""

from __future__ import annotations

import argparse
import csv
import json
import time
from collections import defaultdict
from dataclasses import asdict
from pathlib import Path

import cv2
import numpy as np
from scipy.optimize import linear_sum_assignment

from irtracking.centroid_detection import (
    PixelConnectedComponentsDetector,
    RunLengthCentroidDetector,
)
from irtracking.synthetic_centroids import SCENARIOS, render_frame


def _writer(path: Path, fps: float, size: tuple[int, int]) -> cv2.VideoWriter:
    writer = cv2.VideoWriter(str(path), cv2.VideoWriter_fourcc(*"mp4v"), fps, size)
    if not writer.isOpened():
        raise RuntimeError(f"Could not create video {path}")
    return writer


def generate(output: Path, frames: int, fps: float, width: int, height: int) -> None:
    footage_dir = output / "footage"
    truth_dir = output / "ground_truth"
    footage_dir.mkdir(parents=True, exist_ok=True)
    truth_dir.mkdir(parents=True, exist_ok=True)
    thumbnails = []

    for scenario in SCENARIOS:
        video_path = footage_dir / f"{scenario.name}.mp4"
        truth_path = truth_dir / f"{scenario.name}.jsonl"
        writer = _writer(video_path, fps, (width, height))
        with truth_path.open("w", encoding="utf-8") as truth_file:
            for frame_index in range(frames):
                frame, truth = render_frame(scenario, frame_index, frames, width, height)
                writer.write(frame)
                truth_file.write(json.dumps(truth, separators=(",", ":")) + "\n")
                if frame_index == frames // 2:
                    thumbnail = frame.copy()
                    cv2.rectangle(thumbnail, (0, 0), (width, 25), (0, 0, 0), -1)
                    cv2.putText(thumbnail, scenario.name, (7, 18), cv2.FONT_HERSHEY_SIMPLEX, 0.48, (255, 255, 255), 1, cv2.LINE_AA)
                    thumbnails.append(thumbnail)
        writer.release()

    columns = 4
    rows = (len(thumbnails) + columns - 1) // columns
    contact_sheet = np.zeros((rows * height, columns * width, 3), dtype=np.uint8)
    for index, thumbnail in enumerate(thumbnails):
        row, column = divmod(index, columns)
        contact_sheet[row * height : (row + 1) * height, column * width : (column + 1) * width] = thumbnail
    cv2.imwrite(str(output / "centroid_cases_contact_sheet.png"), contact_sheet)


def _eligible_truth(truth: dict) -> list[dict]:
    # Keep difficult low-intensity cases in the score. Only geometry that is
    # almost entirely out of frame or hidden is excluded as unobservable.
    return [marker for marker in truth["markers"] if marker["geometric_visible_fraction"] >= 0.12]


def _match(detections, truth: list[dict], gate_px: float = 25.0):
    if not detections or not truth:
        return [], list(range(len(detections))), list(range(len(truth)))
    detection_xy = np.asarray([[item.x, item.y] for item in detections], dtype=np.float64)
    truth_xy = np.asarray([[item["x"], item["y"]] for item in truth], dtype=np.float64)
    distances = np.linalg.norm(detection_xy[:, None, :] - truth_xy[None, :, :], axis=2)
    rows, columns = linear_sum_assignment(distances)
    matches = []
    matched_detections = set()
    matched_truth = set()
    for row, column in zip(rows.tolist(), columns.tolist()):
        if distances[row, column] <= gate_px:
            matches.append((row, column, float(distances[row, column])))
            matched_detections.add(row)
            matched_truth.add(column)
    false_positives = [index for index in range(len(detections)) if index not in matched_detections]
    false_negatives = [index for index in range(len(truth)) if index not in matched_truth]
    return matches, false_positives, false_negatives


def _draw_overlay(frame, title: str, truth, detections, matches, false_positives, false_negatives):
    output = frame.copy()
    matched_truth = {truth_index for _, truth_index, _ in matches}
    for index, marker in enumerate(truth):
        center = (round(marker["x"]), round(marker["y"]))
        color = (70, 220, 70) if index in matched_truth else (40, 40, 230)
        cv2.drawMarker(output, center, color, cv2.MARKER_TILTED_CROSS, 12, 1, cv2.LINE_AA)
        cv2.putText(output, str(marker["marker_id"]), (center[0] + 5, center[1] - 5), cv2.FONT_HERSHEY_SIMPLEX, 0.35, color, 1, cv2.LINE_AA)
    for index, detection in enumerate(detections):
        center = (round(detection.x), round(detection.y))
        color = (0, 170, 255) if index not in false_positives else (0, 0, 255)
        cv2.drawMarker(output, center, color, cv2.MARKER_CROSS, 11, 1, cv2.LINE_AA)
    for detection_index, truth_index, _ in matches:
        detected = detections[detection_index]
        marker = truth[truth_index]
        cv2.line(output, (round(detected.x), round(detected.y)), (round(marker["x"]), round(marker["y"])), (255, 160, 0), 1, cv2.LINE_AA)
    cv2.rectangle(output, (0, 0), (output.shape[1], 27), (0, 0, 0), -1)
    text = f"{title}  TP {len(matches)}  FP {len(false_positives)}  FN {len(false_negatives)}"
    cv2.putText(output, text, (7, 19), cv2.FONT_HERSHEY_SIMPLEX, 0.43, (255, 255, 255), 1, cv2.LINE_AA)
    return output


def _metrics(bucket: dict) -> dict:
    tp, fp, fn = bucket["tp"], bucket["fp"], bucket["fn"]
    errors = np.asarray(bucket["errors"], dtype=np.float64)
    timings = np.asarray(bucket["timings_ms"], dtype=np.float64)
    precision = tp / (tp + fp) if tp + fp else 1.0
    recall = tp / (tp + fn) if tp + fn else 1.0
    return {
        "frames": bucket["frames"],
        "tp": tp,
        "fp": fp,
        "fn": fn,
        "precision": precision,
        "recall": recall,
        "f1": 2 * precision * recall / (precision + recall) if precision + recall else 0.0,
        "mean_error_px": float(errors.mean()) if errors.size else None,
        "median_error_px": float(np.median(errors)) if errors.size else None,
        "p95_error_px": float(np.percentile(errors, 95)) if errors.size else None,
        "max_error_px": float(errors.max()) if errors.size else None,
        "mean_runtime_ms": float(timings.mean()) if timings.size else None,
        "p95_runtime_ms": float(np.percentile(timings, 95)) if timings.size else None,
    }


def evaluate(output: Path, fps: float, width: int, height: int) -> dict:
    detectors = {
        "pixel_ccl": PixelConnectedComponentsDetector(
            threshold=220, min_area=4, max_area=4096
        ),
        "rle_components": RunLengthCentroidDetector(threshold=220, min_area=4, max_area=4096),
    }
    buckets = defaultdict(lambda: {"frames": 0, "tp": 0, "fp": 0, "fn": 0, "errors": [], "timings_ms": []})
    comparison = _writer(output / "centroid_detector_comparison.mp4", fps, (width * 2, height))
    frame_metrics_path = output / "frame_metrics.jsonl"

    with frame_metrics_path.open("w", encoding="utf-8") as frame_metrics_file:
        for scenario in SCENARIOS:
            capture = cv2.VideoCapture(str(output / "footage" / f"{scenario.name}.mp4"))
            truth_lines = (output / "ground_truth" / f"{scenario.name}.jsonl").read_text(encoding="utf-8").splitlines()
            frame_index = 0
            while True:
                ok, frame = capture.read()
                if not ok:
                    break
                truth_record = json.loads(truth_lines[frame_index])
                truth = _eligible_truth(truth_record)
                frame_result = {"scenario": scenario.name, "frame": frame_index, "truth_count": len(truth), "detectors": {}}
                overlays = {}
                for detector_name, detector in detectors.items():
                    started = time.perf_counter_ns()
                    detections = detector.detect(frame)
                    runtime_ms = (time.perf_counter_ns() - started) / 1_000_000.0
                    matches, false_positives, false_negatives = _match(detections, truth)
                    for key in ((detector_name, scenario.name), (detector_name, "__overall__")):
                        bucket = buckets[key]
                        bucket["frames"] += 1
                        bucket["tp"] += len(matches)
                        bucket["fp"] += len(false_positives)
                        bucket["fn"] += len(false_negatives)
                        bucket["errors"].extend(match[2] for match in matches)
                        bucket["timings_ms"].append(runtime_ms)
                    frame_result["detectors"][detector_name] = {
                        "runtime_ms": runtime_ms,
                        "detections": [asdict(item) for item in detections],
                        "matches": matches,
                        "false_positive_count": len(false_positives),
                        "false_negative_marker_ids": [truth[index]["marker_id"] for index in false_negatives],
                    }
                    overlays[detector_name] = _draw_overlay(
                        frame,
                        "Pixel CCL baseline" if detector_name == "pixel_ccl" else "RLE components",
                        truth,
                        detections,
                        matches,
                        false_positives,
                        false_negatives,
                    )
                combined = np.hstack((overlays["pixel_ccl"], overlays["rle_components"]))
                cv2.putText(combined, scenario.name, (width - 70, height - 9), cv2.FONT_HERSHEY_SIMPLEX, 0.43, (255, 255, 255), 1, cv2.LINE_AA)
                comparison.write(combined)
                frame_metrics_file.write(json.dumps(frame_result, separators=(",", ":")) + "\n")
                frame_index += 1
            capture.release()
    comparison.release()

    report = {
        "configuration": {
            "resolution": [width, height],
            "fps": fps,
            "threshold": 220,
            "match_gate_px": 25.0,
            "observable_visibility_fraction": 0.12,
            "scenario_count": len(SCENARIOS),
        },
        "detectors": {},
    }
    rows = []
    for detector_name in detectors:
        detector_report = {}
        for scenario_name in [scenario.name for scenario in SCENARIOS] + ["__overall__"]:
            result = _metrics(buckets[(detector_name, scenario_name)])
            detector_report[scenario_name] = result
            rows.append({"detector": detector_name, "scenario": scenario_name, **result})
        report["detectors"][detector_name] = detector_report

    (output / "evaluation.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    with (output / "evaluation.csv").open("w", newline="", encoding="utf-8") as csv_file:
        writer = csv.DictWriter(csv_file, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    return report


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=Path("outputs/centroid_simulation"))
    parser.add_argument("--frames", type=int, default=72)
    parser.add_argument("--fps", type=float, default=60.0)
    parser.add_argument("--width", type=int, default=320)
    parser.add_argument("--height", type=int, default=240)
    parser.add_argument("--reuse", action="store_true", help="Evaluate existing generated footage")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    if not args.reuse:
        generate(args.output, args.frames, args.fps, args.width, args.height)
    report = evaluate(args.output, args.fps, args.width, args.height)
    print(json.dumps(report["detectors"]["pixel_ccl"]["__overall__"], indent=2))
    print(json.dumps(report["detectors"]["rle_components"]["__overall__"], indent=2))


if __name__ == "__main__":
    main()
