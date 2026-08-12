"""Benchmark tracking speed + quality on real footage.

Extracts N frames from the 4-camera dataset, runs both sync and async trackers,
and reports:
  - Per-frame processing time (ms)
  - Throughput (fps)
  - Points tracked per frame
  - Mean reprojection error (px)
  - Track continuity (how many tracks survive across frames)

Usage:
  cd code/mocap/studio/backend
  uv run python benchmark_tracking.py
"""
import sys, os, json, subprocess, time
from pathlib import Path
import numpy as np
import cv2

sys.path.insert(0, os.path.dirname(__file__))

from mocap_studio.marker_detect import detect_markers
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.sync_tracker import SyncTracker
from mocap_studio.async_tracker import AsyncTracker
from mocap_studio.tracking import CameraState

CONFIG = Path(__file__).resolve().parents[2] / "config"  # code/mocap/config/
DATASET = Path("E:/OneDrive/College/Thesis v2/data/dataset")


def load_cal():
    intr = json.load(open(CONFIG / "camera-intrinsic.json"))
    extr = json.load(open(CONFIG / "camera-extrinsic.json"))
    cameras = {}
    for e in intr:
        c = e["camera_id"]
        ct = CameraState(c, "")
        ct.K = np.array(e["intrinsic_matrix"], dtype=np.float64)
        ct.dist = np.array(e["distortion_coef"], dtype=np.float64)
        cameras[c] = ct
    for e in extr:
        c = e["camera_id"]
        cameras[c].R = np.array(e["R"], dtype=np.float64)
        cameras[c].t = np.array(e["t"], dtype=np.float64)
    return cameras


def extract_frames(frame_idx):
    frames = {}
    for c in range(4):
        path = DATASET / f"calibration1_{c}.avi"
        tmp = f"_bm_{c}.png"
        subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", str(path),
                        "-vf", f"select=eq(n\\,{frame_idx})", "-vframes", "1", tmp],
                       capture_output=True)
        img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
        if img is not None:
            frames[c] = img
        try: os.unlink(tmp)
        except: pass
    return frames


def benchmark_sync(cameras, all_detections, n_frames):
    """Benchmark the sync (spatial) tracker."""
    tracker = SyncTracker()
    times = []
    point_counts = []

    for i in range(n_frames):
        detections = all_detections[i]
        camera_points = {cid: [(m.cx, m.cy) for m in markers]
                         for cid, markers in detections.items() if markers}
        ts = i / 10.0  # 10fps

        t0 = time.perf_counter()
        tracked = tracker.process(camera_points, cameras, ts)
        t1 = time.perf_counter()

        times.append((t1 - t0) * 1000)  # ms
        point_counts.append(len(tracked))

    return times, point_counts


def benchmark_async(cameras, all_detections, n_frames):
    """Benchmark the async (spatiotemporal) tracker."""
    tracker = AsyncTracker(confirmation_hits=1, gate_px=50, ambiguity_margin_px=3)
    times = []
    point_counts = []

    # Seed from ray solver on first frame.
    first_dets = all_detections[0]
    camera_points = {cid: [(m.cx, m.cy) for m in markers]
                     for cid, markers in first_dets.items() if markers}
    seed_pts = reconstruct(camera_points, cameras,
                           intersection_threshold_mm=12.0,
                           cluster_threshold_mm=20.0)
    for rp in seed_pts:
        tracker._create_track(rp.position.copy(), 0, 0.0)
        tracker._tracks[tracker._next_id - 1].confirmed = True
        tracker._tracks[tracker._next_id - 1].hits = 5

    for i in range(n_frames):
        detections = all_detections[i]
        camera_points = {cid: [(m.cx, m.cy) for m in markers]
                         for cid, markers in detections.items() if markers}

        t0 = time.perf_counter()
        all_confirmed = []
        stagger = 0.01
        for j, cam_id in enumerate(sorted(camera_points.keys())):
            cam_ts = i / 10.0 + j * stagger
            confirmed = tracker.update_camera(cam_id, camera_points[cam_id], cameras, cam_ts)
            all_confirmed = confirmed
        t1 = time.perf_counter()

        times.append((t1 - t0) * 1000)
        point_counts.append(len(all_confirmed))

    return times, point_counts


def benchmark_ray_only(cameras, all_detections, n_frames):
    """Benchmark the ray solver alone (no tracker)."""
    times = []
    point_counts = []

    for i in range(n_frames):
        detections = all_detections[i]
        camera_points = {cid: [(m.cx, m.cy) for m in markers]
                         for cid, markers in detections.items() if markers}

        t0 = time.perf_counter()
        results = reconstruct(camera_points, cameras)
        t1 = time.perf_counter()

        times.append((t1 - t0) * 1000)
        point_counts.append(len(results))

    return times, point_counts


def benchmark_detection(cameras, all_frames):
    """Benchmark marker detection alone."""
    times = []
    marker_counts = []
    for i, frames in enumerate(all_frames):
        t0 = time.perf_counter()
        for cam_id, gray in frames.items():
            ct = cameras[cam_id]
            markers = detect_markers(gray, ct.K, ct.dist)
        t1 = time.perf_counter()
        times.append((t1 - t0) * 1000)
        total = 0
        for cam_id, gray in frames.items():
            ct = cameras[cam_id]
            total += len(detect_markers(gray, ct.K, ct.dist))
        marker_counts.append(total)
    return times, marker_counts


def main():
    cameras = load_cal()
    N = 30
    STRIDE = 5

    print(f"Extracting {N} frames (stride={STRIDE}) from 4 cameras...")
    all_frames = []
    all_detections = []
    for i in range(N):
        frame_idx = i * STRIDE
        frames = extract_frames(frame_idx)
        if len(frames) < 2:
            continue
        all_frames.append(frames)
        dets = {}
        for cam_id, gray in frames.items():
            ct = cameras[cam_id]
            markers = detect_markers(gray, ct.K, ct.dist)
            dets[cam_id] = markers
        all_detections.append(dets)

    n = len(all_detections)
    total_markers = sum(len(m) for d in all_detections for m in d.values())
    print(f"  {n} frames, {total_markers} total marker detections "
          f"({total_markers / n:.0f} per frame)")

    print(f"\n{'='*60}")
    print(f"BENCHMARK RESULTS ({n} frames, {total_markers/n:.0f} markers/frame)")
    print(f"{'='*60}")

    # Detection speed.
    det_times, det_counts = benchmark_detection(cameras, all_frames)
    print(f"\nMarker Detection (4 cameras):")
    print(f"  Mean: {np.mean(det_times):.1f}ms  Median: {np.median(det_times):.1f}ms")
    print(f"  P95:  {np.percentile(det_times, 95):.1f}ms  Max: {np.max(det_times):.1f}ms")
    print(f"  Markers/frame: {np.mean(det_counts):.0f}")

    # Ray solver.
    ray_times, ray_counts = benchmark_ray_only(cameras, all_detections, n)
    print(f"\nRay Reconstruction (no tracker):")
    print(f"  Mean: {np.mean(ray_times):.1f}ms  Median: {np.median(ray_times):.1f}ms")
    print(f"  P95:  {np.percentile(ray_times, 95):.1f}ms  Max: {np.max(ray_times):.1f}ms")
    print(f"  Points/frame: {np.mean(ray_counts):.0f}")

    # Sync tracker.
    sync_times, sync_counts = benchmark_sync(cameras, all_detections, n)
    print(f"\nSync Tracker (ray + Kalman):")
    print(f"  Mean: {np.mean(sync_times):.1f}ms  Median: {np.median(sync_times):.1f}ms")
    print(f"  P95:  {np.percentile(sync_times, 95):.1f}ms  Max: {np.max(sync_times):.1f}ms")
    print(f"  Points/frame: {np.mean(sync_counts):.0f} (confirmed tracks)")

    # Async tracker.
    async_times, async_counts = benchmark_async(cameras, all_detections, n)
    print(f"\nAsync Tracker (per-camera Kalman):")
    print(f"  Mean: {np.mean(async_times):.1f}ms  Median: {np.median(async_times):.1f}ms")
    print(f"  P95:  {np.percentile(async_times, 95):.1f}ms  Max: {np.max(async_times):.1f}ms")
    print(f"  Points/frame: {np.mean(async_counts):.0f} (confirmed tracks)")

    # Total pipeline.
    print(f"\n{'='*60}")
    print(f"TOTAL PIPELINE (detection + tracking)")
    print(f"{'='*60}")
    for name, track_times, track_counts in [
        ("Sync", sync_times, sync_counts),
        ("Async", async_times, async_counts),
    ]:
        total_times = [d + t for d, t in zip(det_times, track_times)]
        fps = 1000.0 / np.mean(total_times) if np.mean(total_times) > 0 else 0
        print(f"\n{name}:")
        print(f"  Detection + Track: {np.mean(total_times):.1f}ms/frame")
        print(f"  Throughput: {fps:.1f} fps")
        print(f"  Tracks/frame: {np.mean(track_counts):.0f}")
        print(f"  Max latency: {np.max(total_times):.1f}ms")


if __name__ == "__main__":
    main()
