"""Write the simulation's known intrinsics as host calibration records.

The extrinsic solve needs per-node intrinsics from studio/calibrations. For the
Blender scene those are known exactly (K is derived from the virtual camera's
focal length and sensor size, with zero distortion), so write them in the host's
record format instead of running an intrinsic calibration against synthetic
images.

This is what makes the simulated path usable end to end: without it the endpoint
correctly refuses to solve, and the calibration UI cannot be demonstrated at all
without the physical rig.
"""
import json
import os
import sys

SIM = r"E:\Projects\wireless-ir-mocap\test-output\blender-sim"
STUDIO = r"E:\Projects\wireless-ir-mocap\mocap\studio"

out_dir = os.path.join(STUDIO, "calibrations")
os.makedirs(out_dir, exist_ok=True)

manifest = json.load(open(os.path.join(SIM, "sim_manifest.json")))
written = []
for entry in manifest["images"]:
    cid = int(entry["camera_id"])
    truth = json.load(open(os.path.join(SIM, f"cam{cid}_truth.json")))
    K = truth["K"]
    record = {
        "node_id": cid,
        "resolution": "vga",
        "source": "blender-sim",
        "note": "synthetic intrinsics from the Blender calibration scene",
        "solution": {
            "k": K,
            # The virtual camera is a pinhole: no distortion by construction.
            "dist": [0.0, 0.0, 0.0, 0.0, 0.0],
            "image_size": manifest.get("res", [640, 480]),
            "rms": 0.0,
        },
    }
    path = os.path.join(out_dir, f"node-{cid}-sim.json")
    with open(path, "w") as fh:
        json.dump(record, fh, indent=1)
    written.append(path)

print(f"wrote {len(written)} intrinsic records to {out_dir}")
for p in written:
    print(f"  {os.path.basename(p)}")
