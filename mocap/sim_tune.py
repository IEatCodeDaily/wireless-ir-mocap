"""Tune the spatiotemporal tracker parameters to maximize recall while keeping precision high.

Sweeps:
  - confirmation_hits: 1, 2, 3 (lower = faster confirmation = more recall)
  - minimum_bootstrap_views: 2, 3 (lower = can track from 2 cameras = more recall)
  - epipolar_gate_px: 3, 5, 8 (wider = more candidates pass = potentially more recall + FP)
  - coast_timeout_s: 0.1, 0.25, 0.5 (longer = tracks survive occlusion longer)
"""
import json, sys, os, time
from pathlib import Path
import numpy as np

os.chdir(Path(__file__).parent)
sys.path.insert(0, ".")
sys.path.insert(0, "studio/backend")

from irtracking.association import SpatiotemporalMarkerTracker, AssociationConfig
from irtracking.params import IntrinsicParams, ExtrinsicParams
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState

SIM = Path("../../../code/simulation")
if not SIM.exists():
    SIM = Path("../simulation")
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])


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


def add_noise(dets, sigma, seed):
    rng = np.random.default_rng(seed)
    return {cid: pts + rng.normal(0, sigma, pts.shape) if len(pts) > 0 else pts
            for cid, pts in dets.items()}


def moving_rig(base, n, vel=np.array([0.5, 0.2, 0.1])):
    frames = []
    for i in range(n):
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
    return tp, fp, len(gt_mm) - tp


def main():
    intr, extr, cams = load_cameras()
    N = 10

    constellations = {
        "3d_asym_8": np.array([
            [-0.26,-0.15,0.00],[0.23,-0.13,0.03],[0.10,0.22,0.01],
            [-0.08,0.05,0.29],[0.17,0.06,0.13],[-0.24,0.20,0.18],
            [0.28,0.16,0.25],[0.02,-0.25,0.35],
        ], dtype=float),
        "mixed_11": np.array([
            [0,0,0],[0.15,0,0],[0.075,0.13,0],[0.075,0.065,0.1],
            [-0.5,0.3,0.2],[-0.35,0.3,0.2],[-0.425,0.43,0.2],[-0.425,0.365,0.3],
            [0.3,-0.3,0.1],[0.6,-0.3,0.1],[0.3,-0.3,0.3],
        ], dtype=float),
        "flat_15": np.array([
            [0,0,0],[0.1,0.1,0],[0.2,0.2,0],[-0.1,-0.1,0],[-0.2,-0.2,0],
            [0,0.1,0],[-0.2,0.2,0],[-0.1,0.2,0],[-0.1,0.1,0],[-0.1,0,0],
            [-0.1,-0.2,0],[0,-0.2,0],[0.1,-0.2,0],[0.2,-0.2,0],[0.2,-0.1,0],
        ], dtype=float),
    }

    # Parameter sweep.
    configs = []
    for conf_hits in [1, 2]:
        for min_views in [2, 3]:
            for gate in [3.0, 5.0, 8.0]:
                for coast in [0.25, 0.5]:
                    configs.append(AssociationConfig(
                        epipolar_gate_px=gate,
                        bootstrap_reprojection_gate_px=gate,
                        minimum_bootstrap_views=min_views,
                        confirmation_hits=conf_hits,
                        maximum_coast_seconds=coast,
                        maximum_missed_updates=20,  # don't delete during simulation
                    ))

    print(f"Testing {len(configs)} configs × {len(constellations)} constellations...")

    results = []
    for const_name, markers in constellations.items():
        rig = moving_rig(markers, N)
        all_dets = [add_noise(project(rig[i], cams), 1.0, 42 + i) for i in range(N)]

        for ci, cfg in enumerate(configs):
            tracker = SpatiotemporalMarkerTracker(config=cfg)
            tp_sum, fp_sum, fn_sum = 0, 0, 0
            t_sum = 0
            for i in range(N):
                t0 = time.perf_counter()
                pts3d, diag = tracker.update(all_dets[i], intr, extr, {cid: i * 0.1 for cid in all_dets[i]})
                t_sum += time.perf_counter() - t0
                pts = [np.array([p.x, p.y, p.z]) for p in pts3d]
                tp, fp, fn = score(pts, rig[i] * 1000)
                tp_sum += tp; fp_sum += fp; fn_sum += fn

            prec = tp_sum / (tp_sum + fp_sum) if (tp_sum + fp_sum) else 1.0
            rec = tp_sum / (tp_sum + fn_sum) if (tp_sum + fn_sum) else 0.0
            results.append({
                "const": const_name, "conf_hits": cfg.confirmation_hits,
                "min_views": cfg.minimum_bootstrap_views,
                "gate": cfg.epipolar_gate_px, "coast": cfg.maximum_coast_seconds,
                "tp": tp_sum, "fp": fp_sum, "fn": fn_sum,
                "prec": prec, "rec": rec,
                "f1": 2 * prec * rec / (prec + rec) if (prec + rec) > 0 else 0,
                "ms": t_sum * 1000 / N,
            })

    # Print top configs per constellation (sorted by F1).
    for const_name in constellations:
        print(f"\n{'='*80}")
        print(f"  {const_name} — TOP 10 configs by F1 score")
        print(f"{'='*80}")
        const_results = [r for r in results if r["const"] == const_name]
        const_results.sort(key=lambda r: -r["f1"])
        print(f"{'confHits':>8} {'minViews':>8} {'gate':>5} {'coast':>5} "
              f"{'TP':>4} {'FP':>4} {'FN':>4} {'Prec':>6} {'Rec':>6} {'F1':>6} {'ms/f':>6}")
        for r in const_results[:10]:
            print(f"{r['conf_hits']:8d} {r['min_views']:8d} {r['gate']:5.0f} {r['coast']:5.2f} "
                  f"{r['tp']:4d} {r['fp']:4d} {r['fn']:4d} "
                  f"{r['prec']:6.1%} {r['rec']:6.1%} {r['f1']:6.3f} {r['ms']:6.1f}")

    # Find the best overall config (highest mean F1 across all constellations).
    print(f"\n{'='*80}")
    print(f"  BEST OVERALL CONFIG (mean F1 across all constellations)")
    print(f"{'='*80}")
    from collections import defaultdict
    by_config = defaultdict(list)
    for r in results:
        key = (r["conf_hits"], r["min_views"], r["gate"], r["coast"])
        by_config[key].append(r["f1"])
    ranked = [(np.mean(f1s), key) for key, f1s in by_config.items()]
    ranked.sort(key=lambda x: -x[0])
    print(f"{'confHits':>8} {'minViews':>8} {'gate':>5} {'coast':>5} {'meanF1':>6}")
    for mean_f1, (ch, mv, g, c) in ranked[:5]:
        print(f"{ch:8d} {mv:8d} {g:5.0f} {c:5.2f} {mean_f1:6.3f}")


if __name__ == "__main__":
    main()
