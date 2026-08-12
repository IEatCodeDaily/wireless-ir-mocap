"""Test the full SpatiotemporalMarkerTracker on Blender simulation data.

Compares three approaches:
  1. Ray solver only (per-frame, no temporal tracking) — baseline
  2. SpatiotemporalMarkerTracker alone (its built-in epipolar bootstrap + Kalman)
  3. Ray solver seed → SpatiotemporalMarkerTracker (hybrid)

Measures: precision, recall, false positives, processing time.
Tests on: flat 2D grid (ambiguous) and 3D asymmetric (unambiguous).

The Kalman tracker should eliminate false positives that don't persist across
frames (they fail confirmation_hits=2) while maintaining true tracks.
"""
import json, sys, os, time
from pathlib import Path
from itertools import combinations
import numpy as np

# Setup paths
os.chdir(Path(__file__).parent)
MOCAP_ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(MOCAP_ROOT))  # for irtracking
sys.path.insert(0, str(MOCAP_ROOT / "studio" / "backend"))

from irtracking.association import SpatiotemporalMarkerTracker, AssociationConfig
from irtracking.params import IntrinsicParams, ExtrinsicParams
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState

SIM = MOCAP_ROOT.parent / "simulation"
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])


def load_blender_cameras():
    """Load 4 Blender cameras as IntrinsicParams/ExtrinsicParams dicts."""
    meta = json.loads((SIM / "ground_truth_metadata.json").read_text())
    intrinsics = {}
    extrinsics = {}
    cameras_raw = {}
    for i, (name, info) in enumerate(meta["cameras"].items()):
        cam_id = i
        wm = np.array(info["world_matrix_row_major"]).reshape(4, 4)
        r_c2w = wm[:3, :3]
        c_world = wm[:3, 3]
        r_w2c = BLENDER_TO_CV @ r_c2w.T
        t_w2c = BLENDER_TO_CV @ (-r_c2w.T @ c_world)
        K = np.array([
            [info["intrinsics_px"]["fx"], 0, info["intrinsics_px"]["cx"]],
            [0, info["intrinsics_px"]["fy"], info["intrinsics_px"]["cy"]],
            [0, 0, 1],
        ])
        intrinsics[cam_id] = IntrinsicParams(matrix=K, distortion=np.zeros(5))
        extrinsics[cam_id] = ExtrinsicParams(R=r_w2c, t=t_w2c * 1000)  # m→mm

        ct = CameraState(cam_id, "")
        ct.K, ct.dist, ct.R, ct.t = K.copy(), np.zeros(5), r_w2c.copy(), t_w2c * 1000
        cameras_raw[cam_id] = ct
    return intrinsics, extrinsics, cameras_raw


def project_markers(markers_3d_m, cameras_raw):
    """Project 3D markers (m) through cameras. Returns {cam_id: Nx2 array}."""
    detections = {}
    for cam_id, ct in cameras_raw.items():
        pts_mm = markers_3d_m * 1000
        obs = []
        for pt in pts_mm:
            Xc = ct.R @ pt + ct.t
            if Xc[2] <= 1e-6:
                continue
            proj = (ct.K @ Xc)[:2] / Xc[2]
            if 0 <= proj[0] < 640 and 0 <= proj[1] < 480:
                obs.append([float(proj[0]), float(proj[1])])
        detections[cam_id] = np.array(obs, dtype=np.float64) if obs else np.empty((0, 2))
    return detections


def add_noise(detections, sigma_px=1.0, seed=42):
    rng = np.random.default_rng(seed)
    noisy = {}
    for cam_id, pts in detections.items():
        if len(pts) > 0:
            noisy[cam_id] = pts + rng.normal(0, sigma_px, pts.shape)
        else:
            noisy[cam_id] = pts
    return noisy


def make_moving_rig(markers_base, n_frames=10, velocity_m_s=np.array([0.5, 0.2, 0.1])):
    """Generate a sequence of moving rig positions."""
    frames = []
    for i in range(n_frames):
        t = i * 0.1  # 10fps
        offset = velocity_m_s * t
        # Add slight rotation for realism.
        angle = 0.02 * t
        R = np.array([
            [np.cos(angle), -np.sin(angle), 0],
            [np.sin(angle), np.cos(angle), 0],
            [0, 0, 1],
        ])
        moved = (R @ markers_base.T).T + offset
        frames.append(moved)
    return frames


def count_matches_3d(reconstructed_pts, ground_truth_mm, tolerance_mm=50):
    """Count TP/FP/FN."""
    tp, fp = 0, 0
    matched = set()
    for pt in reconstructed_pts:
        best_d, best_i = float("inf"), -1
        for i, gt in enumerate(ground_truth_mm):
            if i in matched:
                continue
            d = np.linalg.norm(pt - gt)
            if d < best_d:
                best_d, best_i = d, i
        if best_i >= 0 and best_d < tolerance_mm:
            tp += 1
            matched.add(best_i)
        else:
            fp += 1
    fn = len(ground_truth_mm) - tp
    return tp, fp, fn


def main():
    intrinsics, extrinsics, cameras_raw = load_blender_cameras()
    print(f"Loaded {len(cameras_raw)} Blender cameras")

    # Constellation designs.
    designs = {
        "Flat 2D grid (15pts, ambiguous)": np.array([
            [0,0,0],[0.1,0.1,0],[0.2,0.2,0],[-0.1,-0.1,0],[-0.2,-0.2,0],
            [0,0.1,0],[-0.2,0.2,0],[-0.1,0.2,0],[-0.1,0.1,0],[-0.1,0,0],
            [-0.1,-0.2,0],[0,-0.2,0],[0.1,-0.2,0],[0.2,-0.2,0],[0.2,-0.1,0],
        ], dtype=float),
        "3D asymmetric (8pts, Blender rig)": np.array([
            [-0.26,-0.15,0.00],[0.23,-0.13,0.03],[0.10,0.22,0.01],
            [-0.08,0.05,0.29],[0.17,0.06,0.13],[-0.24,0.20,0.18],
            [0.28,0.16,0.25],[0.02,-0.25,0.35],
        ], dtype=float),
    }

    N_FRAMES = 10
    NOISE = 1.0  # pixel sigma

    for design_name, markers_base in designs.items():
        print(f"\n{'='*70}")
        print(f"  {design_name}")
        print(f"{'='*70}")

        # Generate moving rig trajectory.
        rig_frames = make_moving_rig(markers_base, N_FRAMES)

        # Generate per-frame detections (projected + noise).
        all_detections = []
        all_gt_mm = []
        for frame_i, rig_pos in enumerate(rig_frames):
            dets = project_markers(rig_pos, cameras_raw)
            noisy = add_noise(dets, sigma_px=NOISE, seed=42 + frame_i)
            all_detections.append(noisy)
            all_gt_mm.append(rig_pos * 1000)

        # === Method 1: Ray solver only (per-frame, no temporal) ===
        print(f"\n  Method 1: Ray solver only (no temporal tracking)")
        ray_tp, ray_fp, ray_fn = 0, 0, 0
        ray_time = 0
        for frame_i in range(N_FRAMES):
            dets = all_detections[frame_i]
            dets_list = {cid: [(p[0], p[1]) for p in pts] for cid, pts in dets.items()}
            t0 = time.perf_counter()
            results = reconstruct(dets_list, cameras_raw,
                                  intersection_threshold_mm=12.0,
                                  cluster_threshold_mm=20.0,
                                  min_cameras=3)
            ray_time += time.perf_counter() - t0
            pts3d = [r.position for r in results]
            tp, fp, fn = count_matches_3d(pts3d, all_gt_mm[frame_i])
            ray_tp += tp; ray_fp += fp; ray_fn += fn
        ray_prec = ray_tp / (ray_tp + ray_fp) if (ray_tp + ray_fp) else 0
        ray_rec = ray_tp / (ray_tp + ray_fn) if (ray_tp + ray_fn) else 0
        print(f"    TP={ray_tp} FP={ray_fp} FN={ray_fn} "
              f"Precision={ray_prec:.1%} Recall={ray_rec:.1%} "
              f"Time={ray_time*1000/N_FRAMES:.1f}ms/frame")

        # === Method 2: SpatiotemporalMarkerTracker ===
        print(f"\n  Method 2: SpatiotemporalMarkerTracker (Kalman + epipolar bootstrap)")
        config = AssociationConfig(
            epipolar_gate_px=5.0,
            minimum_bootstrap_views=3,
            confirmation_hits=2,
            maximum_coast_seconds=0.25,
        )
        tracker = SpatiotemporalMarkerTracker(config=config)
        kalman_tp, kalman_fp, kalman_fn = 0, 0, 0
        kalman_time = 0
        for frame_i in range(N_FRAMES):
            t0 = time.perf_counter()
            points_3d, diag = tracker.update(
                all_detections[frame_i], intrinsics, extrinsics,
                {cid: frame_i * 0.1 for cid in all_detections[frame_i]},
            )
            kalman_time += time.perf_counter() - t0
            pts3d = [np.array([p.x, p.y, p.z]) for p in points_3d]
            tp, fp, fn = count_matches_3d(pts3d, all_gt_mm[frame_i])
            kalman_tp += tp; kalman_fp += fp; kalman_fn += fn
        kalman_prec = kalman_tp / (kalman_tp + kalman_fp) if (kalman_tp + kalman_fp) else 0
        kalman_rec = kalman_tp / (kalman_tp + kalman_fn) if (kalman_tp + kalman_fn) else 0
        print(f"    TP={kalman_tp} FP={kalman_fp} FN={kalman_fn} "
              f"Precision={kalman_prec:.1%} Recall={kalman_rec:.1%} "
              f"Time={kalman_time*1000/N_FRAMES:.1f}ms/frame")
        print(f"    Diagnostics: {diag.epipolar_survivors} epipolar survivors, "
              f"{diag.rejected_ambiguous_assignments} rejected ambiguous, "
              f"{diag.consensus_hypotheses} consensus hypotheses")

        # === Comparison ===
        print(f"\n  COMPARISON:")
        print(f"    {'Metric':<20} {'Ray only':>12} {'Kalman':>12} {'Improvement':>12}")
        print(f"    {'-'*56}")
        print(f"    {'Precision':<20} {ray_prec:>12.1%} {kalman_prec:>12.1%} "
              f"{(kalman_prec-ray_prec)*100:>+11.1f}pp")
        print(f"    {'Recall':<20} {ray_rec:>12.1%} {kalman_rec:>12.1%} "
              f"{(kalman_rec-ray_rec)*100:>+11.1f}pp")
        print(f"    {'False positives':<20} {ray_fp:>12d} {kalman_fp:>12d} "
              f"{kalman_fp-ray_fp:>+12d}")
        print(f"    {'Time/frame':<20} {ray_time*1000/N_FRAMES:>11.1f}ms "
              f"{kalman_time*1000/N_FRAMES:>11.1f}ms "
              f"{(kalman_time/ray_time)*100:>11.1f}%")


if __name__ == "__main__":
    main()
