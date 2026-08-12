import json, numpy as np

print("=== INTRINSICS ===")
for e in json.load(open("config/camera-intrinsic.json")):
    K = e["intrinsic_matrix"]
    print(f'  cam {e["camera_id"]}: fx={K[0][0]:.1f} fy={K[1][1]:.1f} cx={K[0][2]:.1f} cy={K[1][2]:.1f}')

print("\n=== EXTRINSICS ===")
for e in json.load(open("config/camera-extrinsic.json")):
    R = np.array(e["R"]); t = np.array(e["t"])
    center = -R.T @ t
    print(f'  cam {e["camera_id"]}: center=({center[0]:.0f},{center[1]:.0f},{center[2]:.0f})mm')

print("\n=== CALIBRATOR RIG (objects.json) ===")
objs = json.load(open("config/objects.json"))
for rig in objs:
    pts = np.array(rig["points"])
    print(f'  {rig["name"]} ({rig["type"]}): {len(pts)} pts, dims={rig["dimensions"]}')
    if rig["dimensions"] == 2:
        print(f'    X=[{pts[:,0].min()},{pts[:,0].max()}] Y=[{pts[:,1].min()},{pts[:,1].max()}]')

print("\n=== FOOTAGE TIMESTAMP ANALYSIS ===")
for cam in range(4):
    times = open(f"../../data/dataset/calibration1_{cam}_time.txt").read().strip().split("\n")
    ts = [float(t) for t in times[:20]]
    diffs = [ts[i+1]-ts[i] for i in range(len(ts)-1)]
    print(f'  cam {cam}: {len(times)} frames, first 20 intervals: mean={np.mean(diffs)*1000:.1f}ms std={np.std(diffs)*1000:.1f}ms')
