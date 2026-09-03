#!/usr/bin/env python3
"""Convert a Studio MCAP centroid recording to a Rerun .rrd for visual debugging.

Feeds every recorded MocapCentroidFrameV1 message into Rerun:
  - per-camera 2D marker scatter (world/2D/cam{N})
  - per-camera timing scalars (frame_ready/detection/preprocess µs)
  - optional 3D triangulated points (world/3d) when calibration is supplied
    via --config-dir (camera-intrinsic.json + camera-extrinsic.json), using
    the project's own irtracking.world.triangulate_correspondences solver.

Usage:
  python mcap_to_rerun.py session.mcap --out session.rrd
  python mcap_to_rerun.py session.mcap --out session.rrd \
      --config-dir ../config
Then view with `rerun session.rrd`.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from mcap.reader import make_reader

RERUN_VERSION = "0.37.0"
MARKER_COLOR = [255, 245, 200, 255]
POINT3D_COLOR = [80, 220, 255, 255]


def _load_rerun(sdk_path: Path | None):
    if sdk_path is None:
        import rerun as rr
    else:
        # A --target installation of rerun-sdk uses a .pth file containing
        # "rerun_sdk". Reproduce that path addition without touching the
        # project environment (same trick as scripts/export_rerun.py).
        sys.path.insert(0, str(sdk_path / "rerun_sdk"))
        sys.path.append(str(sdk_path))
        import rerun as rr
    if rr.__version__ != RERUN_VERSION:
        raise RuntimeError(f"Expected Rerun {RERUN_VERSION}, found {rr.__version__}")
    return rr


def _iter_centroid_messages(mcap_path: Path):
    """Yield (log_time_ns, record dict) for every MocapCentroidFrameV1 message."""
    with open(mcap_path, "rb") as stream:
        reader = make_reader(stream)
        for schema, channel, message in reader.iter_messages():
            if schema is None or channel.message_encoding != "json":
                continue
            if "CentroidFrame" not in schema.name:
                continue
            yield message.log_time, json.loads(message.data.decode("utf-8"))


def _load_calibration(config_dir: Path):
    from irtracking.params import CameraParamsManager

    manager = CameraParamsManager(config_dir=config_dir)
    return manager.intrinsic, manager.extrinsic


def _triangulate_frame(
    latest_by_cam: dict[int, list[dict]],
    intrinsic: dict,
    extrinsic: dict,
    max_markers: int,
    reproj_thresh: float,
) -> list:
    """Triangulate the current frame using the project's own solver.

    The solver indexes a correspondence row by position in
    `list(intrinsics.keys())` (sorted camera ids), so build the row that way.
    Greedy first-marker-per-camera pairing — right for a single-marker wand;
    multi-marker association stays in the live estimator.
    """
    from irtracking.world import triangulate_correspondences

    cam_keys = sorted(intrinsic.keys())
    have = [c for c in cam_keys if latest_by_cam.get(c) and c in extrinsic]
    if len(have) < 2:
        return []
    row: list = [None] * len(cam_keys)
    for c in have:
        row[cam_keys.index(c)] = np_column(
            [[m["x"], m["y"]] for m in latest_by_cam[c][:max_markers]]
        )
    return triangulate_correspondences(
        [row], intrinsic, extrinsic, reproj_thresh=reproj_thresh
    )


def np_column(rows: list) -> object:
    import numpy as np

    return np.array(rows, dtype=np.float64)


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Convert a Studio MCAP centroid recording to a Rerun .rrd"
    )
    ap.add_argument("mcap", type=Path, help="MCAP recording from Studio")
    ap.add_argument("--out", type=Path, required=True, help="output .rrd path")
    ap.add_argument(
        "--config-dir",
        type=Path,
        default=None,
        help="dir with camera-intrinsic.json/camera-extrinsic.json for 3D triangulation",
    )
    ap.add_argument(
        "--max-markers",
        type=int,
        default=1,
        help="markers per camera used for triangulation (default 1 = single wand)",
    )
    ap.add_argument("--reproj-thresh", type=float, default=10.0)
    ap.add_argument(
        "--rerun-sdk-path",
        type=Path,
        default=None,
        help="optional rerun-sdk --target install dir (see export_rerun.py)",
    )
    args = ap.parse_args()

    rr = _load_rerun(args.rerun_sdk_path)

    intrinsic = extrinsic = None
    if args.config_dir is not None:
        intrinsic, extrinsic = _load_calibration(args.config_dir)
        if not extrinsic:
            print(
                "warning: no extrinsics in config dir; 2D-only replay",
                file=sys.stderr,
            )
            intrinsic = extrinsic = None

    rr.init("mocap-replay", spawn=False)
    rr.save(str(args.out))

    n_msgs = 0
    n_3d = 0
    t0 = None
    latest_by_cam: dict[int, list[dict]] = {}
    for log_time, rec in _iter_centroid_messages(args.mcap):
        if t0 is None:
            t0 = log_time
        rr.set_time("recording", timestamp=(log_time - t0) / 1e9)
        cam = int(rec["camera_id"])
        markers = rec.get("markers", [])
        if markers:
            rr.log(
                f"world/2D/cam{cam}",
                rr.Points2D(
                    [[float(m["x"]), float(m["y"])] for m in markers],
                    colors=MARKER_COLOR,
                    radii=2.0,
                ),
            )
            rr.log(
                f"timings/cam{cam}/frame_ready_us",
                rr.Scalars(float(rec.get("frame_ready_us", 0))),
            )
            rr.log(
                f"timings/cam{cam}/detection_us",
                rr.Scalars(float(rec.get("detection_us", 0))),
            )
            rr.log(
                f"timings/cam{cam}/preprocess_us",
                rr.Scalars(float(rec.get("preprocess_us", 0))),
            )
        latest_by_cam[cam] = markers
        n_msgs += 1

        if intrinsic is not None and extrinsic:
            points = _triangulate_frame(
                latest_by_cam, intrinsic, extrinsic, args.max_markers, args.reproj_thresh
            )
            if points:
                rr.log(
                    "world/3d",
                    rr.Points3D(
                        [[p.x, p.y, p.z] for p in points],
                        colors=POINT3D_COLOR,
                        radii=0.004,
                    ),
                )
                n_3d += len(points)

    print(f"converted {n_msgs} centroid frames -> {args.out} ({n_3d} 3D points)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
