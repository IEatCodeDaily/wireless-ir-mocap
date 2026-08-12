"""tracking.py — production-grade live tracking using irtracking's proven tracker.

Uses SpatiotemporalMarkerTracker directly from irtracking/association.py:
  - Persistent Kalman tracks (constant-velocity, 6D state [x,y,z,vx,vy,vz])
  - Hungarian assignment with adaptive gating + ambiguity rejection
  - Multi-view DLT triangulation (eigh-based, motion-compensated)
  - Epipolar bootstrapping for new tracks (needs ≥3 views)
  - Coast/delete for occluded markers (0.25s timeout)
  - Optional constellation matching for known rigid bodies

Two capture modes:
  SYNCED: all cameras grab simultaneously, same timestamp.
  ASYNC:  cameras grab staggered, each frame has its own timestamp.
          The tracker's motion compensation aligns them temporally.

The tracker is STATEFUL — it maintains tracks across frames, so consecutive
frames get proper prediction→assign→update cycles. This is what makes it
robust against occlusion and cross-matching.
"""
from __future__ import annotations

import asyncio
import logging
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Optional

import numpy as np

from . import config_io
from .marker_detect import detect_markers

logger = logging.getLogger(__name__)

# Add irtracking to path so we can import the production tracker.
# mocap_studio -> backend -> studio -> mocap (code/mocap/ contains irtracking/)
_MOCAP_ROOT = Path(__file__).resolve().parents[3]  # code/mocap/
if str(_MOCAP_ROOT) not in sys.path:
    sys.path.insert(0, str(_MOCAP_ROOT))

from irtracking.association import SpatiotemporalMarkerTracker, AssociationConfig
from irtracking.params import IntrinsicParams, ExtrinsicParams


@dataclass
class CameraState:
    camera_id: int
    ip: str
    reader: Optional[object] = None
    writer: Optional[object] = None
    width: int = 0
    height: int = 0
    K: np.ndarray = field(default_factory=lambda: np.eye(3))
    dist: np.ndarray = field(default_factory=lambda: np.zeros(5))
    R: np.ndarray = field(default_factory=lambda: np.eye(3))
    t: np.ndarray = field(default_factory=lambda: np.zeros(3))


class TrackingEngine:
    """Live tracking using the production SpatiotemporalMarkerTracker."""

    def __init__(self):
        self._cameras: dict[int, CameraState] = {}
        self._running = False
        self._mode: str = "synced"
        self._stagger_ms: float = 30.0
        self._target_fps: float = 15.0
        self._task: Optional[asyncio.Task] = None
        self._tracker: Optional[SpatiotemporalMarkerTracker] = None
        self._intrinsics: dict[int, IntrinsicParams] = {}
        self._extrinsics: dict[int, ExtrinsicParams] = {}
        self._clock_models: dict[int, tuple[float, float]] = {}

    @property
    def running(self) -> bool: return self._running
    @property
    def mode(self) -> str: return self._mode

    def setup_cameras(self, cameras: list[tuple[int, str]]) -> None:
        intr_raw = {e["camera_id"]: e for e in config_io.read_intrinsics()}
        ext_raw = {e["camera_id"]: e for e in config_io.read_extrinsics()}
        self._cameras.clear()
        self._intrinsics.clear()
        self._extrinsics.clear()
        for cam_id, ip in cameras:
            ct = CameraState(camera_id=cam_id, ip=ip)
            if cam_id in intr_raw:
                ct.K = np.array(intr_raw[cam_id]["intrinsic_matrix"], dtype=np.float64)
                ct.dist = np.array(intr_raw[cam_id]["distortion_coef"], dtype=np.float64)
                self._intrinsics[cam_id] = IntrinsicParams(
                    matrix=ct.K.copy(), distortion=ct.dist.copy())
            if cam_id in ext_raw:
                ct.R = np.array(ext_raw[cam_id]["R"], dtype=np.float64)
                ct.t = np.array(ext_raw[cam_id]["t"], dtype=np.float64)
                self._extrinsics[cam_id] = ExtrinsicParams(
                    R=ct.R.copy(), t=ct.t.copy())
            self._cameras[cam_id] = ct
        # Create the production tracker.
        self._tracker = SpatiotemporalMarkerTracker()

    def set_mode(self, mode: str, stagger_ms: float = 30.0, fps: float = 15.0) -> None:
        self._mode = mode
        self._stagger_ms = stagger_ms
        self._target_fps = fps

    def update_clock_model(self, cam_id: int, slope: float, offset: float) -> None:
        self._clock_models[cam_id] = (slope, offset)

    def _hub_time(self, cam_id: int, local_time: float) -> float:
        model = self._clock_models.get(cam_id)
        if model:
            return model[0] * local_time + model[1]
        return local_time

    async def start(self, cameras: list[tuple[int, str]], mode: str = "synced") -> bool:
        if self._running:
            return True
        self.setup_cameras(cameras)
        self.set_mode(mode)
        from .tcp_stream import open_stream
        for ct in self._cameras.values():
            try:
                ct.reader, ct.writer, ct.width, ct.height = await open_stream(ct.ip, 8080)
                logger.info("tracking: stream open to cam %d (%s)", ct.camera_id, ct.ip)
            except Exception as e:
                logger.error("tracking: failed to open cam %d: %s", ct.camera_id, e)
                await self.stop()
                return False
        self._running = True
        self._task = asyncio.create_task(self._loop())
        logger.info("tracking started: mode=%s cameras=%d", mode, len(self._cameras))
        from .ws import hub
        await hub.send_calibration("all", "tracking_started",
                                   mode=mode, cameras=list(self._cameras.keys()))
        return True

    async def stop(self) -> None:
        self._running = False
        if self._task:
            self._task.cancel()
            try: await self._task
            except asyncio.CancelledError: pass
            self._task = None
        for ct in self._cameras.values():
            if ct.writer:
                ct.writer.close()
                try: await ct.writer.wait_closed()
                except Exception: pass
                ct.writer = None; ct.reader = None
        from .ws import hub
        await hub.send_calibration("all", "tracking_stopped")

    async def _loop(self) -> None:
        from .tcp_stream import _read_frame
        from .ws import hub
        interval = 1.0 / self._target_fps if self._target_fps > 0 else 0
        while self._running:
            try:
                if self._mode == "synced":
                    camera_points, camera_timestamps = await self._grab_synced()
                else:
                    camera_points, camera_timestamps = await self._grab_async()

                if len(camera_points) >= 2 and self._tracker:
                    # Run the production tracker.
                    points_3d, diagnostics = await asyncio.to_thread(
                        self._tracker.update,
                        camera_points,
                        self._intrinsics,
                        self._extrinsics,
                        camera_timestamps,
                    )
                    if points_3d:
                        pts = [[p.x, p.y, p.z] for p in points_3d]
                        confs = [p.confidence for p in points_3d]
                        await hub.send_calibration("all", "track",
                            points=pts, confidences=confs,
                            n_tracks=len(points_3d),
                            n_cams=len(camera_points),
                            timestamp=time.time())
            except asyncio.CancelledError:
                break
            except Exception as e:
                logger.exception("tracking loop error: %s", e)
            if interval:
                await asyncio.sleep(interval)

    async def _grab_synced(self) -> tuple[dict, dict]:
        """Grab one frame from each camera simultaneously."""
        from .tcp_stream import _read_frame
        async def grab_one(ct: CameraState):
            try:
                frame = await _read_frame(ct.reader, ct.width, ct.height)
                if frame is None or frame.gray is None:
                    return ct.camera_id, None, None
                markers = detect_markers(frame.gray, ct.K, ct.dist)
                ts = self._hub_time(ct.camera_id, time.time())
                pts = np.array([[m.cx, m.cy] for m in markers], dtype=np.float64) if markers else np.empty((0, 2))
                return ct.camera_id, pts, ts
            except Exception as e:
                logger.warning("grab cam %d failed: %s", ct.camera_id, e)
                return ct.camera_id, None, None

        results = await asyncio.gather(*[grab_one(ct) for ct in self._cameras.values()])
        camera_points = {cid: pts for cid, pts, _ in results if pts is not None}
        camera_timestamps = {cid: ts for cid, _, ts in results if ts is not None}
        return camera_points, camera_timestamps

    async def _grab_async(self) -> tuple[dict, dict]:
        """Grab one frame from each camera, staggered."""
        from .tcp_stream import _read_frame
        camera_points = {}
        camera_timestamps = {}
        for i, ct in enumerate(self._cameras.values()):
            if i > 0 and self._stagger_ms > 0:
                await asyncio.sleep(self._stagger_ms / 1000.0)
            try:
                frame = await _read_frame(ct.reader, ct.width, ct.height)
                if frame is None or frame.gray is None:
                    continue
                markers = detect_markers(frame.gray, ct.K, ct.dist)
                ts = self._hub_time(ct.camera_id, time.time())
                pts = np.array([[m.cx, m.cy] for m in markers], dtype=np.float64) if markers else np.empty((0, 2))
                camera_points[ct.camera_id] = pts
                camera_timestamps[ct.camera_id] = ts
            except Exception as e:
                logger.warning("async grab cam %d failed: %s", ct.camera_id, e)
        return camera_points, camera_timestamps


# Also provide a stateless track function for the playback engine.
def track_frame_sets(
    frame_sets: list[dict[int, np.ndarray]],
    cameras: dict[int, CameraState],
    timestamps: list[dict[int, float]] | None = None,
) -> list[list[tuple[float, float, float, float]]]:
    """Process a sequence of per-camera detection sets through the tracker.

    frame_sets: [{cam_id: Nx2 array of 2D points}, ...] one per time step.
    Returns [[(x, y, z, confidence), ...], ...] — tracked 3D points per step.

    This is STATEFUL: the tracker maintains Kalman tracks across the sequence,
    so it handles occlusion, cross-matching rejection, and track continuity.
    """
    intrinsics = {cid: IntrinsicParams(matrix=ct.K.copy(), distortion=ct.dist.copy())
                  for cid, ct in cameras.items()}
    extrinsics = {cid: ExtrinsicParams(R=ct.R.copy(), t=ct.t.copy())
                  for cid, ct in cameras.items()}

    tracker = SpatiotemporalMarkerTracker()
    results = []
    for i, camera_points in enumerate(frame_sets):
        if timestamps and i < len(timestamps):
            cam_ts = timestamps[i]
        else:
            t = float(i) / 10.0  # default 10fps
            cam_ts = {cid: t for cid in camera_points}

        points_3d, diag = tracker.update(camera_points, intrinsics, extrinsics, cam_ts)
        results.append([(p.x, p.y, p.z, p.confidence) for p in points_3d])
    return results


engine = TrackingEngine()
