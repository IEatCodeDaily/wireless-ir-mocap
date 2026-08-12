"""Cross-matching simulation: feed Blender-rendered footage through the tracker.

Tests multiple constellation designs against the 4 simulated cameras to
quantify cross-matching (false 3D points) for each design.

Constellation designs tested:
  1. calibrator_1: flat 2D board, 15 markers (current — high ambiguity)
  2. Blender rig: 3D asymmetric, 8 markers (designed to be unambiguous)
  3. Drone tetrahedron: 4 markers, 3D
  4. Calibration wand: 3 markers, collinear
  5. Dense 3D random: 15 markers in 3D (test scalability)

For each: project markers through 4 cameras → add noise → run ray solver →
count true positives, false positives, false negatives.
"""
import json, csv, sys, os
from pathlib import Path
from itertools import combinations
import numpy as np
import cv2

sys.path.insert(0, str(Path(__file__).parent / "studio" / "backend"))
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState

SIM = Path(__file__).parents[1] / "simulation"  # code/simulation/
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])


def load_blender_cameras():
    """Load the 4 simulated cameras from ground truth metadata."""
    meta = json.loads((SIM / "ground_truth_metadata.json").read_text())
    cameras = {}
    for i, (name, info) in enumerate(meta["cameras"].items()):
        cam_id = i  # 0-indexed
        wm = np.array(info["world_matrix_row_major"]).reshape(4, 4)
        # Blender camera-to-OpenCV conversion.
        r_c2w_blender = wm[:3, :3]
        c_world = wm[:3, 3]
        r_w2c = BLENDER_TO_CV @ r_c2w_blender.T
        t_w2c = BLENDER_TO_CV @ (-r_c2w_blender.T @ c_world)
        K = np.array([
            [info["intrinsics_px"]["fx"], 0, info["intrinsics_px"]["cx"]],
            [0, info["intrinsics_px"]["fy"], info["intrinsics_px"]["cy"]],
            [0, 0, 1],
        ])
        ct = CameraState(cam_id, "")
        ct.K = K
        ct.dist = np.zeros(5)
        ct.R = r_w2c
        ct.t = t_w2c * 1000  # Blender uses meters; our solver uses mm
        cameras[cam_id] = ct
    return cameras


def project_markers(markers_3d_m, cameras):
    """Project 3D markers (meters) through all cameras. Returns {cam_id: [(cx,cy), ...]}."""
    detections = {}
    for cam_id, ct in cameras.items():
        pts_mm = markers_3d_m * 1000  # m → mm (our convention)
        obs = []
        for pt in pts_mm:
            Xc = ct.R @ pt + ct.t
            if Xc[2] <= 1e-6:
                continue  # behind camera
            proj = (ct.K @ Xc)[:2] / Xc[2]
            if 0 <= proj[0] < 640 and 0 <= proj[1] < 480:
                obs.append((float(proj[0]), float(proj[1])))
        detections[cam_id] = obs
    return detections


def add_noise(detections, sigma_px=1.0, seed=42):
    """Add Gaussian noise to detections."""
    rng = np.random.default_rng(seed)
    noisy = {}
    for cam_id, pts in detections.items():
        noisy[cam_id] = [(x + rng.normal(0, sigma_px), y + rng.normal(0, sigma_px))
                         for x, y in pts]
    return noisy


def count_matches(results, ground_truth_mm, tolerance_mm=30):
    """Count true positives, false positives, false negatives."""
    tp, fp = 0, 0
    matched_gt = set()
    for r in results:
        best_d = float("inf")
        best_i = -1
        for i, gt in enumerate(ground_truth_mm):
            if i in matched_gt:
                continue
            d = np.linalg.norm(r.position - gt)
            if d < best_d:
                best_d = d
                best_i = i
        if best_i >= 0 and best_d < tolerance_mm:
            tp += 1
            matched_gt.add(best_i)
        else:
            fp += 1
    fn = len(ground_truth_mm) - tp
    return tp, fp, fn


def analyze_constellation_ambiguity(name, markers_3d):
    """How many distance collisions does this constellation have?"""
    n = len(markers_3d)
    dists = []
    for i in range(n):
        for j in range(i + 1, n):
            dists.append(np.linalg.norm(markers_3d[i] - markers_3d[j]))
    dists.sort()
    buckets = {}
    for d in dists:
        key = round(d / 0.005) * 0.005  # 5mm buckets
        buckets[key] = buckets.get(key, 0) + 1
    max_amb = max(buckets.values()) if buckets else 0
    return max_amb, sum(1 for c in buckets.values() if c >= 3)


def run_simulation(name, markers_3d_m, cameras, noise_sigma=1.0):
    """Run one constellation through the full pipeline."""
    n_markers = len(markers_3d_m)
    gt_mm = markers_3d_m * 1000

    # Project + noise.
    detections = project_markers(markers_3d_m, cameras)
    total_det = sum(len(d) for d in detections.values())
    noisy = add_noise(detections, sigma_px=noise_sigma)

    # Reconstruct.
    results = reconstruct(noisy, cameras,
                          intersection_threshold_mm=12.0,
                          cluster_threshold_mm=20.0,
                          min_cameras=3)

    # Score.
    tp, fp, fn = count_matches(results, gt_mm, tolerance_mm=50)
    precision = tp / (tp + fp) if (tp + fp) > 0 else 0
    recall = tp / (tp + fn) if (tp + fn) > 0 else 0

    # Ambiguity.
    max_amb, n_amb = analyze_constellation_ambiguity(name, markers_3d_m)

    print(f"\n{'='*60}")
    print(f"  {name}")
    print(f"{'='*60}")
    print(f"  Markers: {n_markers}, Total detections: {total_det}")
    print(f"  Distance ambiguity: max {max_amb} pairs at same dist, {n_amb} ambiguous buckets")
    print(f"  Reconstructed: {len(results)} points")
    print(f"  True positives: {tp}/{n_markers} (recall={recall:.1%})")
    print(f"  False positives: {fp} (precision={precision:.1%})")
    print(f"  False negatives: {fn}")
    if results:
        rmses = [r.reproj_rmse for r in results]
        print(f"  Reproj RMSE: mean={np.mean(rmses):.2f}px, max={np.max(rmses):.2f}px")
    return {"name": name, "n_markers": n_markers, "total_det": total_det,
            "n_reconstructed": len(results), "tp": tp, "fp": fp, "fn": fn,
            "precision": precision, "recall": recall,
            "max_ambiguity": max_amb, "n_ambiguous": n_amb}


def main():
    cameras = load_blender_cameras()
    print(f"Loaded {len(cameras)} Blender cameras")
    for cid, ct in sorted(cameras.items()):
        center = -ct.R.T @ ct.t
        print(f"  cam {cid}: center=({center[0]:.0f},{center[1]:.0f},{center[2]:.0f})mm")

    # Define constellation designs.
    designs = []

    # 1. Flat 2D grid (current calibrator_1, 15 markers)
    flat = np.array([
        [0,0,0],[0.1,0.1,0],[0.2,0.2,0],[-0.1,-0.1,0],[-0.2,-0.2,0],
        [0,0.1,0],[-0.2,0.2,0],[-0.1,0.2,0],[-0.1,0.1,0],[-0.1,0,0],
        [-0.1,-0.2,0],[0,-0.2,0],[0.1,-0.2,0],[0.2,-0.2,0],[0.2,-0.1,0],
    ], dtype=float)
    designs.append(("Flat 2D grid (15pts, current)", flat))

    # 2. Blender rig: 3D asymmetric, 8 markers
    blender_rig = np.array([
        [-0.26, -0.15, 0.00], [0.23, -0.13, 0.03], [0.10, 0.22, 0.01],
        [-0.08, 0.05, 0.29], [0.17, 0.06, 0.13], [-0.24, 0.20, 0.18],
        [0.28, 0.16, 0.25], [0.02, -0.25, 0.35],
    ], dtype=float)
    designs.append(("Blender 3D asymmetric (8pts)", blender_rig))

    # 3. Drone tetrahedron: 4 markers
    drone = np.array([
        [0, 0, 0], [0.15, 0, 0], [0.075, 0.13, 0], [0.075, 0.065, 0.1],
    ], dtype=float)
    designs.append(("Drone tetrahedron (4pts)", drone))

    # 4. Calibration wand: 3 markers
    wand = np.array([
        [0, 0, 0], [0.3, 0, 0], [0, 0, 0.2],
    ], dtype=float)
    designs.append(("Calibration wand (3pts)", wand))

    # 5. Dense 3D random: 15 markers
    rng = np.random.default_rng(123)
    dense3d = rng.uniform(-0.25, 0.25, (15, 3))
    dense3d[0] = [0, 0, 0]
    designs.append(("3D random dense (15pts)", dense3d))

    # 6. 3D asymmetric 12 markers (designed unique distances)
    asym12 = np.array([
        [0, 0, 0], [0.137, 0.031, 0.057], [0.049, 0.211, 0.083],
        [0.283, 0.094, 0.012], [0.057, 0.349, 0.171], [0.391, 0, 0.043],
        [0, 0.403, 0.067], [0.427, 0.287, 0.193], [0.163, 0.137, 0.314],
        [0.349, 0.403, 0.077], [0.211, 0.094, 0.357], [0.083, 0.283, 0.427],
    ], dtype=float)
    designs.append(("3D asymmetric unique (12pts)", asym12))

    # Run all designs.
    all_results = []
    for name, markers in designs:
        r = run_simulation(name, markers, cameras, noise_sigma=1.0)
        all_results.append(r)

    # Summary table.
    print(f"\n{'='*80}")
    print(f"{'SUMMARY':^80}")
    print(f"{'='*80}")
    print(f"{'Design':<35} {'N':>3} {'Det':>4} {'Recon':>5} {'TP':>3} {'FP':>3} {'FN':>3} "
          f"{'Prec':>5} {'Rec':>5} {'Amb':>3}")
    print("-" * 80)
    for r in all_results:
        print(f"{r['name']:<35} {r['n_markers']:3d} {r['total_det']:4d} "
              f"{r['n_reconstructed']:5d} {r['tp']:3d} {r['fp']:3d} {r['fn']:3d} "
              f"{r['precision']:5.1%} {r['recall']:5.1%} {r['max_ambiguity']:3d}")


if __name__ == "__main__":
    main()
