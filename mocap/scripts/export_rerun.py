"""Export recorded camera detections and spatiotemporal tracks to Rerun."""

from __future__ import annotations

import argparse
import json
import sys
import time
from collections import defaultdict, deque
from pathlib import Path

import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from irtracking.association import AssociationConfig, SpatiotemporalMarkerTracker
from irtracking.capture import PointDetector
from irtracking.params import CameraParamsManager
from scripts.evaluate_association import _open_decoder, _probe_video, _read_exact

RERUN_VERSION = "0.35.0"


def _load_rerun(sdk_path: Path):
    # A --target installation of rerun-sdk uses a .pth file containing
    # "rerun_sdk". Reproduce that path addition without changing the project
    # environment or accidentally replacing its NumPy/OpenCV installation.
    sys.path.insert(0, str(sdk_path / "rerun_sdk"))
    sys.path.append(str(sdk_path))
    import rerun as rr
    import rerun.blueprint as rrb

    if rr.__version__ != RERUN_VERSION:
        raise RuntimeError(f"Expected Rerun {RERUN_VERSION}, found {rr.__version__}")
    return rr, rrb


def _marker_colors(count: int):
    colors = []
    for index in range(count):
        hue = index / max(1, count)
        hsv = np.uint8([[[round(179 * hue), 190, 255]]])
        blue, green, red = cv2.cvtColor(hsv, cv2.COLOR_HSV2BGR)[0, 0]
        colors.append([int(red), int(green), int(blue)])
    return colors


def export(
    dataset: Path,
    config_dir: Path,
    output: Path,
    rerun_sdk_path: Path,
    start_frame: int,
    frame_count: int,
) -> dict:
    rr, rrb = _load_rerun(rerun_sdk_path)
    params = CameraParamsManager(config_dir=config_dir)
    with (config_dir / "objects.json").open("r", encoding="utf-8") as stream:
        objects = json.load(stream)
    reference = next(item for item in objects if item["type"] == "calibrator")
    reference_points = np.asarray(reference["points"], dtype=np.float64)
    if reference_points.shape[1] == 2:
        reference_points = np.column_stack((reference_points, np.zeros(len(reference_points))))
    camera_ids = sorted(set(params.intrinsic) & set(params.extrinsic))
    timestamps = {
        camera_id: np.loadtxt(dataset / f"calibration1_{camera_id}_time.txt", dtype=np.float64)
        for camera_id in camera_ids
    }
    videos = {camera_id: dataset / f"calibration1_{camera_id}.avi" for camera_id in camera_ids}
    metadata = {camera_id: _probe_video(video) for camera_id, video in videos.items()}
    decoders = {
        camera_id: _open_decoder(video, start_frame, frame_count, metadata[camera_id][2])
        for camera_id, video in videos.items()
    }
    detectors = {camera_id: PointDetector(camera_id) for camera_id in camera_ids}
    tracker = SpatiotemporalMarkerTracker(
        AssociationConfig(confirmation_hits=1),
        constellation_points=reference_points,
    )
    colors = _marker_colors(len(reference_points))
    # Connect neighbouring reference markers to make identity swaps visible as
    # sudden crossed edges. This is a visualization graph, not a solver input.
    edge_threshold = 145.0
    edges = [
        (first, second)
        for first in range(len(reference_points))
        for second in range(first + 1, len(reference_points))
        if np.linalg.norm(reference_points[first] - reference_points[second]) <= edge_threshold
    ]

    blueprint = rrb.Blueprint(
        rrb.Vertical(
            rrb.Spatial3DView(name="Tracked world", origin="world"),
            rrb.Horizontal(*[
                rrb.Spatial2DView(name=f"Camera {camera_id}", origin=f"cameras/camera_{camera_id}")
                for camera_id in camera_ids
            ]),
            row_shares=[2, 1],
        )
    )
    output.parent.mkdir(parents=True, exist_ok=True)
    rr.init("Spatiotemporal IR marker tracking", spawn=False, default_blueprint=blueprint)
    rr.save(str(output))
    rr.log("world", rr.ViewCoordinates.RBU, static=True)
    rr.log(
        "world/origin_axes",
        rr.Arrows3D(
            origins=np.zeros((3, 3)),
            vectors=[[300, 0, 0], [0, 300, 0], [0, 0, 300]],
            colors=[[255, 70, 70], [70, 255, 70], [70, 120, 255]],
            labels=["X", "Y", "Z"],
        ),
        static=True,
    )
    for camera_id in camera_ids:
        extrinsic = params.extrinsic[camera_id]
        center = -extrinsic.R.T @ extrinsic.t
        width, height, _ = metadata[camera_id]
        rr.log(
            f"world/cameras/camera_{camera_id}",
            rr.Transform3D(
                translation=center,
                mat3x3=extrinsic.R.T,
            ),
            static=True,
        )
        rr.log(
            f"world/cameras/camera_{camera_id}",
            rr.TransformAxes3D(180.0),
            static=True,
        )
        rr.log(
            f"world/cameras/camera_{camera_id}",
            rr.Pinhole(
                image_from_camera=params.intrinsic[camera_id].matrix,
                resolution=[width, height],
                camera_xyz=rr.ViewCoordinates.RDF,
                image_plane_distance=350.0,
            ),
            static=True,
        )

    trails = defaultdict(lambda: deque(maxlen=100))
    started = time.perf_counter()
    processed = 0
    first_timestamp = min(values[start_frame] for values in timestamps.values())
    try:
        for offset in range(frame_count):
            absolute_frame = start_frame + offset
            camera_points = {}
            camera_timestamps = {}
            frames = {}
            for camera_id in camera_ids:
                width, height, _ = metadata[camera_id]
                payload = _read_exact(decoders[camera_id].stdout, width * height * 3)
                if len(payload) != width * height * 3:
                    raise RuntimeError(f"decoder ended at frame {absolute_frame}")
                frame = np.frombuffer(payload, dtype=np.uint8).reshape(height, width, 3)
                points, _, _ = detectors[camera_id].detect_points(frame, params.intrinsic[camera_id])
                frames[camera_id] = frame
                camera_points[camera_id] = points
                camera_timestamps[camera_id] = float(timestamps[camera_id][absolute_frame])

            association_started = time.perf_counter()
            world_points, diagnostics = tracker.update(
                camera_points, params.intrinsic, params.extrinsic, camera_timestamps,
            )
            association_ms = (time.perf_counter() - association_started) * 1000.0
            rr.set_time("frame", sequence=absolute_frame)
            rr.set_time("time", duration=max(camera_timestamps.values()) - first_timestamp)

            for camera_id in camera_ids:
                image_path = f"cameras/camera_{camera_id}/image"
                rr.log(image_path, rr.Image(frames[camera_id]).compress(jpeg_quality=82))
                rr.log(
                    f"{image_path}/detections",
                    rr.Points2D(
                        camera_points[camera_id],
                        radii=4.0,
                        colors=[255, 70, 70],
                        labels=[str(index) for index in range(len(camera_points[camera_id]))],
                    ),
                )
                rr.log(f"metrics/detections/camera_{camera_id}", rr.Scalars([len(camera_points[camera_id])]))

            positions_by_id = {
                point.track_id: np.array([point.x, point.y, point.z], dtype=np.float64)
                for point in world_points
            }
            points_by_id = {point.track_id: point for point in world_points}
            ordered_ids = sorted(positions_by_id)
            if ordered_ids:
                positions = np.asarray([positions_by_id[track_id] for track_id in ordered_ids])
                rr.log(
                    "world/tracked_markers",
                    rr.Points3D(
                        positions,
                        radii=18.0,
                        colors=[
                            [*colors[track_id % len(colors)], 255 if points_by_id[track_id].observed else 75]
                            for track_id in ordered_ids
                        ],
                        labels=[
                            f"ID {track_id}" if points_by_id[track_id].observed else f"ID {track_id} (predicted)"
                            for track_id in ordered_ids
                        ],
                        show_labels=True,
                    ),
                )
                velocities = np.asarray([
                    next(point.velocity for point in world_points if point.track_id == track_id)
                    for track_id in ordered_ids
                ])
                rr.log(
                    "world/marker_velocity",
                    rr.Arrows3D(
                        origins=positions,
                        vectors=velocities * 0.05,
                        colors=[colors[track_id % len(colors)] for track_id in ordered_ids],
                    ),
                )
                for track_id, position in positions_by_id.items():
                    trails[track_id].append(position)
                rr.log(
                    "world/trails",
                    rr.LineStrips3D(
                        [np.asarray(trails[track_id]) for track_id in ordered_ids],
                        radii=3.0,
                        colors=[colors[track_id % len(colors)] for track_id in ordered_ids],
                    ),
                )
                visible_edges = [
                    np.asarray([positions_by_id[first], positions_by_id[second]])
                    for first, second in edges
                    if first in positions_by_id and second in positions_by_id
                ]
                if visible_edges:
                    rr.log(
                        "world/constellation_edges",
                        rr.LineStrips3D(visible_edges, radii=4.0, colors=[180, 180, 180]),
                    )

            rr.log("metrics/active_tracks", rr.Scalars([diagnostics.active_tracks]))
            rr.log("metrics/confirmed_tracks", rr.Scalars([diagnostics.confirmed_tracks]))
            rr.log("metrics/predicted_tracks", rr.Scalars([diagnostics.predicted_tracks]))
            rr.log("metrics/rejected_ambiguous", rr.Scalars([diagnostics.rejected_ambiguous_assignments]))
            rr.log("metrics/association_ms", rr.Scalars([association_ms]))
            processed += 1
    finally:
        for decoder in decoders.values():
            if decoder.poll() is None:
                decoder.terminate()
        rr.disconnect()

    return {
        "rerun_version": rr.__version__,
        "output": str(output.resolve()),
        "frames": processed,
        "frame_range": [start_frame, start_frame + processed - 1],
        "elapsed_seconds": time.perf_counter() - started,
        "size_bytes": output.stat().st_size,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dataset", type=Path, required=True)
    parser.add_argument("--config", type=Path, default=Path("config"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--rerun-sdk-path", type=Path, required=True)
    parser.add_argument("--start-frame", type=int, default=300)
    parser.add_argument("--frames", type=int, default=300)
    arguments = parser.parse_args()
    report = export(
        arguments.dataset,
        arguments.config,
        arguments.output,
        arguments.rerun_sdk_path,
        arguments.start_frame,
        arguments.frames,
    )
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
