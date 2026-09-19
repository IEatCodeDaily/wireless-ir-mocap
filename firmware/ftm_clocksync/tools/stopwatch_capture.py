"""Record synchronized frames of a running stopwatch for ground truth.

Every synchronization claim so far rests on the firmware's own counters. A
stopwatch filmed by all cameras at once is independent evidence: frames that
share a trigger slot must show the same digits.

Pulls /api/camera/snapshot, which returns every node's newest frame in one
response with the shared trigger instant (`tick_us`) attached, so frames can be
grouped by the slot that commanded them. The per-node /frame endpoint cannot do
this - it costs a round trip each and the slots drift apart before the last node
is read.

Writes JPEGs plus index.json into
  E:\\Projects\\wireless-ir-mocap\\test-output\\stopwatch\\

Usage:
  py -3.11 stopwatch_capture.py [seconds] [resolution]
"""
import json
import os
import struct
import sys
import time
import urllib.request
from collections import defaultdict

BASE = "http://127.0.0.1:3001"
HDRS = {"Content-Type": "application/json", "x-mocap-studio": "1"}
OUT = r"E:\Projects\wireless-ir-mocap\test-output\stopwatch"
REC_HDR = 29  # u8 + u32 + u32 + u64 + u64 + u32
_SNAPSHOT_ERRORS = set()


def discover_cams():
    """Map node id -> address, from the Studio rather than a hardcoded list.

    DHCP hands out new addresses whenever the hotspot restarts, so a baked-in
    table goes stale silently and the capture then talks to nothing.
    """
    with urllib.request.urlopen(f"{BASE}/api/nodes", timeout=20) as resp:
        nodes = json.load(resp)
    cams = {}
    for node in nodes:
        node_id = node.get("node_id")
        if node_id is None or not node.get("online"):
            continue
        # Prefer the network address; fall back to the serial port for
        # USB-attached nodes, which the command API accepts either way.
        cams[int(node_id)] = node.get("ip_address") or node.get("port")
    return cams


CAMS = discover_cams()


def cmd(ip, text, timeout=90):
    req = urllib.request.Request(
        f"{BASE}/api/nodes/{ip}/command",
        data=json.dumps({"cmd": text}).encode(), headers=HDRS, method="POST")
    try:
        return urllib.request.urlopen(req, timeout=timeout).read().decode()
    except Exception:  # noqa: BLE001
        return "ERR"


def start_fleet(resolution):
    """Drive the nodes directly rather than via /api/camera/configure.

    configure() resets each stream as it applies, and nodes that finish applying
    after the reset never re-register, so captures came back with one node out
    of four. Starting the nodes directly and letting the snapshot endpoint
    register them (ensure_stream) keeps all four in the same session.

    Does NOT stop the fleet first, and does not re-issue the mode on a node
    that is already capturing. `mode off` followed by a restart leaves the
    sensor mid-teardown, and re-applying `mode udp` to a running node tears
    down its FREX state the same way: the fleet was verifiably streaming
    (24 kB snapshots) right up to the re-issue, then went frex=0 and stopped.
    """
    running = set()
    for node_id, ip in CAMS.items():
        stats = cmd(ip, "cam stats", timeout=30)
        if "running=1" in stats.replace(" ", " "):
            running.add(node_id)
    if running:
        print(f"  already capturing: {sorted(running)}")
    for node_id, ip in CAMS.items():
        if node_id in running:
            continue
        cmd(ip, "collector 192.168.137.1")
    for node_id, ip in CAMS.items():
        if node_id in running:
            continue
        cmd(ip, f"mode udp 30 {resolution} sync --nomesh")


def snapshot():
    """[(node, w, h, tick_us, capture_us, jpeg), ...] captured at one instant."""
    req = urllib.request.Request(f"{BASE}/api/camera/snapshot", headers=HDRS)
    try:
        blob = urllib.request.urlopen(req, timeout=8).read()
    except Exception as exc:  # noqa: BLE001
        # Swallowing this silently turns every failure into "0 frames", which
        # hides route errors, auth failures and timeouts alike. Report once per
        # distinct message so a broken run says why.
        message = f"{type(exc).__name__}: {exc}"
        if message not in _SNAPSHOT_ERRORS:
            _SNAPSHOT_ERRORS.add(message)
            print(f"  snapshot failed: {message}", flush=True)
        return []
    out, off = [], 0
    while off + REC_HDR <= len(blob):
        node = blob[off]
        width, height = struct.unpack_from("<II", blob, off + 1)
        tick_us, capture_us = struct.unpack_from("<QQ", blob, off + 9)
        # The length field sits at offset 25, not 21: node_id(1) + width(4) +
        # height(4) + tick_us(8) + capture_us(8) = 25. Reading it at 21 lands
        # in the high half of capture_us, which is zero for these timestamps,
        # so every record parsed as a zero-length JPEG and the whole capture
        # silently produced no frames.
        length = struct.unpack_from("<I", blob, off + 25)[0]
        off += REC_HDR
        if off + length > len(blob):
            break
        out.append((node, width, height, tick_us, capture_us,
                    blob[off:off + length]))
        off += length
    return out


def main():
    seconds = int(sys.argv[1]) if len(sys.argv) > 1 else 15
    resolution = sys.argv[2] if len(sys.argv) > 2 else "vga"
    os.makedirs(OUT, exist_ok=True)
    for stale in os.listdir(OUT):
        try:
            os.remove(os.path.join(OUT, stale))
        except OSError:
            pass

    print("starting synchronized {} on all nodes".format(resolution))
    start_fleet(resolution)
    # Wait for frames to actually arrive rather than sleeping a fixed guess.
    # A cold start needs the sensor rebuild, FREX arming and the first UDP
    # frames to land; a fixed 9 s settle raced that and every run reported
    # "0 frames" with a 400 from the freshness filter.
    print("  waiting for all nodes to stream", flush=True)
    deadline = time.time() + 45
    seen = set()
    while time.time() < deadline:
        seen = {rec[0] for rec in snapshot()}
        if len(seen) >= len(CAMS):
            break
        time.sleep(1.5)
    if not seen:
        print("  no node is streaming; aborting")
        return
    print(f"  streaming: {sorted(seen)}")

    print(f"capturing {seconds} s - keep the stopwatch in view of every camera")
    seen = set()
    shots = []
    deadline = time.time() + seconds
    while time.time() < deadline:
        for node, w, h, tick, cap, jpeg in snapshot():
            if not jpeg.startswith(b"\xff\xd8"):
                continue
            key = (node, tick, cap)
            if key in seen:
                continue
            seen.add(key)
            shots.append({"node": node, "width": w, "height": h,
                          "tick_us": tick, "capture_us": cap, "jpeg": jpeg})
        time.sleep(0.025)

    # Leave the fleet capturing. Stopping here made every follow-up run start
    # from a cold fleet, and the restart is the fragile step - `mode off` then
    # `mode udp` is exactly the sequence that comes back with frex=0. Run
    # `mode off` by hand when the rig is genuinely finished.

    index = []
    counters = defaultdict(int)
    for shot in shots:
        node = shot["node"]
        name = f"node{node}_{counters[node]:04d}_tick{shot['tick_us']}.jpg"
        counters[node] += 1
        with open(os.path.join(OUT, name), "wb") as handle:
            handle.write(shot["jpeg"])
        index.append({k: v for k, v in shot.items() if k != "jpeg"}
                     | {"file": name, "bytes": len(shot["jpeg"])})
    with open(os.path.join(OUT, "index.json"), "w", encoding="utf-8") as handle:
        json.dump(index, handle, indent=1)

    print(f"\nwrote {len(index)} frames to {OUT}")
    for node in sorted(counters):
        print(f"  node {node}: {counters[node]} frames")

    by_tick = defaultdict(list)
    for row in index:
        by_tick[row["tick_us"]].append(row)
    shared = {t: rows for t, rows in by_tick.items()
              if len({r["node"] for r in rows}) >= 2}
    print(f"\n  {len(by_tick)} trigger slots, {len(shared)} seen by >=2 cameras")

    print("\n  BEST GROUPS TO COMPARE (same tick = same commanded instant):")
    for tick, rows in sorted(shared.items(),
                             key=lambda kv: -len({r["node"] for r in kv[1]}))[:5]:
        nodes = sorted({r["node"] for r in rows})
        caps = [r["capture_us"] for r in rows]
        print(f"\n    tick {tick}  nodes {nodes}  "
              f"capture spread {max(caps) - min(caps)} us")
        for row in sorted(rows, key=lambda r: r["node"]):
            print(f"        {row['file']}")


if __name__ == "__main__":
    main()
