"""Sweep resolution x fps and report which combinations hold frame sync.

The question this answers: at each resolution, what is the highest fps where
all cameras still capture at the SAME instant? That is the evidence FTM
timesync actually works - not frame rate, and not image quality.

The metric is per-trigger-slot capture spread. Every node stamps each frame
with the trigger tick it answered (`tick_us`) and the instant it actually
captured (`capture_us`), both in hub time. Group frames by tick, and the
spread within a group is how far apart the cameras fired for the same trigger.

    spread = max(capture_us) - min(capture_us) across the nodes in one slot

A configuration passes when enough slots are seen by ALL cameras and the
spread stays small. Rate alone is not evidence: a node can report a healthy
fps while its frames land in different slots from everyone else's.

Yield matters as much as spread. A configuration that only ever gets 2 of 4
cameras into the same slot is useless for triangulation no matter how tight
those two are, so full-fleet slot yield is reported alongside.

Usage:
    py -3.11 sync_sweep.py                       # default matrix
    py -3.11 sync_sweep.py --res vga --fps 10 20 30
    py -3.11 sync_sweep.py --save-footage        # keep one frame set per config

Writes test-output/sync-sweep/<timestamp>/report.json.
"""
import argparse
import json
import os
import re
import statistics
import struct
import time
import urllib.request
from collections import defaultdict
from datetime import datetime

BASE = "http://127.0.0.1:3001"
HDRS = {"Content-Type": "application/json", "x-mocap-studio": "1"}
REC_HDR = 29
COLLECTOR = "192.168.137.1"

# Ladders per resolution. Bigger frames cost more of the shared 1 MB/s UDP
# budget, so the useful ceiling drops as resolution rises; probing far above
# it just burns minutes on configurations that cannot deliver.
DEFAULT_LADDER = {
    "qvga": (10, 15, 20, 30, 45, 60),
    "vga": (5, 10, 15, 20, 30),
    "hd": (5, 8, 10, 15),
}

# The estimator groups frames captured within this window; a slot wider than
# this cannot be triangulated as one instant.
ESTIMATOR_WINDOW_US = 20_000

QUIET_S, SETTLE_S, WINDOW_S = 14, 22, 30


def cmd(addr, text, timeout=90):
    body = json.dumps({"cmd": text}).encode()
    req = urllib.request.Request(f"{BASE}/api/nodes/{addr}/command",
                                 data=body, headers=HDRS, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.read().decode().strip()
    except Exception as exc:  # noqa: BLE001
        return f"ERR {exc}"


def online_nodes():
    with urllib.request.urlopen(f"{BASE}/api/nodes", timeout=30) as r:
        return {int(n["node_id"]): n["ip_address"] for n in json.load(r)
                if n.get("online") and n.get("ip_address")
                and n.get("node_id") is not None}


def initiators(nodes):
    """Responder nodes cannot range themselves and never carry a clock model.

    Excluding them keeps "how many cameras share this slot" honest.
    """
    out = {}
    for node, addr in nodes.items():
        status = cmd(addr, "status")
        if "role=RESPONDER" not in status:
            out[node] = addr
    return out


def read_snapshot():
    req = urllib.request.Request(f"{BASE}/api/camera/snapshot", headers=HDRS)
    try:
        blob = urllib.request.urlopen(req, timeout=15).read()
    except Exception:  # noqa: BLE001
        return []
    out, off = [], 0
    while off + REC_HDR <= len(blob):
        node = blob[off]
        w, h = struct.unpack_from("<II", blob, off + 1)
        tick, capture = struct.unpack_from("<QQ", blob, off + 9)
        length = struct.unpack_from("<I", blob, off + 25)[0]
        off += REC_HDR
        if off + length > len(blob):
            break
        out.append({"node": node, "w": w, "h": h, "tick": tick,
                    "capture": capture, "jpeg": blob[off:off + length]})
        off += length
    return out


def sync_counters(addr):
    fields = {}
    for line in cmd(addr, "cam stats").splitlines():
        if line.strip().startswith("sync:"):
            for key, value in re.findall(r"(\w+)=(-?\d+)", line):
                fields[key] = int(value)
    return fields


def vts_of(addr):
    for line in cmd(addr, "cam tune").splitlines():
        if line.startswith("live:"):
            match = re.search(r"vts=(\d+)", line)
            if match:
                return int(match.group(1))
    return 0


def run_config(resolution, fps, nodes, save_dir=None):
    """Drive one configuration and measure how well the cameras agree."""
    for addr in nodes.values():
        cmd(addr, "mode off")
    time.sleep(QUIET_S)
    for addr in nodes.values():
        cmd(addr, "collector " + COLLECTOR)
    for addr in nodes.values():
        cmd(addr, f"mode udp {fps} {resolution} sync --nomesh")
    time.sleep(SETTLE_S)

    # Exposure is in rows and must stay under VTS, which changes with the
    # capture envelope - a fleet-wide constant is illegal at some resolutions.
    for addr in nodes.values():
        vts = vts_of(addr)
        cmd(addr, "cam rawgain 16")
        if vts:
            cmd(addr, f"cam rawexp {int(vts * 0.5)}")
    time.sleep(6)

    before = {n: sync_counters(a) for n, a in nodes.items()}
    slots = defaultdict(dict)          # tick -> {node: capture_us}
    sizes = defaultdict(list)
    samples = {}
    start = time.time()
    while time.time() - start < WINDOW_S:
        for rec in read_snapshot():
            node, tick = rec["node"], rec["tick"]
            if node in slots[tick]:
                continue
            slots[tick][node] = rec["capture"]
            sizes[node].append(len(rec["jpeg"]))
            if save_dir and node not in samples:
                samples[node] = rec
        time.sleep(0.2)
    elapsed = time.time() - start
    after = {n: sync_counters(a) for n, a in nodes.items()}

    expected = len(nodes)
    full = [s for s in slots.values() if len(s) == expected]
    shared = [s for s in slots.values() if len(s) >= 2]
    spreads = sorted(max(s.values()) - min(s.values()) for s in full)

    per_node_fps = {}
    for node in nodes:
        captured = after[node].get("frames", 0) - before[node].get("frames", 0)
        per_node_fps[node] = round(captured / elapsed, 1) if elapsed else 0.0

    result = {
        "resolution": resolution,
        "requested_fps": fps,
        "slots_seen": len(slots),
        "slots_all_cameras": len(full),
        "slots_two_or_more": len(shared),
        "full_slot_yield": round(len(full) / max(1, len(slots)), 3),
        "full_slots_per_s": round(len(full) / elapsed, 2) if elapsed else 0.0,
        "capture_fps": per_node_fps,
        "median_bytes": {n: int(statistics.median(v))
                         for n, v in sizes.items() if v},
    }
    if spreads:
        result.update({
            "spread_min_us": spreads[0],
            "spread_median_us": spreads[len(spreads) // 2],
            "spread_p95_us": spreads[int(len(spreads) * 0.95)],
            "spread_max_us": spreads[-1],
            "within_window": sum(1 for s in spreads
                                 if s <= ESTIMATOR_WINDOW_US),
        })

    if save_dir and samples:
        for node, rec in samples.items():
            name = f"{resolution}-{fps}fps-node{node}.jpg"
            with open(os.path.join(save_dir, name), "wb") as fh:
                fh.write(rec["jpeg"])

    return result


def verdict(result, expected_nodes):
    """Is this configuration usable for synchronized capture?"""
    if result["slots_all_cameras"] == 0:
        return "NO_FULL_SLOTS", "no trigger was answered by every camera"
    if result.get("spread_p95_us") is None:
        return "NO_DATA", "no measurable slots"
    if result["spread_p95_us"] > ESTIMATOR_WINDOW_US:
        return "LOOSE", (f"p95 spread {result['spread_p95_us']} us exceeds the "
                         f"{ESTIMATOR_WINDOW_US} us estimator window")
    # A configuration that rarely gets everyone into one slot cannot
    # triangulate, however tight the slots it does get.
    if result["full_slot_yield"] < 0.5:
        return "LOW_YIELD", (f"only {result['full_slot_yield'] * 100:.0f}% of "
                             f"slots had all {expected_nodes} cameras")
    return "PASS", ""


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--res", action="append",
                    help="resolution to sweep (repeatable)")
    ap.add_argument("--fps", type=int, nargs="+",
                    help="explicit fps ladder")
    ap.add_argument("--save-footage", action="store_true",
                    help="keep one frame per camera per configuration")
    args = ap.parse_args()

    nodes = online_nodes()
    if not nodes:
        raise SystemExit("no nodes online - is the Studio up?")
    cams = initiators(nodes)
    print(f"cameras: {sorted(cams)}  "
          f"(excluded responder: {sorted(set(nodes) - set(cams))})")

    stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
    outdir = os.path.join("test-output", "sync-sweep", stamp)
    os.makedirs(outdir, exist_ok=True)
    save_dir = outdir if args.save_footage else None

    resolutions = args.res or list(DEFAULT_LADDER)
    report = {"started": stamp, "cameras": sorted(cams),
              "estimator_window_us": ESTIMATOR_WINDOW_US, "configs": []}

    print(f"\n{'res':>5} {'fps':>4} {'full':>5} {'yield':>6} {'slots/s':>8} "
          f"{'med us':>7} {'p95 us':>7} {'max us':>7} {'verdict':>14}")
    for resolution in resolutions:
        ladder = args.fps or DEFAULT_LADDER.get(resolution, (10, 15))
        for fps in ladder:
            result = run_config(resolution, fps, cams, save_dir)
            state, reason = verdict(result, len(cams))
            result["verdict"], result["reason"] = state, reason
            report["configs"].append(result)
            print(f"{resolution:>5} {fps:>4} {result['slots_all_cameras']:>5} "
                  f"{result['full_slot_yield'] * 100:>5.0f}% "
                  f"{result['full_slots_per_s']:>8.1f} "
                  f"{result.get('spread_median_us', 0):>7} "
                  f"{result.get('spread_p95_us', 0):>7} "
                  f"{result.get('spread_max_us', 0):>7} {state:>14}"
                  + (f"  {reason}" if reason else ""), flush=True)

    print("\nbest synchronized configuration per resolution:")
    for resolution in resolutions:
        passing = [c for c in report["configs"]
                   if c["resolution"] == resolution and c["verdict"] == "PASS"]
        if not passing:
            print(f"  {resolution}: none passed")
            continue
        best = max(passing, key=lambda c: c["requested_fps"])
        print(f"  {resolution}: {best['requested_fps']} fps  "
              f"(median spread {best.get('spread_median_us')} us, "
              f"{best['full_slots_per_s']:.1f} full slots/s)")
        report.setdefault("best", {})[resolution] = best["requested_fps"]

    path = os.path.join(outdir, "report.json")
    with open(path, "w", encoding="utf-8") as fh:
        json.dump(report, fh, indent=1)
    print(f"\nreport: {path}")


if __name__ == "__main__":
    main()
