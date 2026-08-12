"""Evaluate dense-marker association against recorded multi-camera footage.

The script uses ffmpeg for decoding because the supplied AVI files use a PNG
codec that is not enabled in every OpenCV build.  It reports identity-set
changes, accidental track growth, ambiguity rejections, and steady-state
association latency.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from irtracking.association import AssociationConfig, SpatiotemporalMarkerTracker
from irtracking.capture import PointDetector
from irtracking.params import CameraParamsManager


def _read_exact(stream, size: int) -> bytes:
    chunks = []
    remaining = size
    while remaining:
        chunk = stream.read(remaining)
        if not chunk:
            break
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)


def _open_decoder(video: Path, start_frame: int, frame_count: int, fps: float):
    command = [
        "ffmpeg", "-v", "error", "-ss", f"{start_frame / fps:.9f}",
        "-i", str(video), "-frames:v", str(frame_count),
        "-f", "rawvideo", "-pix_fmt", "bgr24", "pipe:1",
    ]
    startup = {"creationflags": subprocess.CREATE_NO_WINDOW} if hasattr(subprocess, "CREATE_NO_WINDOW") else {}
    return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **startup)


def _probe_video(video: Path):
    command = [
        "ffprobe", "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=width,height,r_frame_rate", "-of", "json", str(video),
    ]
    startup = {"creationflags": subprocess.CREATE_NO_WINDOW} if hasattr(subprocess, "CREATE_NO_WINDOW") else {}
    result = subprocess.run(command, check=True, capture_output=True, text=True, **startup)
    stream = json.loads(result.stdout)["streams"][0]
    numerator, denominator = (float(value) for value in stream["r_frame_rate"].split("/"))
    return int(stream["width"]), int(stream["height"]), numerator / denominator


def evaluate(
    dataset: Path,
    config_dir: Path,
    start_frame: int,
    frame_count: int,
    target_fps: float,
) -> dict:
    params = CameraParamsManager(config_dir=config_dir)
    with (config_dir / "objects.json").open("r", encoding="utf-8") as stream:
        objects = json.load(stream)
    reference = next(item for item in objects if item["type"] == "calibrator")
    reference_points = np.asarray(reference["points"], dtype=np.float64)
    camera_ids = sorted(set(params.intrinsic) & set(params.extrinsic))

    timestamps = {
        camera_id: np.loadtxt(dataset / f"calibration1_{camera_id}_time.txt", dtype=np.float64)
        for camera_id in camera_ids
    }
    detectors = {camera_id: PointDetector(camera_id) for camera_id in camera_ids}
    videos = {camera_id: dataset / f"calibration1_{camera_id}.avi" for camera_id in camera_ids}
    metadata = {camera_id: _probe_video(video) for camera_id, video in videos.items()}
    decoders = {
        camera_id: _open_decoder(video, start_frame, frame_count, metadata[camera_id][2])
        for camera_id, video in videos.items()
    }
    tracker = SpatiotemporalMarkerTracker(
        AssociationConfig(confirmation_hits=1),
        constellation_points=reference_points,
    )

    association_ms = []
    detection_ms = {camera_id: [] for camera_id in camera_ids}
    sequential_pipeline_ms = []
    estimated_parallel_compute_ms = []
    estimated_pipeline_cadence_ms = []
    estimated_live_end_to_end_ms = []
    capture_skew_ms = []
    detected_counts = {camera_id: [] for camera_id in camera_ids}
    output_counts = []
    id_sets = []
    ambiguity_rejections = 0
    innovation_rejections = 0
    processed = 0
    try:
        for offset in range(frame_count):
            frame_started = time.perf_counter()
            camera_points = {}
            camera_timestamps = {}
            for camera_id in camera_ids:
                width, height, _ = metadata[camera_id]
                payload = _read_exact(decoders[camera_id].stdout, width * height * 3)
                if len(payload) != width * height * 3:
                    return {"error": f"decoder ended at frame {start_frame + offset}", "frames_processed": processed}
                frame = np.frombuffer(payload, dtype=np.uint8).reshape(height, width, 3)
                detection_started = time.perf_counter()
                points, _, _ = detectors[camera_id].detect_points(frame, params.intrinsic[camera_id])
                detection_ms[camera_id].append((time.perf_counter() - detection_started) * 1000.0)
                camera_points[camera_id] = points
                camera_timestamps[camera_id] = float(timestamps[camera_id][start_frame + offset])
                detected_counts[camera_id].append(len(points))

            started = time.perf_counter()
            world_points, diagnostics = tracker.update(
                camera_points, params.intrinsic, params.extrinsic, camera_timestamps,
            )
            association_ms.append((time.perf_counter() - started) * 1000.0)
            capture_skew_ms.append(
                (max(camera_timestamps.values()) - min(camera_timestamps.values())) * 1000.0
            )
            estimated_parallel_compute_ms.append(
                max(detection_ms[camera_id][-1] for camera_id in camera_ids) + association_ms[-1]
            )
            # Per-camera detectors and the stateful association worker are
            # independent pipeline stages. Once filled, sustainable cadence is
            # the slower stage; one result's compute latency is still their sum.
            estimated_pipeline_cadence_ms.append(max(
                max(detection_ms[camera_id][-1] for camera_id in camera_ids),
                association_ms[-1],
            ))
            estimated_live_end_to_end_ms.append(
                capture_skew_ms[-1] + estimated_parallel_compute_ms[-1]
            )
            sequential_pipeline_ms.append((time.perf_counter() - frame_started) * 1000.0)
            ids = tuple(point.track_id for point in world_points)
            output_counts.append(len(ids))
            id_sets.append(ids)
            ambiguity_rejections += diagnostics.rejected_ambiguous_assignments
            innovation_rejections += diagnostics.rejected_innovations
            processed += 1
    finally:
        for decoder in decoders.values():
            if decoder.poll() is None:
                decoder.terminate()

    expected_ids = tuple(range(len(reference_points)))
    first_full = next((index for index, ids in enumerate(id_sets) if ids == expected_ids), None)
    stable_sets = [] if first_full is None else id_sets[first_full:]
    identity_set_changes = sum(ids != expected_ids for ids in stable_sets)
    duplicate_id_frames = sum(len(ids) != len(set(ids)) for ids in id_sets)
    unexpected_id_frames = sum(any(track_id not in expected_ids for track_id in ids) for ids in id_sets)
    invariants_passed = (
        first_full is not None
        and identity_set_changes == 0
        and duplicate_id_frames == 0
        and unexpected_id_frames == 0
        and max(output_counts, default=0) <= len(expected_ids)
    )
    steady_state = association_ms[1:] if len(association_ms) > 1 else association_ms
    steady_parallel = estimated_parallel_compute_ms[1:] if len(estimated_parallel_compute_ms) > 1 else estimated_parallel_compute_ms
    steady_cadence = estimated_pipeline_cadence_ms[1:] if len(estimated_pipeline_cadence_ms) > 1 else estimated_pipeline_cadence_ms
    steady_sequential = sequential_pipeline_ms[1:] if len(sequential_pipeline_ms) > 1 else sequential_pipeline_ms
    steady_end_to_end = estimated_live_end_to_end_ms[1:] if len(estimated_live_end_to_end_ms) > 1 else estimated_live_end_to_end_ms
    source_frame_period_ms = float(np.median(np.diff(timestamps[camera_ids[0]]))) * 1000.0
    target_frame_period_ms = 1000.0 / target_fps

    def latency_summary(values):
        return {
            "median": float(np.median(values)) if values else None,
            "p95": float(np.percentile(values, 95)) if values else None,
            "p99": float(np.percentile(values, 99)) if values else None,
            "maximum": float(np.max(values)) if values else None,
        }

    return {
        "frames_processed": processed,
        "frame_range": [start_frame, start_frame + processed - 1],
        "reference_marker_count": len(expected_ids),
        "first_complete_frame_offset": first_full,
        "identity_set_changes_after_lock": identity_set_changes,
        "duplicate_id_frames": duplicate_id_frames,
        "unexpected_id_frames": unexpected_id_frames,
        "maximum_active_output_tracks": max(output_counts, default=0),
        "ambiguity_rejections": ambiguity_rejections,
        "innovation_rejections": innovation_rejections,
        "detections_per_camera": {
            str(camera_id): {"min": min(values), "max": max(values)}
            for camera_id, values in detected_counts.items()
        },
        "association_latency_ms": {
            "bootstrap": association_ms[0] if association_ms else None,
            "steady_median": float(np.median(steady_state)) if steady_state else None,
            "steady_p95": float(np.percentile(steady_state, 95)) if steady_state else None,
            "steady_p99": float(np.percentile(steady_state, 99)) if steady_state else None,
            "steady_maximum": float(np.max(steady_state)) if steady_state else None,
        },
        "camera_detection_latency_ms": {
            str(camera_id): latency_summary(values)
            for camera_id, values in detection_ms.items()
        },
        "capture_skew_ms": latency_summary(capture_skew_ms),
        "offline_sequential_pipeline_ms": latency_summary(steady_sequential),
        "estimated_live_parallel_compute_ms": latency_summary(steady_parallel),
        "estimated_pipelined_output_cadence_ms": latency_summary(steady_cadence),
        "estimated_live_end_to_end_ms": latency_summary(steady_end_to_end),
        "source_fps_from_timestamps": 1000.0 / source_frame_period_ms,
        "source_frame_period_ms": source_frame_period_ms,
        "target_fps": target_fps,
        "target_frame_period_ms": target_frame_period_ms,
        "pipeline_cadence_deadline_misses": sum(value > target_frame_period_ms for value in steady_cadence),
        "pipeline_cadence_deadline_miss_ratio": (
            sum(value > target_frame_period_ms for value in steady_cadence) / len(steady_cadence)
            if steady_cadence else None
        ),
        "processing_latency_over_one_frame": sum(value > target_frame_period_ms for value in steady_parallel),
        "processing_latency_over_one_frame_ratio": (
            sum(value > target_frame_period_ms for value in steady_parallel) / len(steady_parallel)
            if steady_end_to_end else None
        ),
        "association_invariants_passed": invariants_passed,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dataset", type=Path, required=True)
    parser.add_argument("--config", type=Path, default=Path("config"))
    parser.add_argument("--start-frame", type=int, default=300)
    parser.add_argument("--frames", type=int, default=60)
    parser.add_argument("--target-fps", type=float, default=100.0)
    parser.add_argument("--output", type=Path)
    arguments = parser.parse_args()
    report = evaluate(
        arguments.dataset, arguments.config, arguments.start_frame,
        arguments.frames, arguments.target_fps,
    )
    if arguments.output is not None:
        arguments.output.parent.mkdir(parents=True, exist_ok=True)
        arguments.output.write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps(report, indent=2))
    return 0 if report.get("association_invariants_passed") else 1


if __name__ == "__main__":
    raise SystemExit(main())
