"""Qualify every camera node against a matrix of capture configurations.

Answers two questions with evidence instead of impressions:
  1. Which configurations (resolution x fps) does the fleet actually sustain?
  2. Is each node viable - does it deliver frames, and are those frames real
     images rather than noise or truncated buffers?

Why this exists: FPS and marker counts cannot see a broken image. A node can
report a healthy frame rate while shipping static, and `cam stats` will look
fine. So every verdict here is taken from DECODED PIXELS.

Verdicts are PEER-RELATIVE, which is the hard-won part. Absolute thresholds
produced repeated false verdicts:
  * "98% dark" is correct for a dark room, not a blank frame.
  * A node at gain 0 reads black and looks broken when it is merely mistuned.
  * A noisy node's "spread 252" looks like great contrast but is full-range
    noise.
A node is judged against what its siblings do in the SAME run, under the same
light, at the same settings. One node unlike three others is the signal.

Usage:
    py -3.11 qualify_nodes.py                    # default matrix
    py -3.11 qualify_nodes.py --res hd --fps 15  # one configuration
    py -3.11 qualify_nodes.py --quick            # short windows

Writes test-output/node-qualification/<timestamp>/report.json plus one
sample JPEG per node per configuration.
"""
import argparse
import io
import json
import os
import re
import statistics
import struct
import time
import urllib.request
from collections import defaultdict
from datetime import datetime

try:
    from PIL import Image
except ImportError:  # pragma: no cover - surfaced at runtime, not in tests
    Image = None

BASE = "http://127.0.0.1:3001"
HDRS = {"Content-Type": "application/json", "x-mocap-studio": "1"}
REC_HDR = 29          # node u8 + w u32 + h u32 + tick u64 + capture u64 + len u32
COLLECTOR = "192.168.137.1"

# Defaults chosen so a node is judged in the state we actually fly it in.
DEFAULT_MATRIX = [("qvga", 15), ("vga", 15), ("hd", 15), ("hd", 10)]
# Exposure is set in ROWS and is only legal below VTS (frame height in rows),
# which changes with resolution: VTS=500 at QVGA, 744 at 720p. A fleet-wide
# constant is therefore wrong - 700 rows is fine at 720p and ILLEGAL at QVGA,
# where the sensor clamps and the frame reads flat. Express it as a fraction
# of the node's own VTS so the same light level is requested everywhere.
GAIN, EXPOSURE_FRACTION = 31, 0.94

# A stop/quiet/start/settle cycle. Rapid mode churn zeroes the WHOLE fleet and
# looks exactly like mass hardware failure, so these waits are load-bearing.
QUIET_S, SETTLE_S, WINDOW_S = 18, 24, 30
QUICK = {"QUIET_S": 8, "SETTLE_S": 12, "WINDOW_S": 15}


# --------------------------------------------------------------------------
# Verdict logic: pure functions, no hardware. See test_qualify_nodes.py.
# --------------------------------------------------------------------------

def flat_tail_rows(rows):
    """Count uniform rows at the bottom - the signature of a truncated frame.

    A decoder that runs out of data fills the remainder with a flat value, so
    a hard seam into constant rows means the frame never finished arriving.
    """
    count = 0
    for row in reversed(rows):
        if row and max(row) - min(row) <= 2:
            count += 1
        else:
            break
    return count


def verdict_for(node, metrics, peers):
    """Classify one node against its peers in the same run.

    `metrics` is that node's measurements; `peers` is the list of sibling
    metric dicts (excluding this node). Returns (verdict, reason).
    """
    if metrics.get("frames", 0) == 0:
        # A node that never started differs from one that started and died;
        # the first is usually a fleet-level settle problem, the second a
        # real node fault. The counters distinguish them.
        counters = metrics.get("counters") or {}
        if counters.get("frames", 0) > 0 or counters.get("tx_sent", 0) > 0:
            return "NOT_ARRIVING", (
                f"node captured {counters.get('frames', 0)} frames and sent "
                f"{counters.get('tx_sent', 0)}, but none reached the hub")
        if not counters:
            return "NO_FRAMES", "delivered nothing and reported no counters"
        return "NOT_STARTED", "node never began capturing (check settle time)"
    if metrics.get("decode_fail", 0) > 0:
        return "DECODE_FAIL", f"{metrics['decode_fail']} frames failed to decode"
    if metrics.get("bad_jpeg", 0) > 0:
        return "CORRUPT", f"{metrics['bad_jpeg']} frames missing SOI/EOI"

    height = metrics.get("height") or 1
    tail = metrics.get("flat_tail", 0)
    if tail > 0.05 * height:
        return "TRUNCATED", (f"{tail} flat rows at the bottom "
                             f"({100.0 * tail / height:.0f}% of the frame)")

    # Peer-relative noise. Absolute limits mislabel dark rooms and mistuned
    # nodes; a sibling comparison does not.
    peer_diffs = [p["neighbour_diff"] for p in peers
                  if p.get("neighbour_diff") is not None]
    mine = metrics.get("neighbour_diff")
    if mine is not None and len(peer_diffs) >= 2:
        median = statistics.median(peer_diffs)
        # +2.0 keeps a quiet fleet (all ~0.3) from flagging on rounding.
        if mine > max(3.0 * median, median + 2.0):
            return "NOISY", (f"neighbour-difference {mine:.2f} vs peer median "
                             f"{median:.2f}")

    peer_rates = [p["fps"] for p in peers if p.get("fps")]
    if peer_rates and metrics.get("fps") is not None:
        median_rate = statistics.median(peer_rates)
        if median_rate > 0 and metrics["fps"] < 0.5 * median_rate:
            return "SLOW", (f"{metrics['fps']:.1f} fps vs peer median "
                            f"{median_rate:.1f}")

    # Only meaningful once the frame is known good: a correctly exposed frame
    # in any lit scene has some tonal spread.
    if metrics.get("p95", 255) - metrics.get("p5", 0) < 6:
        return "FLAT", (f"tonal spread {metrics.get('p95', 0) - metrics.get('p5', 0)}"
                        " - check exposure or a blocked lens")
    return "PASS", ""


# --------------------------------------------------------------------------
# Hardware interaction
# --------------------------------------------------------------------------

def cmd(addr, text, timeout=90):
    body = json.dumps({"cmd": text}).encode()
    req = urllib.request.Request(f"{BASE}/api/nodes/{addr}/command",
                                 data=body, headers=HDRS, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.read().decode().strip()
    except Exception as exc:  # noqa: BLE001
        return getattr(exc, "read", lambda: b"")().decode() or f"ERR {exc}"


def online_nodes():
    with urllib.request.urlopen(f"{BASE}/api/nodes", timeout=30) as r:
        return {int(n["node_id"]): n["ip_address"] for n in json.load(r)
                if n.get("online") and n.get("ip_address")
                and n.get("node_id") is not None}


def read_snapshot():
    """Decode one /api/camera/snapshot payload into records."""
    req = urllib.request.Request(f"{BASE}/api/camera/snapshot", headers=HDRS)
    try:
        blob = urllib.request.urlopen(req, timeout=15).read()
    except Exception:  # noqa: BLE001 - 400/204 simply mean nothing new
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


def node_errors(addr):
    """Counters that reveal a node failing without dropping offline."""
    text = cmd(addr, "cam stats")
    fields = {}
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith(("sync:", "udp budget:", "udp admission:")):
            continue
        for token in line.split():
            key, _, value = token.partition("=")
            if not value:
                continue
            digits = ""
            for ch in value:
                if ch.isdigit() or (ch == "-" and not digits):
                    digits += ch
                else:
                    break
            if digits:
                fields[key] = int(digits)
    return fields


def measure_image(record):
    """Decoded-pixel metrics for one frame."""
    jpeg = record["jpeg"]
    result = {"bytes": len(jpeg),
              "bad_jpeg": 0 if jpeg[:2] == b"\xff\xd8" and jpeg[-2:] == b"\xff\xd9" else 1,
              "decode_fail": 0}
    try:
        img = Image.open(io.BytesIO(jpeg)).convert("L")
    except Exception:  # noqa: BLE001
        result["decode_fail"] = 1
        return result
    w, h = img.size
    px = img.load()
    step_y = max(1, h // 60)
    vals = [px[x, y] for y in range(0, h, step_y)
            for x in range(0, w, max(1, w // 60))]
    diffs = [abs(px[x, y] - px[x - 1, y])
             for y in range(h // 4, 3 * h // 4, max(1, h // 30))
             for x in range(1, w)]
    rows = [[px[x, y] for x in range(0, w, max(1, w // 40))]
            for y in range(h // 2, h)]
    vals.sort()
    result.update({
        "width": w, "height": h,
        "mean": round(sum(vals) / len(vals), 1),
        "p5": vals[len(vals) // 20], "p95": vals[int(len(vals) * 0.95)],
        "neighbour_diff": round(sum(diffs) / len(diffs), 2),
        "flat_tail": flat_tail_rows(rows),
    })
    return result


def wait_for_fleet(nodes, timeout_s):
    """Wait until every node is delivering, instead of trusting a fixed sleep.

    Fixed sleeps are why whole-fleet NO_FRAMES rows appear: after a mode
    change some nodes need far longer than others, and a short settle reports
    a working fleet as dead. Poll until all nodes appear, then return - so a
    fast fleet is not punished and a slow one is not misjudged.
    """
    deadline = time.time() + timeout_s
    live = set()
    while time.time() < deadline:
        for rec in read_snapshot():
            live.add(rec["node"])
        if live >= set(nodes):
            return True, live
        time.sleep(0.5)
    return False, live


def run_config(resolution, fps, nodes, outdir, timing):
    """Bring the fleet to one configuration and measure every node."""
    for addr in nodes.values():
        cmd(addr, "cam pattern off")
        cmd(addr, "mode off")
    time.sleep(timing["QUIET_S"])
    for addr in nodes.values():
        cmd(addr, "collector " + COLLECTOR)
    starts = {n: cmd(a, f"mode udp {fps} {resolution} sync --nomesh")
              for n, a in nodes.items()}

    # Identical tuning everywhere: `mode off` does NOT clear the tune store,
    # so without this a node keeps whatever a previous run left behind.
    # Exposure is derived per node from its OWN VTS, because a row count that
    # is legal at one resolution is out of range at another.
    time.sleep(8)
    exposures = {}
    for node, addr in nodes.items():
        vts = 0
        for line in cmd(addr, "cam tune").splitlines():
            if line.startswith("live:"):
                match = re.search(r"vts=(\d+)", line)
                if match:
                    vts = int(match.group(1))
        rows = max(1, int(vts * EXPOSURE_FRACTION)) if vts else 0
        exposures[node] = rows
        cmd(addr, f"cam rawgain {GAIN}")
        if rows:
            cmd(addr, f"cam rawexp {rows}")

    all_up, live = wait_for_fleet(nodes, timing["SETTLE_S"])
    if not all_up:
        missing = sorted(set(nodes) - live)
        print(f"  (settle: nodes {missing} not delivering yet after "
              f"{timing['SETTLE_S']}s)")
    tune = {n: next((l for l in cmd(a, "cam tune").splitlines()
                     if l.startswith("live:")), "") for n, a in nodes.items()}

    # Counters before and after the window give the node's TRUE capture rate.
    # The snapshot endpoint returns only each node's newest frame and is
    # polled a few times a second, so frames-seen-here is bounded by the poll
    # rate, not by the node. Judging speed on it invents SLOW verdicts.
    before = {n: node_errors(a) for n, a in nodes.items()}
    seen = defaultdict(set)
    samples = defaultdict(list)
    best = {}
    t0 = time.time()
    while time.time() - t0 < timing["WINDOW_S"]:
        for rec in read_snapshot():
            node, tick = rec["node"], rec["tick"]
            if tick in seen[node]:
                continue
            seen[node].add(tick)
            samples[node].append(rec)
            if node not in best or len(rec["jpeg"]) > len(best[node]["jpeg"]):
                best[node] = rec
        time.sleep(0.25)
    elapsed = time.time() - t0
    after = {n: node_errors(a) for n, a in nodes.items()}

    per_node = {}
    for node, addr in sorted(nodes.items()):
        recs = samples.get(node, [])
        a, b = before.get(node, {}), after.get(node, {})
        captured = b.get("frames", 0) - a.get("frames", 0)
        sent = b.get("tx_sent", 0) - a.get("tx_sent", 0)
        metrics = {"frames": len(recs),
                   "fps": round(captured / elapsed, 2) if elapsed else 0.0,
                   "sampled_fps": round(len(recs) / elapsed, 2),
                   "captured": captured, "sent": sent,
                   "dropped": b.get("tx_drop", 0) - a.get("tx_drop", 0),
                   "exposure_rows": exposures.get(node),
                   "start": starts.get(node, "").splitlines()[-1][:70],
                   "tune": tune.get(node, "")[:80],
                   "counters": b}
        if recs:
            # Integrity from a sample of frames, not just the prettiest one.
            picks = recs[:: max(1, len(recs) // 5)][:5]
            measured = [measure_image(r) for r in picks]
            metrics["bad_jpeg"] = sum(m["bad_jpeg"] for m in measured)
            metrics["decode_fail"] = sum(m["decode_fail"] for m in measured)
            good = [m for m in measured if not m["decode_fail"]]
            if good:
                for key in ("width", "height", "mean", "p5", "p95",
                            "neighbour_diff", "flat_tail"):
                    metrics[key] = statistics.median(m[key] for m in good)
            metrics["median_bytes"] = int(
                statistics.median(len(r["jpeg"]) for r in recs))
            name = f"{resolution}-{fps}fps-node{node}.jpg"
            with open(os.path.join(outdir, name), "wb") as fh:
                fh.write(best[node]["jpeg"])
            metrics["sample"] = name
        per_node[node] = metrics

    for node, metrics in per_node.items():
        peers = [m for n, m in per_node.items() if n != node]
        metrics["verdict"], metrics["reason"] = verdict_for(node, metrics, peers)
    return per_node


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--res", action="append", help="resolution (repeatable)")
    ap.add_argument("--fps", type=int, default=None)
    ap.add_argument("--quick", action="store_true", help="short windows")
    args = ap.parse_args()

    if Image is None:
        raise SystemExit("Pillow required: py -3.11 -m pip install pillow")

    timing = dict(QUIET_S=QUIET_S, SETTLE_S=SETTLE_S, WINDOW_S=WINDOW_S)
    if args.quick:
        timing.update(QUICK)
    matrix = ([(r, args.fps or 15) for r in args.res] if args.res
              else DEFAULT_MATRIX)

    nodes = online_nodes()
    if not nodes:
        raise SystemExit("no nodes online - is the Studio up (launch-studio.ps1)?")
    print("nodes:", sorted(nodes))

    stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
    outdir = os.path.join("test-output", "node-qualification", stamp)
    os.makedirs(outdir, exist_ok=True)

    report = {"started": stamp, "gain": GAIN,
              "exposure_fraction": EXPOSURE_FRACTION,
              "configs": []}
    for resolution, fps in matrix:
        print(f"\n=== {resolution} @ {fps} fps ===", flush=True)
        per_node = run_config(resolution, fps, nodes, outdir, timing)
        report["configs"].append({"resolution": resolution, "fps": fps,
                                  "nodes": per_node})
        print(f"  {'node':>4} {'verdict':>12} {'fps':>6} {'exp':>5} {'bytes':>8} "
              f"{'mean':>6} {'diff':>7} {'tail':>5}")
        for node, m in sorted(per_node.items()):
            print(f"  {node:>4} {m['verdict']:>12} {m.get('fps', 0):>6.1f} "
                  f"{m.get('exposure_rows') or 0:>5} "
                  f"{m.get('median_bytes', 0):>8} {m.get('mean', 0):>6.1f} "
                  f"{m.get('neighbour_diff', 0):>7.2f} "
                  f"{m.get('flat_tail', 0):>5}"
                  + (f"   {m['reason']}" if m["reason"] else ""))

    # Per-node summary across the whole matrix: the usability answer.
    print("\n=== node viability ===")
    summary = {}
    for node in sorted(nodes):
        passed = [c["resolution"] + f"@{c['fps']}" for c in report["configs"]
                  if c["nodes"][node]["verdict"] == "PASS"]
        failed = {c["resolution"] + f"@{c['fps']}": c["nodes"][node]["verdict"]
                  for c in report["configs"]
                  if c["nodes"][node]["verdict"] != "PASS"}
        summary[node] = {"pass": passed, "fail": failed}
        state = "USABLE" if passed else "UNUSABLE"
        print(f"  node {node}: {state:>8}  pass={passed or '-'}  fail={failed or '-'}")
    report["summary"] = summary

    path = os.path.join(outdir, "report.json")
    with open(path, "w", encoding="utf-8") as fh:
        json.dump(report, fh, indent=1, default=str)
    print(f"\nreport: {path}")


if __name__ == "__main__":
    main()
