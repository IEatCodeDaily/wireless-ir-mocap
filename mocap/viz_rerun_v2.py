"""Minimal test: does a simple Rerun recording with images + 3D points work?"""
import sys, os, json, subprocess
from pathlib import Path
import numpy as np
import cv2
import rerun as rr

os.chdir(Path(__file__).parent)
sys.path.insert(0, str(Path("studio/backend")))
from mocap_studio.marker_detect import detect_markers
from mocap_studio.ray_reconstruction import reconstruct
from mocap_studio.tracking import CameraState

BLENDER_TO_CV = np.diag([1.0, -1.0, -1.0])

# Load calibration
intr = json.load(open("config/camera-intrinsic.json"))
extr = json.load(open("config/camera-extrinsic.json"))
cameras = {}
for e in intr:
    c = e["camera_id"]
    cameras[c] = CameraState(c, "")
    cameras[c].K = np.array(e["intrinsic_matrix"])
    cameras[c].dist = np.array(e["distortion_coef"])
for e in extr:
    c = e["camera_id"]
    cameras[c].R = np.array(e["R"])
    cameras[c].t = np.array(e["t"])

# Init Rerun
OUT = Path(__file__).parents[2] / "experiments" / "outputs" / "tracking_test.rrd"
OUT.parent.mkdir(parents=True, exist_ok=True)
rr.init("tracking_test")
rr.save(str(OUT))
rr.log("/", rr.ViewCoordinates.RIGHT_HAND_Z_UP, static=True)

# Log cameras
for cam_id, ct in cameras.items():
    R, t, K = ct.R, ct.t, ct.K
    center = (-R.T @ t) / 1000.0
    r_c2w_rerun = R.T @ BLENDER_TO_CV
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
    print(f"Logged cam {cam_id} at center=({center[0]:.2f},{center[1]:.2f},{center[2]:.2f})m")

# Process frame 0
FRAME = 0
rr.set_time("frame", sequence=0)

frames = {}
for c in range(4):
    path = Path(f"../../data/dataset/calibration1_{c}.avi")
    tmp = f"_vt_{c}.png"
    subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", str(path),
                    "-vf", f"select=eq(n\\,{FRAME})", "-vframes", "1", tmp],
                   capture_output=True)
    img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
    os.unlink(tmp)
    if img is not None:
        frames[c] = img
        rr.log(f"world/cam_{c}/image", rr.Image(img))
        print(f"cam {c}: logged image {img.shape}")

# Detect + reconstruct
dets = {}
for c in sorted(frames):
    markers = detect_markers(frames[c], cameras[c].K, cameras[c].dist)
    dets[c] = [(m.cx, m.cy) for m in markers]
    if markers:
        pts2d = np.array([[m.cx, m.cy] for m in markers], dtype=np.float32)
        rr.log(f"world/cam_{c}/image/detections",
               rr.Points2D(pts2d, colors=[(0, 255, 0)], radii=[4]))
    print(f"cam {c}: {len(markers)} markers")

results = reconstruct(dets, cameras,
                      intersection_threshold_mm=12.0,
                      cluster_threshold_mm=20.0,
                      min_cameras=3)
print(f"Reconstructed: {len(results)} points")

if results:
    pts3d = np.array([r.position for r in results]) / 1000.0
    colors = [(100, 255, 100) if r.n_cameras >= 4 else (255, 255, 100) for r in results]
    rr.log("world/reconstructed",
           rr.Points3D(pts3d, colors=colors, radii=[0.015]))
    print(f"Logged {len(results)} 3D points")

# Log metrics
rr.log("metrics/n_detected", rr.Scalars([sum(len(d) for d in dets.values())]))
rr.log("metrics/n_reconstructed", rr.Scalars([len(results)]))

print(f"\nSaved to: {OUT}")
print(f"File size: {OUT.stat().st_size} bytes")
