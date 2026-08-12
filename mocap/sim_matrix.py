"""Full simulation matrix: 4 algorithms × 4 constellations → 16 Rerun recordings.

Each recording shows camera frustums, synthetic IR images, detections,
reconstructed 3D points (green=TP, red=FP), ground truth (blue), and metrics.

Output: experiments/outputs/sim_matrix/*.rrd + summary.csv
"""
import json, sys, os, csv, time
from pathlib import Path
from itertools import combinations
import numpy as np
import cv2
import rerun as rr

os.chdir(Path(__file__).parent)
MOCAP = Path(".").resolve()
sys.path.insert(0, str(MOCAP))
sys.path.insert(0, str(MOCAP / "studio" / "backend"))

from irtracking.association import SpatiotemporalMarkerTracker, AssociationConfig
from irtracking.params import IntrinsicParams, ExtrinsicParams
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState
from mocap_studio.sync_tracker import SyncTracker
from mocap_studio.async_tracker import AsyncTracker

SIM = MOCAP.parent / "simulation"
OUT = MOCAP.parents[1] / "experiments" / "outputs" / "sim_matrix"
OUT.mkdir(parents=True, exist_ok=True)
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])
N_FRAMES = 10
NOISE_SIGMA = 1.0


def load_cameras():
    meta = json.loads((SIM / "ground_truth_metadata.json").read_text())
    intrinsics, extrinsics, cams = {}, {}, {}
    for i, (name, info) in enumerate(meta["cameras"].items()):
        wm = np.array(info["world_matrix_row_major"]).reshape(4, 4)
        r_c2w = wm[:3, :3]; c = wm[:3, 3]
        R = BLENDER_TO_CV @ r_c2w.T
        t = BLENDER_TO_CV @ (-r_c2w.T @ c)
        K = np.array([[info["intrinsics_px"]["fx"], 0, info["intrinsics_px"]["cx"]],
                      [0, info["intrinsics_px"]["fy"], info["intrinsics_px"]["cy"]],
                      [0, 0, 1]])
        cid = i
        intrinsics[cid] = IntrinsicParams(matrix=K, distortion=np.zeros(5))
        extrinsics[cid] = ExtrinsicParams(R=R, t=t * 1000)
        ct = CameraState(cid, "")
        ct.K, ct.dist, ct.R, ct.t = K.copy(), np.zeros(5), R.copy(), t * 1000
        cams[cid] = ct
    return intrinsics, extrinsics, cams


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


def render_ir_image(dets, shape=(480, 640)):
    img = np.zeros(shape, dtype=np.uint8)
    for x, y in dets:
        cv2.circle(img, (int(x), int(y)), 5, 255, -1)
        cv2.GaussianBlur(img, (3, 3), 0, dst=img)
    return img


def add_noise(dets, sigma, seed):
    rng = np.random.default_rng(seed)
    out = {}
    for cid, pts in dets.items():
        out[cid] = pts + rng.normal(0, sigma, pts.shape) if len(pts) > 0 else pts
    return out


def moving_rig(base, n_frames, vel=np.array([0.5, 0.2, 0.1])):
    frames = []
    for i in range(n_frames):
        t = i * 0.1
        ang = 0.02 * t
        R = np.array([[np.cos(ang), -np.sin(ang), 0], [np.sin(ang), np.cos(ang), 0], [0, 0, 1]])
        frames.append((R @ base.T).T + vel * t)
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
    fn = len(gt_mm) - tp
    return tp, fp, fn


# ============= ALGORITHMS =============

def algo_ray_only(all_detections, cams_raw, n_frames):
    results_per_frame = []
    times = []
    for i in range(n_frames):
        dets_list = {cid: [(p[0], p[1]) for p in pts] for cid, pts in all_detections[i].items()}
        t0 = time.perf_counter()
        res = reconstruct(dets_list, cams_raw, intersection_threshold_mm=12.0,
                          cluster_threshold_mm=20.0, min_cameras=3)
        dt = time.perf_counter() - t0
        results_per_frame.append([(r.position.copy(), r.n_cameras, r.reproj_rmse) for r in res])
        times.append(dt)
    return results_per_frame, times


def algo_ray_kalman(all_detections, cams_raw, n_frames):
    tracker = SyncTracker()
    results_per_frame = []
    times = []
    for i in range(n_frames):
        dets_list = {cid: [(p[0], p[1]) for p in pts] for cid, pts in all_detections[i].items()}
        t0 = time.perf_counter()
        tracked = tracker.process(dets_list, cams_raw, i * 0.1)
        dt = time.perf_counter() - t0
        results_per_frame.append([(pos.copy(), 0, conf) for _, pos, conf in tracked])
        times.append(dt)
    return results_per_frame, times


def algo_spatiotemporal(all_detections, intrinsics, extrinsics, n_frames):
    config = AssociationConfig(epipolar_gate_px=5.0, minimum_bootstrap_views=3,
                               confirmation_hits=2, maximum_coast_seconds=0.25)
    tracker = SpatiotemporalMarkerTracker(config=config)
    results_per_frame = []
    times = []
    for i in range(n_frames):
        t0 = time.perf_counter()
        pts3d, diag = tracker.update(
            all_detections[i], intrinsics, extrinsics,
            {cid: i * 0.1 for cid in all_detections[i]})
        dt = time.perf_counter() - t0
        results_per_frame.append([(np.array([p.x, p.y, p.z]), 0, p.confidence) for p in pts3d])
        times.append(dt)
    return results_per_frame, times


def algo_async(all_detections, cams_raw, n_frames):
    # Seed ONLY on frame 0 (multi-view triangulation).
    dets0 = {cid: [(p[0], p[1]) for p in pts] for cid, pts in all_detections[0].items()}
    seed = reconstruct(dets0, cams_raw, intersection_threshold_mm=12.0,
                       cluster_threshold_mm=20.0, min_cameras=3)
    tracker = AsyncTracker(confirmation_hits=3, gate_px=20, ambiguity_margin_px=5,
                           coast_timeout_s=999)  # never coast-delete (keep all seeded tracks)
    seed_pts = [rp.position.copy() for rp in seed]
    tracker.seed_from_3d(seed_pts, 0.0)

    results_per_frame = []
    times = []
    for i in range(n_frames):
        dets_list = {cid: [(p[0], p[1]) for p in pts] for cid, pts in all_detections[i].items()}
        t0 = time.perf_counter()
        confirmed = []
        # Feed cameras staggered (async): each camera is a measurement update.
        for j, cid in enumerate(sorted(dets_list.keys())):
            cam_ts = i * 0.1 + j * 0.01  # 10ms stagger
            confirmed = tracker.camera_update(cid, dets_list[cid], cams_raw, cam_ts)
        dt = time.perf_counter() - t0
        results_per_frame.append([(pos.copy(), 0, conf) for _, pos, conf in confirmed])
        times.append(dt)
    return results_per_frame, times


# ============= RERUN LOGGING =============

def log_to_rerun(name, algo_name, const_name, cams_raw, all_detections,
                 results_per_frame, times, rig_frames, out_path):
    rr.init(f"sim_{name}")
    rr.save(str(out_path))
    rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)

    # Cameras
    for cid, ct in sorted(cams_raw.items()):
        center = (-ct.R.T @ ct.t) / 1000.0
        r_c2w_rerun = ct.R.T @ BLENDER_TO_CV
        rr.log(f"world/cam_{cid}",
               rr.Transform3D(translation=center, mat3x3=r_c2w_rerun),
               rr.Pinhole(image_from_camera=ct.K, resolution=[640, 480],
                          camera_xyz=rr.ViewCoordinates.RUB,
                          image_plane_distance=0.35, color=[0, 220, 255], line_width=0.005),
               static=True)

    total_tp, total_fp, total_fn = 0, 0, 0

    for frame_i in range(len(results_per_frame)):
        rr.set_time("frame", sequence=frame_i)
        rr.set_time("time", duration=frame_i * 0.1)

        # Synthetic images + detections
        for cid in sorted(all_detections[frame_i]):
            pts = all_detections[frame_i][cid]
            if len(pts) > 0:
                img = render_ir_image(pts)
                rr.log(f"world/cam_{cid}/image", rr.Image(img))
                rr.log(f"world/cam_{cid}/image/detections",
                       rr.Points2D(pts, colors=[(0, 255, 0)], radii=[3]))

        # Ground truth
        gt_mm = rig_frames[frame_i] * 1000
        gt_m = gt_mm / 1000.0
        rr.log("world/ground_truth",
               rr.Points3D(gt_m, colors=[(50, 150, 255)], radii=[0.012]))

        # Reconstructed points — color by TP/FP
        reconstructed = [r[0] for r in results_per_frame[frame_i]]
        tp, fp, fn = score(reconstructed, gt_mm)
        total_tp += tp; total_fp += fp; total_fn += fn

        if reconstructed:
            matched = set()
            colors = []
            for pt in reconstructed:
                best_d, best_i = float("inf"), -1
                for i, gt in enumerate(gt_mm):
                    if i in matched: continue
                    d = np.linalg.norm(pt - gt)
                    if d < best_d: best_d, best_i = d, i
                if best_i >= 0 and best_d < 50:
                    colors.append((100, 255, 100))  # green = TP
                    matched.add(best_i)
                else:
                    colors.append((255, 80, 80))  # red = FP
            pts_m = np.array(reconstructed) / 1000.0
            rr.log("world/reconstructed",
                   rr.Points3D(pts_m, colors=colors, radii=[0.015]))

        # Metrics
        prec = tp / (tp + fp) if (tp + fp) else 1.0
        rec = tp / (tp + fn) if (tp + fn) else 0.0
        rr.log("metrics/precision", rr.Scalars([prec]))
        rr.log("metrics/recall", rr.Scalars([rec]))
        rr.log("metrics/n_reconstructed", rr.Scalars([len(reconstructed)]))
        rr.log("metrics/time_ms", rr.Scalars([times[frame_i] * 1000]))

    return total_tp, total_fp, total_fn


# ============= CONSTELLATIONS =============

CONSTELLATIONS = {
    "flat_2d_grid_15": np.array([
        [0,0,0],[0.1,0.1,0],[0.2,0.2,0],[-0.1,-0.1,0],[-0.2,-0.2,0],
        [0,0.1,0],[-0.2,0.2,0],[-0.1,0.2,0],[-0.1,0.1,0],[-0.1,0,0],
        [-0.1,-0.2,0],[0,-0.2,0],[0.1,-0.2,0],[0.2,-0.2,0],[0.2,-0.1,0],
    ], dtype=float),
    "3d_asymmetric_8": np.array([
        [-0.26,-0.15,0.00],[0.23,-0.13,0.03],[0.10,0.22,0.01],
        [-0.08,0.05,0.29],[0.17,0.06,0.13],[-0.24,0.20,0.18],
        [0.28,0.16,0.25],[0.02,-0.25,0.35],
    ], dtype=float),
    "mixed_objects_11": np.array([
        # Drone 1 (4pt tetrahedron)
        [0,0,0],[0.15,0,0],[0.075,0.13,0],[0.075,0.065,0.1],
        # Drone 2 (4pt tetrahedron, offset)
        [-0.5,0.3,0.2],[-0.35,0.3,0.2],[-0.425,0.43,0.2],[-0.425,0.365,0.3],
        # Wand (3pt)
        [0.3,-0.3,0.1],[0.6,-0.3,0.1],[0.3,-0.3,0.3],
    ], dtype=float),
    "dense_swarm_20": np.random.default_rng(999).uniform(-0.3, 0.3, (20, 3)),
}


def main():
    intrinsics, extrinsics, cams_raw = load_cameras()
    print(f"Loaded {len(cams_raw)} cameras")

    algorithms = [
        ("ray_only", lambda d, n: algo_ray_only(d, cams_raw, n)),
        ("ray_kalman", lambda d, n: algo_ray_kalman(d, cams_raw, n)),
        ("spatiotemporal", lambda d, n: algo_spatiotemporal(d, intrinsics, extrinsics, n)),
        ("async", lambda d, n: algo_async(d, cams_raw, n)),
    ]

    summary_rows = []

    for const_name, markers_base in CONSTELLATIONS.items():
        rig_frames = moving_rig(markers_base, N_FRAMES)
        all_detections = []
        for i in range(N_FRAMES):
            dets = project(rig_frames[i], cams_raw)
            noisy = add_noise(dets, NOISE_SIGMA, seed=42 + i)
            all_detections.append(noisy)

        for algo_name, algo_fn in algorithms:
            run_name = f"{algo_name}__{const_name}"
            print(f"\n  Running {run_name}...")

            results_per_frame, times = algo_fn(all_detections, N_FRAMES)

            out_rrd = OUT / f"{run_name}.rrd"
            tp, fp, fn = log_to_rerun(
                run_name, algo_name, const_name, cams_raw, all_detections,
                results_per_frame, times, rig_frames, out_rrd)

            prec = tp / (tp + fp) if (tp + fp) else 1.0
            rec = tp / (tp + fn) if (tp + fn) else 0.0
            mean_time = np.mean(times) * 1000
            n_markers = len(markers_base)

            print(f"    TP={tp} FP={fp} FN={fn} Prec={prec:.1%} Rec={rec:.1%} "
                  f"Time={mean_time:.1f}ms/frame")

            summary_rows.append({
                "algorithm": algo_name, "constellation": const_name,
                "n_markers": n_markers, "tp": tp, "fp": fp, "fn": fn,
                "precision": f"{prec:.3f}", "recall": f"{rec:.3f}",
                "mean_time_ms": f"{mean_time:.1f}",
            })

    # Summary CSV
    csv_path = OUT / "summary.csv"
    with open(csv_path, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["algorithm", "constellation", "n_markers",
                                          "tp", "fp", "fn", "precision", "recall",
                                          "mean_time_ms"])
        w.writeheader()
        w.writerows(summary_rows)

    # Print summary table
    print(f"\n{'='*90}")
    print(f"{'SUMMARY':^90}")
    print(f"{'='*90}")
    print(f"{'Algorithm':<18} {'Constellation':<22} {'N':>3} {'TP':>4} {'FP':>4} {'FN':>4} "
          f"{'Prec':>6} {'Rec':>6} {'ms/f':>6}")
    print("-" * 90)
    for r in summary_rows:
        print(f"{r['algorithm']:<18} {r['constellation']:<22} {r['n_markers']:3d} "
              f"{r['tp']:4d} {r['fp']:4d} {r['fn']:4d} "
              f"{r['precision']:>6s} {r['recall']:>6s} {r['mean_time_ms']:>6s}")

    print(f"\n16 Rerun recordings in: {OUT}")
    print(f"Summary CSV: {csv_path}")


if __name__ == "__main__":
    main()
