"""Full simulation matrix v2: tuned spatiotemporal tracker, higher FPS, longer tracks.

Changes from v1:
  - confirmation_hits=1, min_bootstrap_views=2 (tuned for max recall)
  - 60 frames per simulation (6 seconds at 10fps) for longer track continuity
  - Rig moves at realistic speed with rotation for occlusion testing
  - Object tracking: identify rigid constellations from the tracked points
  - Rerun logging: track IDs persist across frames, velocity arrows, trails

Algorithms:
  1. Spatiotemporal (tuned) — the winner
  2. Ray solver only — baseline comparison

Constellations:
  1. 3D asymmetric 8-marker rig (unambiguous)
  2. Mixed objects: 2 drones (4pt each) + wand (3pt) = 11 markers
  3. Dense swarm 20 markers
  4. Flat 2D grid 15 markers (stress test)
"""
import json, sys, os, time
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
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState

SIM = MOCAP.parent / "simulation"
OUT = MOCAP.parents[1] / "experiments" / "outputs" / "sim_matrix_v2"
OUT.mkdir(parents=True, exist_ok=True)
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])

N_FRAMES = 60
FPS = 10.0
DT = 1.0 / FPS
NOISE_SIGMA = 1.0

# Tuned config: max recall, high precision.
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


def render_ir_image(dets, shape=(480, 640)):
    img = np.zeros(shape, dtype=np.uint8)
    for x, y in dets:
        cv2.circle(img, (int(x), int(y)), 5, 255, -1)
    return img


def add_noise(dets, sigma, seed):
    rng = np.random.default_rng(seed)
    return {cid: pts + rng.normal(0, sigma, pts.shape) if len(pts) > 0 else pts
            for cid, pts in dets.items()}


def generate_trajectory(base_markers, n_frames, fps=10.0):
    """Generate a complex trajectory: figure-8 + rotation."""
    frames = []
    for i in range(n_frames):
        t = i / fps
        # Figure-8 path in XY.
        path_x = 0.3 * np.sin(2 * np.pi * 0.15 * t)
        path_y = 0.2 * np.sin(np.pi * 0.15 * t)
        path_z = 0.1 * np.sin(0.1 * t)
        offset = np.array([path_x, path_y, path_z])
        # Slow rotation around Z.
        angle = 0.1 * t
        Rz = np.array([[np.cos(angle), -np.sin(angle), 0],
                       [np.sin(angle), np.cos(angle), 0],
                       [0, 0, 1]])
        # Slight tilt.
        tilt = 0.05 * np.sin(0.07 * t)
        Rx = np.array([[1, 0, 0],
                       [0, np.cos(tilt), -np.sin(tilt)],
                       [0, np.sin(tilt), np.cos(tilt)]])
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


def identify_objects(tracked_pts, object_templates, tol_mm=80):
    """Match tracked 3D points to known rigid body templates (Kabsch).

    Returns: {object_name: [(track_id, template_idx), ...]}
    """
    if len(tracked_pts) < 3:
        return {}
    from itertools import combinations, permutations
    matches = {}
    for obj_name, template in object_templates.items():
        template = np.array(template, dtype=np.float64)
        if len(tracked_pts) < len(template):
            continue
        # Try all 3-point triangle seeds.
        best_score = (0, float("inf"))  # (inliers, rmse)
        best_match = None
        for indices in combinations(range(len(tracked_pts)), min(3, len(template))):
            tri = np.array([tracked_pts[i] for i in indices])
            tri_edges = np.sort([np.linalg.norm(tri[0]-tri[1]),
                                 np.linalg.norm(tri[0]-tri[2]),
                                 np.linalg.norm(tri[1]-tri[2])])
            # Match against template triangles.
            for t_indices in combinations(range(len(template)), 3):
                t_tri = template[list(t_indices)]
                t_edges = np.sort([np.linalg.norm(t_tri[0]-t_tri[1]),
                                   np.linalg.norm(t_tri[0]-t_tri[2]),
                                   np.linalg.norm(t_tri[1]-t_tri[2])])
                if np.max(np.abs(tri_edges - t_edges)) > tol_mm:
                    continue
                # Kabsch fit.
                src_center = np.mean(tri, axis=0)
                tgt_center = np.mean(t_tri, axis=0)
                cov = (tri - src_center).T @ (t_tri - tgt_center)
                u, _, vt = np.linalg.svd(cov)
                R_fit = vt.T @ u.T
                if np.linalg.det(R_fit) < 0:
                    vt[-1] *= -1
                    R_fit = vt.T @ u.T
                # Transform template and match to all tracked points.
                transformed = (R_fit @ (template - tgt_center).T).T + src_center
                # Greedy nearest-neighbor assignment.
                assignment = {}
                used_pts = set()
                for ti, tp in enumerate(transformed):
                    best_d, best_pi = float("inf"), -1
                    for pi, pt in enumerate(tracked_pts):
                        if pi in used_pts: continue
                        d = np.linalg.norm(tp - pt)
                        if d < best_d: best_d, best_pi = d, pi
                    if best_pi >= 0 and best_d < tol_mm:
                        assignment[ti] = best_pi
                        used_pts.add(best_pi)
                if len(assignment) > best_score[0]:
                    best_score = (len(assignment), 0)
                    best_match = assignment
        if best_match and best_score[0] >= min(3, len(template)):
            matches[obj_name] = best_match
    return matches


def log_rerun(name, algo_name, const_name, cams_raw, all_detections,
              tracked_per_frame, times, rig_frames, object_templates, out_path):
    rr.init(f"sim_v2_{name}")
    rr.save(str(out_path))
    rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)

    # Cameras.
    for cid, ct in sorted(cams_raw.items()):
        center = (-ct.R.T @ ct.t) / 1000.0
        r_c2w_rerun = ct.R.T @ BLENDER_TO_CV
        rr.log(f"world/cam_{cid}",
               rr.Transform3D(translation=center, mat3x3=r_c2w_rerun),
               rr.Pinhole(image_from_camera=ct.K, resolution=[640, 480],
                          camera_xyz=rr.ViewCoordinates.RUB,
                          image_plane_distance=0.35, color=[0, 220, 255], line_width=0.005),
               static=True)

    # Object template definitions (static, for reference).
    for obj_name, template in object_templates.items():
        if len(template) > 0:
            rr.log(f"world/templates/{obj_name}",
                   rr.Points3D(np.array(template) / 1000.0,
                               colors=[(100, 100, 255)], radii=[0.008]), static=True)

    total_tp, total_fp, total_fn = 0, 0, 0
    # Track trails: {track_id: deque of recent positions}
    track_trails = defaultdict(list)

    for frame_i in range(len(tracked_per_frame)):
        ts = frame_i * DT
        rr.set_time("frame", sequence=frame_i)
        rr.set_time("time", duration=ts)

        # Synthetic images + detections.
        for cid in sorted(all_detections[frame_i]):
            pts = all_detections[frame_i][cid]
            if len(pts) > 0:
                img = render_ir_image(pts)
                rr.log(f"world/cam_{cid}/image", rr.Image(img))
                rr.log(f"world/cam_{cid}/image/detections",
                       rr.Points2D(pts, colors=[(0, 255, 0)], radii=[3]))

        # Ground truth.
        gt_mm = rig_frames[frame_i] * 1000
        rr.log("world/ground_truth",
               rr.Points3D(gt_mm / 1000.0, colors=[(50, 150, 255)], radii=[0.010]))

        # Tracked points with persistent IDs.
        tracked = tracked_per_frame[frame_i]
        reconstructed = [t[1] for t in tracked]  # positions
        tp, fp, fn = score(reconstructed, gt_mm)
        total_tp += tp; total_fp += fp; total_fn += fn

        if tracked:
            # Color TP green, FP red.
            matched_gt = set()
            colors = []
            for tid, pos, conf in tracked:
                best_d, best_i = float("inf"), -1
                for i, gt in enumerate(gt_mm):
                    if i in matched_gt: continue
                    d = np.linalg.norm(pos - gt)
                    if d < best_d: best_d, best_i = d, i
                if best_i >= 0 and best_d < 50:
                    colors.append((100, 255, 100))
                    matched_gt.add(best_i)
                else:
                    colors.append((255, 80, 80))

                # Update trail.
                track_trails[tid].append(pos / 1000.0)
                if len(track_trails[tid]) > 15:
                    track_trails[tid] = track_trails[tid][-15:]

            pts_m = np.array(reconstructed) / 1000.0
            rr.log("world/tracked",
                   rr.Points3D(pts_m, colors=colors, radii=[0.012]))

            # Log trails (last 15 positions per track).
            trail_lines = []
            for tid, trail in track_trails.items():
                if len(trail) >= 2:
                    trail_lines.append(trail[-15:])
            if trail_lines:
                rr.log("world/trails",
                       rr.LineStrips3D(trail_lines, colors=[(100, 100, 100, 60)], radii=[0.002]))

        # Object identification.
        if tracked and object_templates:
            tracked_pts = [t[1] for t in tracked]
            obj_matches = identify_objects(tracked_pts, object_templates)
            for obj_name, assignment in obj_matches.items():
                if len(assignment) >= 3:
                    obj_pts = np.array([tracked_pts[pi] for pi in assignment.values()]) / 1000.0
                    rr.log(f"world/objects/{obj_name}",
                           rr.Points3D(obj_pts, colors=[(255, 200, 0)], radii=[0.018]))

        # Metrics.
        prec = tp / (tp + fp) if (tp + fp) else 1.0
        rec = tp / (tp + fn) if (tp + fn) else 0.0
        rr.log("metrics/precision", rr.Scalars([prec]))
        rr.log("metrics/recall", rr.Scalars([rec]))
        rr.log("metrics/n_tracked", rr.Scalars([len(tracked)]))
        rr.log("metrics/time_ms", rr.Scalars([times[frame_i] * 1000]))

    prec = total_tp / (total_tp + total_fp) if (total_tp + total_fp) else 1.0
    rec = total_tp / (total_tp + total_fn) if (total_tp + total_fn) else 0.0
    return total_tp, total_fp, total_fn, prec, rec


# ============= CONSTELLATIONS =============

CONSTELLATIONS = {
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
            # Drone 1
            [0,0,0],[0.15,0,0],[0.075,0.13,0],[0.075,0.065,0.1],
            # Drone 2
            [-0.5,0.3,0.2],[-0.35,0.3,0.2],[-0.425,0.43,0.2],[-0.425,0.365,0.3],
            # Wand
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


def run_spatiotemporal(all_detections, intr, extr, n_frames):
    tracker = SpatiotemporalMarkerTracker(config=TRACKER_CONFIG)
    results = []
    times = []
    for i in range(n_frames):
        t0 = time.perf_counter()
        pts3d, diag = tracker.update(
            all_detections[i], intr, extr,
            {cid: i * DT for cid in all_detections[i]})
        dt = time.perf_counter() - t0
        results.append([(p.confidence, np.array([p.x, p.y, p.z]), p.confidence) for p in pts3d])
        # Use track_id if available.
        results[-1] = [(getattr(p, 'track_id', idx), np.array([p.x, p.y, p.z]), p.confidence)
                       for idx, p in enumerate(pts3d)]
        times.append(dt)
    return results, times


def run_ray_only(all_detections, cams_raw, n_frames):
    results = []
    times = []
    for i in range(n_frames):
        dets_list = {cid: [(p[0], p[1]) for p in pts] for cid, pts in all_detections[i].items()}
        t0 = time.perf_counter()
        res = reconstruct(dets_list, cams_raw, intersection_threshold_mm=12.0,
                          cluster_threshold_mm=20.0, min_cameras=3)
        dt = time.perf_counter() - t0
        results.append([(idx, r.position.copy(), 1.0) for idx, r in enumerate(res)])
        times.append(dt)
    return results, times


def main():
    intr, extr, cams = load_cameras()
    print(f"Loaded {len(cams)} cameras. Running {N_FRAMES} frames at {FPS}fps.")

    summary = []

    for const_name, const_data in CONSTELLATIONS.items():
        markers = const_data["markers"]
        objects = const_data["objects"]
        rig_frames = generate_trajectory(markers, N_FRAMES, FPS)
        all_detections = [add_noise(project(rig_frames[i], cams), NOISE_SIGMA, 42 + i)
                          for i in range(N_FRAMES)]

        for algo_name, algo_fn in [
            ("spatiotemporal", lambda: run_spatiotemporal(all_detections, intr, extr, N_FRAMES)),
            ("ray_only", lambda: run_ray_only(all_detections, cams, N_FRAMES)),
        ]:
            run_name = f"{algo_name}__{const_name}"
            print(f"\n  {run_name} ({N_FRAMES} frames)...")

            tracked, times = algo_fn()

            out_rrd = OUT / f"{run_name}.rrd"
            tp, fp, fn, prec, rec = log_rerun(
                run_name, algo_name, const_name, cams, all_detections,
                tracked, times, rig_frames, objects, out_rrd)

            mean_time = np.mean(times) * 1000
            f1 = 2 * prec * rec / (prec + rec) if (prec + rec) > 0 else 0
            print(f"    TP={tp} FP={fp} FN={fn} Prec={prec:.1%} Rec={rec:.1%} "
                  f"F1={f1:.3f} Time={mean_time:.1f}ms/frame")

            summary.append({
                "algorithm": algo_name, "constellation": const_name,
                "n_markers": len(markers), "n_frames": N_FRAMES,
                "tp": tp, "fp": fp, "fn": fn,
                "precision": f"{prec:.3f}", "recall": f"{rec:.3f}",
                "f1": f"{f1:.3f}", "mean_time_ms": f"{mean_time:.1f}",
            })

    # Summary
    print(f"\n{'='*90}")
    print(f"{'SUMMARY (v2 — tuned, 60 frames)':^90}")
    print(f"{'='*90}")
    print(f"{'Algorithm':<18} {'Constellation':<22} {'N':>3} {'TP':>4} {'FP':>4} {'FN':>4} "
          f"{'Prec':>6} {'Rec':>6} {'F1':>6} {'ms/f':>6}")
    print("-" * 90)
    for r in summary:
        print(f"{r['algorithm']:<18} {r['constellation']:<22} {r['n_markers']:3d} "
              f"{r['tp']:4d} {r['fp']:4d} {r['fn']:4d} "
              f"{r['precision']:>6s} {r['recall']:>6s} {r['f1']:>6s} {r['mean_time_ms']:>6s}")

    import csv
    csv_path = OUT / "summary_v2.csv"
    with open(csv_path, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(summary[0].keys()))
        w.writeheader()
        w.writerows(summary)
    print(f"\n{len(summary)} recordings in: {OUT}")
    print(f"Summary CSV: {csv_path}")


if __name__ == "__main__":
    main()
