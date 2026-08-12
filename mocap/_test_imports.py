import sys, os
os.chdir(os.path.dirname(__file__))
sys.path.insert(0, ".")
sys.path.insert(0, "studio/backend")

print("step 1: numpy...")
import numpy as np
print("  ok")

print("step 2: ray solver...")
from mocap_studio.ray_reconstruction import reconstruct
print("  ok")

print("step 3: tracking...")
from mocap_studio.tracking import CameraState
print("  ok")

print("step 4: sync tracker...")
from mocap_studio.sync_tracker import SyncTracker
print("  ok")

print("step 5: async tracker...")
from mocap_studio.async_tracker import AsyncTracker
print("  ok")

print("step 6: irtracking...")
from irtracking.association import SpatiotemporalMarkerTracker
print("  ok")

print("step 7: rerun...")
import rerun as rr
print(f"  ok, version={rr.__version__}")

print("\nAll imports successful!")
