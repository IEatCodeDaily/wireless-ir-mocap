"""Prove the supervisor's reconnect logic without unplugging anything.

The real unplug test needs admin, and disabling VID_303A would take the
tracker nodes down too. So exercise the same code path directly: the
supervisor decides a device is gone after N consecutive empty reads, so feed
it a capture that starts failing and check it tears down and rebuilds.

This tests the logic, NOT the USB stack - the live replug is verified
separately by hand.
"""
import sys
import threading
import time

sys.path.insert(0, r"E:\Projects\wireless-ir-mocap\firmware\camtest\tools")

import webui                                                  # noqa: E402


class FakeCap:
    """A capture that delivers frames, then dies, then works again."""

    def __init__(self):
        self.reads = 0
        self.released = False

    def isOpened(self):
        return not self.released

    def read(self):
        self.reads += 1
        # 5 good frames, then nothing - the unplug.
        if self.reads <= 5:
            import numpy as np
            return True, np.full((48, 64, 3), 128, dtype="uint8")
        return False, None

    def release(self):
        self.released = True


opened = []


def fake_videocapture(index, backend=None):
    cap = FakeCap()
    opened.append((index, cap))
    return cap


class FakeSerial:
    def close(self):
        pass


# Stub out the hardware: the point is the supervisor's state machine.
webui.cv2.VideoCapture = fake_videocapture
webui.cv2.imencode = lambda ext, frame: (True, memoryview(b"\xff\xd8fake\xff\xd9"))
webui.open_console = lambda port=None: (FakeSerial(), "COM_TEST")
webui.identify_camera = lambda ser, max_index=4: 2
webui.RETRY_SECS = 0.2

threading.Thread(target=webui.supervisor, daemon=True).start()

# Wait for the first connection.
for _ in range(50):
    time.sleep(0.1)
    if webui.latest_jpeg is not None:
        break
assert webui.latest_jpeg is not None, "supervisor never produced a frame"
assert "connected" in webui.status, f"unexpected status: {webui.status}"
print(f"connected: {webui.status}")

# The fake capture stops delivering after 5 frames; the supervisor must notice,
# release it, and open a NEW one rather than sitting on a dead handle.
for _ in range(120):
    time.sleep(0.1)
    if len(opened) >= 2:
        break

assert len(opened) >= 2, (
    f"supervisor never reopened the capture (opened {len(opened)}); "
    "a dead device would leave the UI frozen forever")
assert opened[0][1].released, "old capture was not released - handle leak"
print(f"reconnected: opened {len(opened)} captures, first released="
      f"{opened[0][1].released}")
print("PASS: supervisor tears down a dead capture and rebuilds it")
