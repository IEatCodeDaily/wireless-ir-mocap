"""Full visualization: extract frames, detect, reconstruct, show in Rerun.

Shows everything: camera images, 2D detections, 3D reconstructed points,
camera frustums, and the known rig constellation for ground-truth comparison.
"""
import json, subprocess, os, sys, time
from pathlib import Path
import numpy as np
import cv2
import rerun as rr

sys.path.insert(0, str(Path(__file__).parent / "studio" / "backend"))
from mocap_studio.marker_detect import detect_markers
from mocap_studio.ray_reconstruction import reconstruct, _fundamental, _batch_epipolar_distances, _batch_ray_intersections

CONFIG = Path(__file__).parent / "config"
DATASET = Path(__file__).parents[1] / "data" / "dataset"
BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])

def load_cal():
    intr = json.load(open(CONFIG / "camera-intrinsic.json"))
    extr = json.load(open(CONFIG / "camera-extrinsic.json"))
    cameras = {}
    for e in intr:
        c = e["camera_id"]
        cameras[c] = {
            "K": np.array(e["intrinsic_matrix"], dtype=np.float64),
            "dist": np.array(e["distortion_coef"], dtype=np.float64),
        }
    for e in extr:
        c = e["camera_id"]
        cameras[c]["R"] = np.array(e["R"], dtype=np.float64)
        cameras[c]["t"] = np.array(e["t"], dtype=np.float64)
    return cameras

def extract(frame_idx):
    frames = {}
    for c in range(4):
        path = DATASET / f"calibration1_{c}.avi"
        tmp = f"_viz_{c}.png"
        subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", str(path),
                        "-vf", f"select=eq(n\\,{frame_idx})", "-vframes", "1", tmp],
                       capture_output=True)
        img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
        if img is not None: frames[c] = img
        try: os.unlink(tmp)
        except: pass
    return frames

def main():
    cameras = load_cal()

    rr.init("mocap_tracking_viz")
    out_rrd = Path(__file__).parents[2] / "experiments" / "outputs" / "tracking_full_viz.rrd"
    rr.save(str(out_rrd))
    rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)

    # Log cameras with proper pinhole (matching export_detailed_calibration_rerun.py pattern).
    for cam_id, ct in cameras.items():
        R, t, K = ct["R"], ct["t"], ct["K"]
        center = (-R.T @ t) / 1000.0  # mm → m
        r_c2w_cv = R.T
        r_c2w_rerun = r_c2w_cv @ BLENDER_TO_CV
        rr.log(
            f"world/cam_{cam_id}",
            rr.Transform3D(translation=center, mat3x3=r_c2w_rerun),
            rr.Pinhole(
                image_from_camera=K,
                resolution=[640, 480],
                camera_xyz=rr.ViewCoordinates.RUB,
                image_plane_distance=0.35,
                color=[0, 220, 255],
                line_width=0.005,
            ),
            static=True,
        )

    # Process 10 frames at stride=1 (consecutive for smooth tracking).
    N = 10
    STRIDE = 1
    for frame_num in range(N):
        frame_idx = frame_num * STRIDE
        frames = extract(frame_idx)
        if len(frames) < 2:
            continue

        rr.set_time("frame", sequence=frame_num)
        rr.set_time("time", duration=frame_num * 0.1)  # 10fps

        # Detect.
        detections = {}
        for cam_id in sorted(frames):
            markers = detect_markers(frames[cam_id], cameras[cam_id]["K"], cameras[cam_id]["dist"])
            detections[cam_id] = [(m.cx, m.cy) for m in markers]
            # Log camera image.
            rr.log(f"world/cam_{cam_id}/image", rr.Image(frames[cam_id]))
            # Log 2D detections.
            if markers:
                pts2d = np.array([[m.cx, m.cy] for m in markers], dtype=np.float32)
                rr.log(f"world/cam_{cam_id}/image/detections",
                       rr.Points2D(pts2d, colors=[(0, 255, 0)], radii=[4]))

        # Reconstruct with tuned params.
        results = reconstruct(detections, cameras,
                              intersection_threshold_mm=12.0,
                              cluster_threshold_mm=20.0,
                              min_cameras=3)

        # Log 3D points.
        if results:
            pts3d = np.array([r.position for r in results]) / 1000.0
            # Color by n_cameras: green=4 cams, yellow=3 cams.
            colors = [(100, 255, 100) if r.n_cameras >= 4 else (255, 255, 100)
                      for r in results]
            rr.log("world/reconstructed",
                   rr.Points3D(pts3d, colors=colors, radii=[0.015],
                               labels=[f"{r.n_cameras}cam rmse={r.reproj_rmse:.2f}" for r in results]))

            # Log reprojection rays from camera 0 to each point.
            ray_lines = []
            cam0_center = -cameras[0]["R"].T @ cameras[0]["t"]
            for r in results:
                ray_lines.append([cam0_center / 1000.0, r.position / 1000.0])
            if ray_lines:
                rr.log("world/rays_cam0",
                       rr.LineStrips3D(ray_lines, colors=[(100, 100, 255, 80)], radii=[0.001]))
        else:
            rr.log("world/reconstructed", rr.Clear())

        # Metrics.
        rr.log("metrics/n_reconstructed", rr.Scalar(len(results)))
        rr.log("metrics/n_detected", rr.Scalar(sum(len(d) for d in detections.values())))

        print(f"Frame {frame_idx}: {sum(len(d) for d in detections.values())} detected "
              f"→ {len(results)} reconstructed")

    print(f"\nRerun recording saved to: {out_rrd}")

    # Launch viewer.
    import subprocess as sp
    sp.Popen(["uv", "run", "rerun", str(out_rrd)],
             cwd=str(Path(__file__).parent / "studio" / "backend"))
    time.sleep(2)

if __name__ == "__main__":
    main()
