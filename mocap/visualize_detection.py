"""Visualize actual detection on real footage to see what's happening."""
import json, subprocess, os, sys
import numpy as np
import cv2

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "studio", "backend"))
from mocap_studio.marker_detect import detect_markers

CONFIG = "config"
DATASET = "../../data/dataset"

# Load calibration
intr = json.load(open(f"{CONFIG}/camera-intrinsic.json"))
extr = json.load(open(f"{CONFIG}/camera-extrinsic.json"))
Ks = {}
dists = {}
for e in intr:
    Ks[e["camera_id"]] = np.array(e["intrinsic_matrix"])
    dists[e["camera_id"]] = np.array(e["distortion_coef"])

# Extract frames 0 and 200
for FRAME in [0, 200]:
    print(f"\n{'='*60}")
    print(f"FRAME {FRAME}")
    print(f"{'='*60}")

    # Extract + detect
    all_dets = {}
    for cam in range(4):
        path = f"{DATASET}/calibration1_{cam}.avi"
        tmp = f"_viz_{cam}.png"
        subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", path,
                        "-vf", f"select=eq(n\\,{FRAME})", "-vframes", "1", tmp],
                       capture_output=True)
        img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
        os.unlink(tmp)

        if img is None:
            print(f"  cam {cam}: EXTRACTION FAILED")
            continue

        markers = detect_markers(img, Ks[cam], dists[cam])
        all_dets[cam] = markers

        # Save annotated image
        vis = cv2.cvtColor(img, cv2.COLOR_GRAY2BGR)
        for i, m in enumerate(markers):
            cx, cy = int(m.cx), int(m.cy)
            cv2.circle(vis, (cx, cy), 8, (0, 255, 0), 1)
            cv2.putText(vis, str(i), (cx + 10, cy - 6),
                        cv2.FONT_HERSHEY_SIMPLEX, 0.4, (0, 255, 0), 1)
            x, y, w, h = m.bbox
            cv2.rectangle(vis, (x, y), (x+w, y+h), (0, 128, 0), 1)

        out_path = f"../../experiments/outputs/detection_cam{cam}_frame{FRAME}.png"
        cv2.imwrite(out_path, vis)

        # Stats
        brightest = img.max()
        threshold = max(50, int(img.max() * 0.8))
        n_above = np.sum(img >= threshold)
        print(f"  cam {cam}: {len(markers)} markers, img max={brightest}, "
              f"thresh={threshold}, pixels above thresh={n_above}, "
              f"areas={[int(m.area) for m in markers[:8]]}")

    print(f"  Total: {sum(len(d) for d in all_dets.values())} markers across 4 cameras")

    # Check raw image stats
    for cam in range(4):
        path = f"{DATASET}/calibration1_{cam}.avi"
        tmp = f"_raw_{cam}.png"
        subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", path,
                        "-vf", f"select=eq(n\\,{FRAME})", "-vframes", "1", tmp],
                       capture_output=True)
        img = cv2.imread(tmp, cv2.IMREAD_GRAYSCALE)
        os.unlink(tmp)
        if img is not None:
            # Histogram
            hist = np.histogram(img, bins=[0, 1, 10, 50, 100, 150, 200, 220, 240, 255])[0]
            print(f"  cam {cam} histogram: {hist.tolist()}")

print("\nDetection images saved to experiments/outputs/")
