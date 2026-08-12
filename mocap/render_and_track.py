"""Render realistic IR camera footage for multiple scenarios → detect → track → Rerun.

Scenarios:
  1. 3D asymmetric rig (8 markers) — single calibration rig
  2. Mixed objects (2 drones + wand = 11 markers) — multi-object tracking
  3. Dense swarm (20 markers) — stress test
  4. Flat 2D grid (15 markers) — ambiguous constellation

Each scenario: 120fps, 20s total = 2400 frames
  - 0-5s (600 frames): stationary (rig at center)
  - 5-20s (1800 frames): moving (figure-8 + rotation)

Output per scenario:
  - Rendered IR frames per camera: experiments/outputs/rendered/{scenario}/cam_{0-3}/frame_XXXX.png
  - One comprehensive .rrd: experiments/outputs/rendered/{scenario}/tracking.rrd
"""
import json, sys, os, time, math
from pathlib import Path
from collections import defaultdict
import numpy as np
import cv2
import rerun as rr

os.chdir(Path(__file__).parent)
MOCAP = Path(".").resolve()
sys.path.insert(0, str(MOCAP))
sys.path.insert(0, str(MOCAP / "studio" / "backend"))

from irtracking.association import SpatiotemporalMarkerTracker, AssociationConfig
from irtracking.params import IntrinsicParams, ExtrinsicParams
from mocap_studio.marker_detect import detect_markers
from mocap_studio.tracking import CameraState

SIM = MOCAP.parent / "simulation"
OUT = MOCAP.parents[1] / "experiments" / "outputs" / "rendered"
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])

FPS = 120
DT = 1.0 / FPS
N_STATIONARY = 600       # 5s @ 120fps
N_MOVING = 1800          # 15s @ 120fps
N_TOTAL = N_STATIONARY + N_MOVING  # 2400 frames = 20s
# For tracking, process every Nth frame to keep it fast.
TRACK_STRIDE = 6  # process every 6th frame → 20fps tracking
NOISE_SIGMA = 1.0

TRACKER_CONFIG = AssociationConfig(
    epipolar_gate_px=5.0,
    bootstrap_reprojection_gate_px=5.0,
    minimum_bootstrap_views=2,
    confirmation_hits=1,
    maximum_coast_seconds=0.5,
    maximum_missed_updates=20,
    ambiguity_margin_px=1.5,
    track_reprojection_gate_px=14.0,
)


def load_cameras():
    meta = json.loads((SIM / "ground_truth_metadata.json").read_text())
    intr, extr, cams = {}, {}, {}
    for i, (name, info) in enumerate(meta["cameras"].items()):
        wm = np.array(info["world_matrix_row_major"]).reshape(4, 4)
        R = BLENDER_TO_CV @ wm[:3, :3].T
        t = BLENDER_TO_CV @ (-wm[:3, :3].T @ wm[:3, 3])
        K = np.array([[info["intrinsics_px"]["fx"], 0, info["intrinsics_px"]["cx"]],
                      [0, info["intrinsics_px"]["fy"], info["intrinsics_px"]["cy"]], [0, 0, 1]])
        cid = i
        intr[cid] = IntrinsicParams(matrix=K, distortion=np.zeros(5))
        extr[cid] = ExtrinsicParams(R=R, t=t * 1000)
        ct = CameraState(cid, "")
        ct.K, ct.dist, ct.R, ct.t = K.copy(), np.zeros(5), R.copy(), t * 1000
        cams[cid] = ct
    return intr, extr, cams


def project(markers_m, cams):
    dets = {}
    for cid, ct in cams.items():
        pts_mm = markers_m * 1000
        obs = []
        for pt in pts_mm:
            Xc = ct.R @ pt + ct.t
            if Xc[2] <= 1e-6: continue
            p = (ct.K @ Xc)[:2] / Xc[2]
            if 0 <= p[0] < 640 and 0 <= p[1] < 480:
                obs.append([float(p[0]), float(p[1])])
        dets[cid] = np.array(obs, dtype=np.float64) if obs else np.empty((0, 2))
    return dets


def render_ir_frame(detections_2d, shape=(480, 640)):
    """Render a realistic IR camera frame: Gaussian glow blobs on noisy black."""
    img = np.zeros(shape, dtype=np.float32)
    for x, y in detections_2d:
        # Gaussian blob: 15x15 kernel, sigma=3
        cx, cy = int(round(x)), int(round(y))
        for dy in range(-8, 9):
            for dx in range(-8, 9):
                px, py = cx + dx, cy + dy
                if 0 <= px < shape[1] and 0 <= py < shape[0]:
                    dist2 = dx*dx + dy*dy
                    val = 255.0 * math.exp(-dist2 / (2 * 3.0**2))
                    img[py, px] = max(img[py, px], val)
    # Add sensor noise.
    rng = np.random.default_rng(int(time.time()) & 0xFFFF)
    img += rng.normal(0, 2.0, shape)
    return np.clip(img, 0, 255).astype(np.uint8)


def generate_trajectory(base_markers, n_total, n_stationary, fps=120):
    """Stationary for n_stationary frames, then figure-8 + rotation."""
    frames = []
    for i in range(n_total):
        t = i / fps
        if i < n_stationary:
            # Stationary at center.
            offset = np.zeros(3)
            angle = 0.0
            tilt = 0.0
        else:
            # Moving phase.
            mt = (i - n_stationary) / fps  # time since movement started
            # Figure-8 in XY.
            offset = np.array([
                0.4 * math.sin(2 * math.pi * 0.08 * mt),
                0.25 * math.sin(math.pi * 0.08 * mt),
                0.08 * math.sin(0.15 * mt),
            ])
            # Slow Z-axis rotation.
            angle = 0.15 * mt
            # Slight tilt oscillation.
            tilt = 0.08 * math.sin(0.1 * mt)

        Rz = np.array([[math.cos(angle), -math.sin(angle), 0],
                       [math.sin(angle), math.cos(angle), 0],
                       [0, 0, 1]])
        Rx = np.array([[1, 0, 0],
                       [0, math.cos(tilt), -math.sin(tilt)],
                       [0, math.sin(tilt), math.cos(tilt)]])
        moved = (Rx @ Rz @ base_markers.T).T + offset
        frames.append(moved)
    return frames


def score(reconstructed, gt_mm, tol=50):
    tp, fp, matched = 0, 0, set()
    for pt in reconstructed:
        best_d, best_i = float("inf"), -1
        for i, gt in enumerate(gt_mm):
            if i in matched: continue
            d = np.linalg.norm(pt - gt)
            if d < best_d: best_d, best_i = d, i
        if best_i >= 0 and best_d < tol:
            tp += 1; matched.add(best_i)
        else:
            fp += 1
    return tp, fp, len(gt_mm) - tp


SCENARIOS = {
    "3d_asymmetric_8": {
        "markers": np.array([
            [-0.26,-0.15,0.00],[0.23,-0.13,0.03],[0.10,0.22,0.01],
            [-0.08,0.05,0.29],[0.17,0.06,0.13],[-0.24,0.20,0.18],
            [0.28,0.16,0.25],[0.02,-0.25,0.35],
        ], dtype=float),
        "objects": {"rig": np.array([
            [-0.26,-0.15,0.00],[0.23,-0.13,0.03],[0.10,0.22,0.01],
            [-0.08,0.05,0.29],[0.17,0.06,0.13],[-0.24,0.20,0.18],
            [0.28,0.16,0.25],[0.02,-0.25,0.35],
        ], dtype=float) * 1000},
    },
    "mixed_objects_11": {
        "markers": np.array([
            [0,0,0],[0.15,0,0],[0.075,0.13,0],[0.075,0.065,0.1],
            [-0.5,0.3,0.2],[-0.35,0.3,0.2],[-0.425,0.43,0.2],[-0.425,0.365,0.3],
            [0.3,-0.3,0.1],[0.6,-0.3,0.1],[0.3,-0.3,0.3],
        ], dtype=float),
        "objects": {
            "drone1": np.array([[0,0,0],[0.15,0,0],[0.075,0.13,0],[0.075,0.065,0.1]]) * 1000,
            "drone2": np.array([[-0.5,0.3,0.2],[-0.35,0.3,0.2],[-0.425,0.43,0.2],[-0.425,0.365,0.3]]) * 1000,
            "wand": np.array([[0.3,-0.3,0.1],[0.6,-0.3,0.1],[0.3,-0.3,0.3]]) * 1000,
        },
    },
    "dense_swarm_20": {
        "markers": np.random.default_rng(999).uniform(-0.3, 0.3, (20, 3)),
        "objects": {},
    },
    "flat_2d_grid_15": {
        "markers": np.array([
            [0,0,0],[0.1,0.1,0],[0.2,0.2,0],[-0.1,-0.1,0],[-0.2,-0.2,0],
            [0,0.1,0],[-0.2,0.2,0],[-0.1,0.2,0],[-0.1,0.1,0],[-0.1,0,0],
            [-0.1,-0.2,0],[0,-0.2,0],[0.1,-0.2,0],[0.2,-0.2,0],[0.2,-0.1,0],
        ], dtype=float),
        "objects": {},
    },
}


def run_scenario(name, scenario, intr, extr, cams):
    """Full pipeline for one scenario: render → detect → track → Rerun."""
    markers = scenario["markers"]
    objects = scenario["objects"]
    n_markers = len(markers)
    scenario_out = OUT / name
    scenario_out.mkdir(parents=True, exist_ok=True)

    print(f"\n{'='*60}")
    print(f"  SCENARIO: {name} ({n_markers} markers, {N_TOTAL} frames @ {FPS}fps)")
    print(f"{'='*60}")

    # Generate ground truth trajectory.
    print("  Generating trajectory...")
    rig_frames = generate_trajectory(markers, N_TOTAL, N_STATIONARY, FPS)

    # Render + detect + track (only every TRACK_STRIDE frames for tracking).
    n_track_frames = N_TOTAL // TRACK_STRIDE
    print(f"  Rendering {N_TOTAL} IR frames per camera, tracking every {TRACK_STRIDE}th ({n_track_frames} track frames)...")

    tracker = SpatiotemporalMarkerTracker(config=TRACKER_CONFIG)
    track_trails = defaultdict(list)
    total_tp, total_fp, total_fn = 0, 0, 0
    total_track_time = 0

    # Init Rerun.
    rrd_path = scenario_out / "tracking.rrd"
    rr.init(f"rendered_{name}")
    rr.save(str(rrd_path))
    rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)

    # Log cameras.
    for cid, ct in sorted(cams.items()):
        center = (-ct.R.T @ ct.t) / 1000.0
        r_c2w_rerun = ct.R.T @ BLENDER_TO_CV
        rr.log(f"world/cam_{cid}",
               rr.Transform3D(translation=center, mat3x3=r_c2w_rerun),
               rr.Pinhole(image_from_camera=ct.K, resolution=[640, 480],
                          camera_xyz=rr.ViewCoordinates.RUB,
                          image_plane_distance=0.35, color=[0, 220, 255], line_width=0.005),
               static=True)

    for frame_i in range(N_TOTAL):
        gt_3d_m = rig_frames[frame_i]
        gt_3d_mm = gt_3d_m * 1000

        # Project to all cameras.
        projected = project(gt_3d_m, cams)

        # Render IR frames.
        cam_images = {}
        for cid in sorted(cams.keys()):
            pts = projected[cid]
            if len(pts) > 0:
                img = render_ir_frame(pts)
                cam_images[cid] = img

        # Only track every TRACK_STRIDE frames.
        if frame_i % TRACK_STRIDE != 0:
            continue

        track_frame = frame_i // TRACK_STRIDE
        track_ts = track_frame * TRACK_STRIDE * DT

        rr.set_time("frame", sequence=track_frame)
        rr.set_time("time", duration=track_ts)

        # Log camera images.
        for cid, img in cam_images.items():
            rr.log(f"world/cam_{cid}/image", rr.Image(img))

        # Detect markers on rendered images.
        detections = {}
        det_time = 0
        for cid, img in cam_images.items():
            t0 = time.perf_counter()
            markers_det = detect_markers(img, cams[cid].K, cams[cid].dist)
            det_time += time.perf_counter() - t0
            detections[cid] = [(m.cx, m.cy) for m in markers_det]
            if markers_det:
                pts2d = np.array([[m.cx, m.cy] for m in markers_det], dtype=np.float32)
                rr.log(f"world/cam_{cid}/image/detections",
                       rr.Points2D(pts2d, colors=[(0, 255, 0)], radii=[3]))

        # Ground truth 3D.
        rr.log("world/ground_truth",
               rr.Points3D(gt_3d_mm / 1000.0, colors=[(50, 150, 255)], radii=[0.010]))

        # Run tracker.
        t0 = time.perf_counter()
        camera_points = {cid: np.array(pts, dtype=np.float64) for cid, pts in detections.items() if pts}
        pts3d, diag = tracker.update(
            camera_points, intr, extr,
            {cid: track_ts for cid in camera_points})
        track_time = time.perf_counter() - t0
        total_track_time += track_time

        # Score.
        tracked_positions = [np.array([p.x, p.y, p.z]) for p in pts3d]
        tp, fp, fn = score(tracked_positions, gt_3d_mm)
        total_tp += tp; total_fp += fp; total_fn += fn

        # Log tracked points with TP/FP coloring.
        if tracked_positions:
            matched_gt = set()
            colors = []
            for pos in tracked_positions:
                best_d, best_i = float("inf"), -1
                for gi, gt in enumerate(gt_3d_mm):
                    if gi in matched_gt: continue
                    d = np.linalg.norm(pos - gt)
                    if d < best_d: best_d, best_i = d, gi
                if best_i >= 0 and best_d < 50:
                    colors.append((100, 255, 100))
                    matched_gt.add(best_i)
                else:
                    colors.append((255, 80, 80))

            pts_m = np.array(tracked_positions) / 1000.0
            rr.log("world/tracked",
                   rr.Points3D(pts_m, colors=colors, radii=[0.012]))

            # Update + log trails.
            for idx, pos in enumerate(tracked_positions):
                track_trails[idx].append(pos / 1000.0)
                if len(track_trails[idx]) > 20:
                    track_trails[idx] = track_trails[idx][-20:]

            trail_lines = [t for t in track_trails.values() if len(t) >= 2]
            if trail_lines:
                rr.log("world/trails",
                       rr.LineStrips3D(trail_lines, colors=[(100, 100, 100, 50)], radii=[0.002]))

        # Metrics.
        prec = tp / (tp + fp) if (tp + fp) else 1.0
        rec = tp / (tp + fn) if (tp + fn) else 0.0
        rr.log("metrics/precision", rr.Scalars([prec]))
        rr.log("metrics/recall", rr.Scalars([rec]))
        rr.log("metrics/n_tracked", rr.Scalars([len(pts3d)]))
        rr.log("metrics/n_detected", rr.Scalars([sum(len(d) for d in detections.values())]))
        rr.log("metrics/track_time_ms", rr.Scalars([track_time * 1000]))

        if track_frame % 50 == 0:
            phase = "stationary" if frame_i < N_STATIONARY else "moving"
            print(f"    frame {frame_i}/{N_TOTAL} ({phase}): "
                  f"det={sum(len(d) for d in detections.values())} "
                  f"tracked={len(pts3d)} tp={tp} fp={fp} fn={fn} "
                  f"prec={prec:.0%} rec={rec:.0%} "
                  f"time={track_time*1000:.1f}ms")

    prec = total_tp / (total_tp + total_fp) if (total_tp + total_fp) else 1.0
    rec = total_tp / (total_tp + total_fn) if (total_tp + total_fn) else 0.0
    mean_time = total_track_time * 1000 / n_track_frames
    print(f"\n  RESULT: TP={total_tp} FP={total_fp} FN={total_fn} "
          f"Prec={prec:.1%} Rec={rec:.1%} Time={mean_time:.1f}ms/frame")
    print(f"  Recording: {rrd_path}")
    return {"name": name, "n_markers": n_markers, "tp": total_tp, "fp": total_fp,
            "fn": total_fn, "prec": prec, "rec": rec, "ms": mean_time, "rrd": str(rrd_path)}


def main():
    intr, extr, cams = load_cameras()
    print(f"Loaded {len(cams)} cameras. {N_TOTAL} frames @ {FPS}fps "
          f"(5s stationary + 15s moving), tracking at {FPS//TRACK_STRIDE}fps.")

    all_results = []
    for name, scenario in SCENARIOS.items():
        r = run_scenario(name, scenario, intr, extr, cams)
        all_results.append(r)

    # Summary.
    print(f"\n{'='*80}")
    print(f"{'SUMMARY':^80}")
    print(f"{'='*80}")
    print(f"{'Scenario':<25} {'N':>3} {'TP':>5} {'FP':>5} {'FN':>5} "
          f"{'Prec':>6} {'Rec':>6} {'ms/f':>6}")
    print("-" * 80)
    for r in all_results:
        print(f"{r['name']:<25} {r['n_markers']:3d} {r['tp']:5d} {r['fp']:5d} {r['fn']:5d} "
              f"{r['prec']:6.1%} {r['rec']:6.1%} {r['ms']:6.1f}")

    print(f"\nRecordings:")
    for r in all_results:
        print(f"  {r['name']}: {r['rrd']}")

    # Launch the first (best) recording.
    print(f"\nLaunching Rerun viewer for {all_results[0]['name']}...")
    os.system(f'cd "{MOCAP / "studio" / "backend"}" && uv run rerun "{all_results[0]["rrd"]}" &')


if __name__ == "__main__":
    main()
