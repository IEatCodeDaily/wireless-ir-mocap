"""playback.py — play recorded footage through the tracking pipeline.

Feeds the 4-camera calibration AVI files through the production tracking
pipeline (marker detection → epipolar association → DLT triangulation),
recording all results to CSV + Rerun .rrd.

This is the "historical visualization" pipeline — it processes existing
footage for analysis, not live data.

Usage from API:
  POST /api/playback/start  → starts processing the footage files
  GET  /api/playback/status → current frame / total / status
  GET  /api/playback/recording → path to the .rrd file
"""
from __future__ import annotations

import asyncio
import json
import logging
import os
import subprocess
import time
from pathlib import Path
from typing import Optional

import cv2
import numpy as np

from . import config_io
from .marker_detect import detect_markers
from .tracking import CameraState
from .ray_reconstruction import reconstruct as ray_reconstruct
from .sync_tracker import SyncTracker
from .async_tracker import AsyncTracker
from .recording import CSVRecorder, RerunRecorder
from .ws import hub

logger = logging.getLogger(__name__)

DATASET_DIR = Path("E:/OneDrive/College/Thesis v2/data/dataset")


class PlaybackEngine:
    """Processes recorded footage through the tracking pipeline."""

    def __init__(self):
        self._running = False
        self._task: Optional[asyncio.Task] = None
        self._current_frame = 0
        self._total_frames = 0
        self._csv = CSVRecorder()
        self._rerun = RerunRecorder()
        self._fps: float = 10.0
        self._sync_tracker: Optional[SyncTracker] = None
        self._async_tracker: Optional[AsyncTracker] = None
        self._mode: str = "synced"

    @property
    def running(self) -> bool: return self._running
    @property
    def current_frame(self) -> int: return self._current_frame
    @property
    def total_frames(self) -> int: return self._total_frames
    @property
    def recording_path(self) -> Optional[str]: return self._rerun.path
    @property
    def csv_path(self) -> Optional[Path]: return self._csv.path

    async def start(self, max_frames: int = 0, stride: int = 1, mode: str = "synced") -> bool:
        """Start processing footage.

        mode: "synced" (spatial ray reconstruction + Kalman) or
              "async" (per-camera Kalman update, staggered timestamps).
        """
        if self._running:
            return True

        # Find video files.
        videos = {}
        for cam_id in range(4):
            path = DATASET_DIR / f"calibration1_{cam_id}.avi"
            if path.exists():
                videos[cam_id] = str(path)
        if len(videos) < 2:
            logger.error("need ≥2 video files in %s", DATASET_DIR)
            return False

        # Get frame count via ffprobe (cv2 can't open the PNG-AVI codec).
        result = subprocess.run(
            ["ffprobe", "-v", "error", "-select_streams", "v:0",
             "-count_packets", "-show_entries", "stream=nb_read_packets",
             "-of", "csv=p=0", videos[0]],
            capture_output=True, text=True, timeout=15,
        )
        try:
            self._total_frames = int(result.stdout.strip())
        except ValueError:
            self._total_frames = 5000  # fallback
        if max_frames > 0:
            self._total_frames = min(self._total_frames, max_frames * stride)

        # Load calibration.
        intrinsics = {e["camera_id"]: e for e in config_io.read_intrinsics()}
        extrinsics = {e["camera_id"]: e for e in config_io.read_extrinsics()}

        # Start recording.
        self._csv.start("footage")
        self._rerun.start("footage")
        self._rerun.log_cameras(intrinsics, extrinsics)

        self._mode = mode
        # Create the right tracker.
        if mode == "synced":
            self._sync_tracker = SyncTracker()
            self._async_tracker = None
        else:
            self._sync_tracker = None
            self._async_tracker = AsyncTracker()

        self._running = True
        self._current_frame = 0
        self._task = asyncio.create_task(self._process(videos, intrinsics, extrinsics, stride))
        return True

    async def stop(self) -> None:
        self._running = False
        if self._task:
            self._task.cancel()
            try: await self._task
            except asyncio.CancelledError: pass
        self._csv.stop()
        self._rerun.stop()

    async def _process(self, videos: dict, intrinsics: dict, extrinsics: dict, stride: int):
        """Main processing loop — ray-intersection reconstruction per frame.

        Uses the ray-intersection solver for robust 3D reconstruction:
        cast rays → find intersections → cluster → filter by min cameras.
        """
        cameras = {}
        for cam_id in videos:
            ct = CameraState(camera_id=cam_id, ip="")
            if cam_id in intrinsics:
                ct.K = np.array(intrinsics[cam_id]["intrinsic_matrix"], dtype=np.float64)
                ct.dist = np.array(intrinsics[cam_id]["distortion_coef"], dtype=np.float64)
            if cam_id in extrinsics:
                ct.R = np.array(extrinsics[cam_id]["R"], dtype=np.float64)
                ct.t = np.array(extrinsics[cam_id]["t"], dtype=np.float64)
            cameras[cam_id] = ct

        frame_idx = 0
        while self._running and frame_idx < self._total_frames:
            try:
                # Extract this frame from each camera via ffmpeg.
                frames = await asyncio.to_thread(self._extract_frames, videos, frame_idx)
                if len(frames) < 2:
                    frame_idx += stride
                    continue

                # Detect markers.
                detections = {}
                det_2d_for_rr = {}
                for cam_id, gray in frames.items():
                    ct = cameras[cam_id]
                    markers = detect_markers(gray, ct.K, ct.dist)
                    detections[cam_id] = markers
                    if markers:
                        det_2d_for_rr[cam_id] = np.array(
                            [[m.cx, m.cy] for m in markers], dtype=np.float32)

                # Detect markers → 2D points.
                camera_points = {}
                for cam_id, markers in detections.items():
                    if markers:
                        camera_points[cam_id] = [(m.cx, m.cy) for m in markers]

                # Dispatch to the right tracker.
                points_3d = []
                per_views = []
                per_rmses = []
                frame_ts = frame_idx / 10.0  # simulate 10fps timestamps

                if self._mode == "synced" and self._sync_tracker:
                    # SYNCED: ray reconstruction + spatial Kalman tracking.
                    tracked = self._sync_tracker.process(camera_points, cameras, frame_ts)
                    for tid, pos, conf in tracked:
                        points_3d.append(pos.tolist())
                        per_views.append(0)
                        per_rmses.append(conf)

                elif self._mode == "async" and self._async_tracker:
                    # ASYNC: on the first frame, seed tracks using ray
                    # reconstruction (gives accurate 3D positions). On
                    # subsequent frames, feed each camera one at a time
                    # with staggered timestamps — the Kalman filter
                    # handles cross-camera association.
                    if frame_idx == 0:
                        # Seed from ray solver.
                        seed_pts = ray_reconstruct(camera_points, cameras)
                        for rp in seed_pts:
                            self._async_tracker._create_track(
                                rp.position.copy(), 0, frame_ts)
                            self._async_tracker._tracks[
                                self._async_tracker._next_id - 1].confirmed = True
                            self._async_tracker._tracks[
                                self._async_tracker._next_id - 1].hits = 5
                        all_confirmed = [(t.track_id, t.position.copy(), 1.0)
                                         for t in self._async_tracker._tracks.values()
                                         if t.confirmed]
                    else:
                        stagger = 0.01  # 10ms between cameras
                        all_confirmed = []
                        for i, cam_id in enumerate(sorted(camera_points.keys())):
                            cam_ts = frame_ts + i * stagger
                            confirmed = self._async_tracker.update_camera(
                                cam_id, camera_points[cam_id], cameras, cam_ts)
                            all_confirmed = confirmed
                    for tid, pos, conf in all_confirmed:
                        points_3d.append(pos.tolist())
                        per_views.append(0)
                        per_rmses.append(conf)

                else:
                    # Fallback: raw ray reconstruction (no tracker).
                    if len(camera_points) >= 2:
                        results = ray_reconstruct(camera_points, cameras)
                        for r in results:
                            points_3d.append(r.position.tolist())
                            per_views.append(r.n_cameras)
                            per_rmses.append(r.reproj_rmse)

                # Record CSV first (always succeeds), then Rerun.
                ts = time.time()
                cam_imgs = {cid: gray for cid, gray in frames.items()}
                if points_3d:
                    self._csv.record(points_3d, per_views, per_rmses,
                                     "playback", len(detections))
                # Rerun logging — wrap in try/except so a Rerun API issue
                # doesn't lose the CSV data.
                try:
                    self._rerun.log_frame(ts, cam_imgs, det_2d_for_rr,
                                          points_3d if points_3d else None,
                                          per_rmses if per_rmses else None,
                                          mode=self._mode,
                                          n_cameras=len(detections))
                except Exception as e:
                    logger.debug("rerun log_frame error: %s", e)

                # Progress via websocket.
                self._current_frame = frame_idx
                await hub.send_calibration("all", "playback",
                                           frame=frame_idx,
                                           total=self._total_frames,
                                           n_points=len(points_3d) if points_3d else 0)

                frame_idx += stride
                await asyncio.sleep(0.01)  # yield to event loop

            except asyncio.CancelledError:
                break
            except Exception as e:
                logger.exception("playback error at frame %d: %s", frame_idx, e)
                frame_idx += stride

        self._running = False
        await hub.send_calibration("all", "playback_done",
                                   recording=self._rerun.path,
                                   csv=str(self._csv.path) if self._csv.path else "")
        self._csv.stop()
        self._rerun.stop()
        logger.info("playback complete: %s", self._rerun.path)

    def _extract_frames(self, videos: dict, frame_idx: int) -> dict[int, np.ndarray]:
        """Extract one frame from each video using ffmpeg."""
        frames = {}
        for cam_id, path in videos.items():
            tmp = f"_pb_cam{cam_id}.png"
            subprocess.run(
                ["ffmpeg", "-y", "-v", "error", "-i", path,
                 "-vf", f"select=eq(n\\,{frame_idx})", "-vframes", "1", tmp],
                capture_output=True, timeout=10,
            )
            img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
            if img is not None:
                frames[cam_id] = img
            try: os.unlink(tmp)
            except: pass
        return frames

    def _associate(self, detections, cameras):
        """Epipolar association + DLT triangulation. Returns (points, views, rmses)."""
        cam_ids = [c for c in detections if detections[c]]
        if len(cam_ids) < 2:
            return [], [], []

        all_points = []
        for ca, cb in combinations(cam_ids, 2):
            ma, mb = detections[ca], detections[cb]
            if not ma or not mb: continue
            cta, ctb = cameras[ca], cameras[cb]
            F = fundamental_matrix(cta.K, cta.R, cta.t, ctb.K, ctb.R, ctb.t)

            costs = np.full((len(ma), len(mb)), 1e6)
            for i in range(len(ma)):
                for j in range(len(mb)):
                    d = symmetric_epipolar_distance(
                        np.array([ma[i].cx, ma[i].cy]),
                        np.array([mb[j].cx, mb[j].cy]), F)
                    if d <= EPIPOLAR_GATE_PX: costs[i, j] = d

            rows, cols = linear_sum_assignment(costs)
            for r, c in zip(rows, cols):
                if costs[r, c] > EPIPOLAR_GATE_PX: continue
                rs, cs_ = np.sort(costs[r, :]), np.sort(costs[:, c])
                if len(rs) > 1 and rs[1]-rs[0] < AMBIGUITY_MARGIN_PX: continue
                if len(cs_) > 1 and cs_[1]-cs_[0] < AMBIGUITY_MARGIN_PX: continue

                obs = [(ca, np.array([ma[r].cx, ma[r].cy]), 0.0),
                       (cb, np.array([mb[c].cx, mb[c].cy]), 0.0)]
                pt = triangulate_dlt(obs, cameras, 0.0)
                if pt is None: continue

                for cc in cam_ids:
                    if cc in (ca, cb) or not detections[cc]: continue
                    ctc = cameras[cc]
                    Xc = ctc.R @ pt + ctc.t
                    if Xc[2] <= 1e-6: continue
                    proj = (ctc.K @ Xc)[:2] / Xc[2]
                    ds = [np.linalg.norm(proj - np.array([m.cx, m.cy]))
                          for m in detections[cc]]
                    bj = int(np.argmin(ds))
                    if ds[bj] <= EPIPOLAR_GATE_PX * 2:
                        obs.append((cc, np.array([detections[cc][bj].cx,
                                                  detections[cc][bj].cy]), 0.0))

                pt = triangulate_dlt(obs, cameras, 0.0)
                if pt is None: continue
                errs = reprojection_errors(pt, obs, cameras, 0.0)
                fe = errs[np.isfinite(errs)]
                if len(fe) == 0: continue
                rmse = float(np.sqrt(np.mean(fe**2)))
                if rmse > 30.0: continue
                if any(np.linalg.norm(pt - p) < 20.0 for p, _, _ in all_points): continue
                all_points.append((pt, len(obs), rmse))

        points = [p[0].tolist() for p in all_points]
        views = [p[1] for p in all_points]
        rmses = [p[2] for p in all_points]
        return points, views, rmses


engine = PlaybackEngine()
