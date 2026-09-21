"""Prove the web UI recovers from a REAL USB disconnect.

`reboot` over the console drops the board off the bus and re-enumerates it,
which is a genuine unplug/replug from the host's point of view - no admin and
no cable pulling needed. The earlier fake-capture test only proved the state
machine; this proves the detection works against actual DirectShow behaviour,
which keeps returning ok=True with a stale frame for a minute after the device
is gone.
"""
import hashlib
import json
import sys
import time
import urllib.request

BASE = "http://127.0.0.1:8080"


def status():
    with urllib.request.urlopen(f"{BASE}/status", timeout=10) as r:
        return json.loads(r.read().decode())


def frame_hash():
    """Hash of one live frame, or None. Detects a frozen feed, which a status
    flag alone cannot: the supervisor can believe it is connected while
    DirectShow replays the same stale image."""
    try:
        with urllib.request.urlopen(f"{BASE}/stream", timeout=10) as r:
            buf = b""
            while len(buf) < 4_000_000:
                chunk = r.read(8192)
                if not chunk:
                    break
                buf += chunk
                s = buf.find(b"\xff\xd8")
                e = buf.find(b"\xff\xd9", s + 2)
                if s >= 0 and e >= 0:
                    return hashlib.md5(buf[s:e + 2]).hexdigest()
    except OSError:
        return None
    return None


before = status()
print("before:", before)
if not before["live"]:
    print("SKIP: not connected before the test")
    sys.exit(2)

h1 = frame_hash()
time.sleep(2)
h2 = frame_hash()
if h1 is None or h1 == h2:
    print(f"SKIP: feed already frozen before the test ({h1} vs {h2})")
    sys.exit(2)
print("feed advancing before reboot")

# Reboot through the UI's own console endpoint, so the test drives the same
# path an operator would.
print("rebooting the board (real USB disconnect)...")
urllib.request.urlopen(
    f"{BASE}/cmd?c=reboot", timeout=30).read()

noticed = None
for i in range(25):
    time.sleep(1)
    s = status()
    if not s["live"]:
        noticed = i + 1
        print(f"  t+{noticed}s UI noticed: {s['status']}")
        break

if noticed is None:
    print(f"FAIL: UI never noticed the disconnect: {status()}")
    sys.exit(1)

for i in range(90):
    time.sleep(1)
    s = status()
    if s["live"]:
        print(f"  t+{i + 1}s reports live: {s['status']}")
        break
else:
    print(f"FAIL: never reconnected: {status()}")
    sys.exit(1)

# "live" is not enough - the frames must actually be advancing again.
time.sleep(2)
h3 = frame_hash()
time.sleep(2)
h4 = frame_hash()
if h3 is None or h3 == h4:
    print(f"FAIL: reconnected but the feed is frozen ({h3} vs {h4})")
    sys.exit(1)

print(f"PASS: recovered from a real USB disconnect "
      f"(noticed in {noticed}s, feed advancing again)")
