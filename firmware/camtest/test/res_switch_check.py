"""Prove every resolution can be switched to at runtime, repeatedly.

Two failure modes this guards, both seen on this rig:
  1. `cam res` deinits the camera driver under the streaming UVC task, which
     drops the whole USB device off the bus - the console dies with a
     ClearCommError and it looks like "720p is broken".
  2. the sensor accepts the new size but the HOST capture is still open at the
     old geometry, so the stream silently keeps its previous dimensions.

So assert on the decoded frame size AND that the console still answers.
"""
import json
import sys
import time
import urllib.parse
import urllib.request

import cv2
import numpy as np

BASE = "http://127.0.0.1:8080"

WANT = [
    ("qvga", 320, 240),
    ("vga", 640, 480),
    ("hd", 1280, 720),
    ("fhd", 1920, 1080),
    ("hd", 1280, 720),        # twice, to catch state left behind by the first
    ("vga", 640, 480),
]


def cmd(c, timeout=40):
    url = f"{BASE}/cmd?c=" + urllib.parse.quote(c)
    with urllib.request.urlopen(url, timeout=timeout) as r:
        return json.loads(r.read().decode())["output"]


def status():
    with urllib.request.urlopen(f"{BASE}/status", timeout=10) as r:
        return json.loads(r.read().decode())


def stream_size(tries=30):
    """Decoded (w, h) of a frame from the MJPEG stream, or None."""
    for _ in range(tries):
        try:
            with urllib.request.urlopen(f"{BASE}/stream", timeout=15) as r:
                buf = b""
                seen = 0
                while len(buf) < 20_000_000:
                    chunk = r.read(16384)
                    if not chunk:
                        break
                    buf += chunk
                    while True:
                        s = buf.find(b"\xff\xd8")
                        e = buf.find(b"\xff\xd9", s + 2)
                        if s < 0 or e < 0:
                            break
                        jpeg = buf[s:e + 2]
                        buf = buf[e + 2:]
                        seen += 1
                        if seen > 4:
                            img = cv2.imdecode(np.frombuffer(jpeg, np.uint8),
                                               cv2.IMREAD_COLOR)
                            if img is None:
                                return None
                            h, w = img.shape[:2]
                            return (w, h)
        except OSError:
            pass
        time.sleep(2)
    return None


failures = []
for name, w, h in WANT:
    print(f"\n--- cam res {name} ({w}x{h}) ---")
    out = cmd(f"cam res {name}")
    if "error" in out.lower() or "FAILED" in out:
        print(f"  console said: {out.strip()[-160:]}")
        failures.append(f"{name}: console error")
        # A dead console means the USB device dropped; give it time to recover
        # so the remaining cases still get tested.
        time.sleep(35)
        continue

    # Reopening the host capture takes a few seconds.
    got = None
    for _ in range(20):
        time.sleep(2)
        if status().get("live"):
            got = stream_size(tries=3)
            if got == (w, h):
                break
    print(f"  stream: {got}")

    if got != (w, h):
        failures.append(f"{name}: wanted {w}x{h}, got {got}")

    # The console must still be answering - this is the ClearCommError check.
    show = cmd("cam show")
    if "sensor:" not in show:
        print(f"  console lost: {show.strip()[-160:]}")
        failures.append(f"{name}: console died")
    else:
        line = [l for l in show.splitlines() if "frame:" in l]
        print(f"  firmware reports: {line[0].strip() if line else '?'}")

print()
if failures:
    for f in failures:
        print("FAIL", f)
    sys.exit(1)
print("PASS: every resolution switched at runtime, console survived each one")
