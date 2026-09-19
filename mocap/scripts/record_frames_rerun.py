"""Record synchronized camera frames into Rerun so they can be scrubbed.

Why this exists: the Studio preview shows "view" and "source" FPS that disagree,
and a live view cannot settle whether that gap is a frontend rendering problem
or real frame loss. Historical data can - every frame here is logged against the
trigger tick it answered, so scrubbing shows exactly which node missed which
trigger.

What gets logged, per node:
  camera/node{N}/image      the actual JPEG, on the shared tick timeline
  camera/node{N}/bytes      frame size (encoder health, node 1 ran 3.4x peers)
  camera/node{N}/arrived    1 on ticks this node answered, 0 on ticks it missed
  slot/complete             how many cameras answered each trigger
  slot/spread_us            capture-time spread across the cameras in that slot

The tick timeline is the point: Rerun's scrubber steps trigger by trigger, so a
dropped frame is visibly a gap in one node's row while its peers have data. That
distinguishes "the frame never arrived" from "the frame arrived and the UI did
not draw it" - which is exactly the view-vs-source question.

Usage:
  py -3.11 record_frames_rerun.py --seconds 30 --out footage.rrd
  py -3.11 record_frames_rerun.py --seconds 30            (live viewer)
"""

from __future__ import annotations

import argparse
import struct
import time
import urllib.request
from collections import defaultdict
from pathlib import Path

import rerun as rr

HUB = "http://127.0.0.1:3001"
HDR = {"x-mocap-studio": "1"}
RECORD_HEADER = 29  # node u8 + w u32 + h u32 + tick u64 + capture u64 + len u32


def snapshot():
    try:
        with urllib.request.urlopen(
            urllib.request.Request(f"{HUB}/api/camera/snapshot", headers=HDR), timeout=8
        ) as response:
            return response.read()
    except Exception:  # noqa: BLE001
        return b""


def parse(raw):
    """Yield (node, width, height, tick_us, capture_us, jpeg)."""
    off = 0
    while off + RECORD_HEADER <= len(raw):
        node = raw[off]
        width, height = struct.unpack_from("<II", raw, off + 1)
        tick, capture = struct.unpack_from("<QQ", raw, off + 9)
        length = struct.unpack_from("<I", raw, off + 25)[0]
        payload = raw[off + RECORD_HEADER : off + RECORD_HEADER + length]
        off += RECORD_HEADER + length
        if payload[:2] == b"\xff\xd8":
            yield node, width, height, tick, capture, payload


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--seconds", type=float, default=30.0)
    parser.add_argument("--out", type=Path, default=None)
    parser.add_argument("--poll-ms", type=int, default=8)
    args = parser.parse_args()

    rr.init("mocap_footage", spawn=args.out is None)
    if args.out:
        rr.save(str(args.out))

    # Collect first, log second: the tick timeline needs to know which nodes
    # exist before it can mark a node ABSENT on a tick it missed.
    slots = defaultdict(dict)  # tick -> node -> (capture_us, w, h, jpeg)
    nodes = set()
    start = time.time()
    polls = 0
    while time.time() - start < args.seconds:
        raw = snapshot()
        polls += 1
        for node, width, height, tick, capture, jpeg in parse(raw):
            nodes.add(node)
            slots[tick].setdefault(node, (capture, width, height, jpeg))
        time.sleep(args.poll_ms / 1000.0)

    if not slots:
        raise SystemExit("no frames captured - is a synchronized preview running?")

    first_tick = min(slots)
    for tick in sorted(slots):
        answered = slots[tick]
        # Seconds since the first trigger: a readable scrub axis.
        rr.set_time("tick", duration=(tick - first_tick) / 1e6)
        rr.set_time("trigger", sequence=tick)

        for node in sorted(nodes):
            if node in answered:
                capture, width, height, jpeg = answered[node]
                rr.log(f"camera/node{node}/image", rr.EncodedImage(contents=jpeg, media_type="image/jpeg"))
                rr.log(f"camera/node{node}/bytes", rr.Scalars(len(jpeg)))
                rr.log(f"camera/node{node}/arrived", rr.Scalars(1))
            else:
                # The gap IS the evidence: this node missed this trigger.
                rr.log(f"camera/node{node}/arrived", rr.Scalars(0))

        rr.log("slot/complete", rr.Scalars(len(answered)))
        if len(answered) > 1:
            times = [v[0] for v in answered.values()]
            rr.log("slot/spread_us", rr.Scalars(max(times) - min(times)))

    complete = sum(1 for s in slots.values() if len(s) == len(nodes))
    per_node = {n: sum(1 for s in slots.values() if n in s) for n in sorted(nodes)}
    duration = (max(slots) - first_tick) / 1e6 or 1.0

    print(f"nodes: {sorted(nodes)}")
    print(f"triggers seen: {len(slots)} over {duration:.1f}s ({len(slots)/duration:.1f} triggers/s)")
    print(f"answered by every camera: {complete} ({complete/len(slots)*100:.0f}%)")
    for node, count in per_node.items():
        print(f"  node {node}: {count} frames ({count/len(slots)*100:.0f}% of triggers, {count/duration:.1f} fps)")
    if args.out:
        print(f"\nsaved {args.out}\n  view: rerun {args.out}")


if __name__ == "__main__":
    main()
