"""Find each node's best exposure/gain and save it for capture.

One fleet-wide exposure cannot serve this rig. Measured at VGA in one room:
node 0 images well at gain 16 / 550 rows, while nodes 2 and 3 are already
blown out there (mean 251) and need 300 rows - about 5x less light for the
same scene. Apply one value and some nodes clip white while others clip
black.

Scoring is by DISTINCT pixel values, not brightness. A frame at mean 6 and a
frame at mean 253 are both `distinct == 1` - equally information-free, opposite
ends, and indistinguishable if you only ask "is it dark?". That mistake drove
several wrong hardware verdicts on this fleet.

Usage:
    py -3.11 calibrate_exposure.py                  # VGA, writes the profile
    py -3.11 calibrate_exposure.py --res hd
    py -3.11 calibrate_exposure.py --apply          # also push to the fleet

Writes test-output/exposure-profile.json:
    {"resolution": "vga", "nodes": {"0": {"exposure_lines": 550, "gain": 16}}}

That file is the `node_exposure` map the Studio's preview config accepts, so
the result can be posted straight to /api/camera/preview.
"""
import argparse
import io
import json
import os
import re
import struct
import time
import urllib.request

try:
    from PIL import Image
except ImportError:  # pragma: no cover
    Image = None

BASE = "http://127.0.0.1:3001"
HDRS = {"Content-Type": "application/json", "x-mocap-studio": "1"}
REC_HDR = 29
COLLECTOR = "192.168.137.1"
PROFILE = os.path.join("test-output", "exposure-profile.json")

# Coarse ladder first: these sensors clip hard, so the usable band is narrow
# and a fine sweep of a clipped region wastes minutes.
#
# The floor matters as much as the ceiling. A first pass starting at gain 8 /
# 15% exposure found nodes 0/2/3 ALREADY saturated (mean 251) at its lowest
# rung, so the real working point was below the sweep and every reported
# "best" was simply the least-blown-out clip. Start at the sensor minimum.
GAINS = (0, 2, 4, 8, 16, 31)
EXPOSURE_FRACTIONS = (0.01, 0.03, 0.06, 0.12, 0.25, 0.5, 0.8)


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


def vts_of(addr):
    for line in cmd(addr, "cam tune").splitlines():
        if line.startswith("live:"):
            match = re.search(r"vts=(\d+)", line)
            if match:
                return int(match.group(1))
    return 0


def snapshot():
    req = urllib.request.Request(f"{BASE}/api/camera/snapshot", headers=HDRS)
    try:
        blob = urllib.request.urlopen(req, timeout=15).read()
    except Exception:  # noqa: BLE001
        return {}
    out, off = {}, 0
    while off + REC_HDR <= len(blob):
        node = blob[off]
        w, h = struct.unpack_from("<II", blob, off + 1)
        length = struct.unpack_from("<I", blob, off + 25)[0]
        off += REC_HDR
        if off + length > len(blob):
            break
        out[node] = (w, h, blob[off:off + length])
        off += length
    return out


def score(record):
    """Distinct pixel values = how much real information the frame carries."""
    w, h, jpeg = record
    try:
        img = Image.open(io.BytesIO(jpeg)).convert("L")
    except Exception:  # noqa: BLE001
        return 0, 0.0
    px = img.load()
    vals = [px[x, y]
            for y in range(0, h, max(1, h // 50))
            for x in range(0, w, max(1, w // 50))]
    return len(set(vals)), sum(vals) / len(vals)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--res", default="vga")
    ap.add_argument("--fps", type=int, default=15)
    ap.add_argument("--apply", action="store_true",
                    help="push the winning values to the fleet when done")
    args = ap.parse_args()

    if Image is None:
        raise SystemExit("Pillow required: py -3.11 -m pip install pillow")

    nodes = online_nodes()
    if not nodes:
        raise SystemExit("no nodes online - is the Studio up?")
    print("nodes:", sorted(nodes))

    for addr in nodes.values():
        cmd(addr, "cam pattern off")
        cmd(addr, "mode off")
    time.sleep(16)
    for addr in nodes.values():
        cmd(addr, "collector " + COLLECTOR)
    for addr in nodes.values():
        cmd(addr, f"mode udp {args.fps} {args.res} sync --nomesh")
    print(f"{args.res} @ {args.fps} fps started; settling")
    time.sleep(22)

    vts = {n: vts_of(a) for n, a in nodes.items()}
    print("VTS per node:", vts)

    best = {n: {"distinct": 0, "exposure_lines": None, "gain": None, "mean": 0}
            for n in nodes}
    print(f"\n  {'gain':>5} {'exp%':>5} " +
          "".join(f"{'n' + str(n):>13}" for n in sorted(nodes)))
    for gain in GAINS:
        for frac in EXPOSURE_FRACTIONS:
            for node, addr in nodes.items():
                rows = max(1, int(vts[node] * frac)) if vts[node] else 0
                cmd(addr, f"cam rawgain {gain}")
                if rows:
                    cmd(addr, f"cam rawexp {rows}")
            time.sleep(6)
            frames = snapshot()
            row = ""
            for node in sorted(nodes):
                if node not in frames:
                    row += f"{'--':>13}"
                    continue
                distinct, mean = score(frames[node])
                row += f"{distinct:>5}/{mean:<7.0f}"
                if distinct > best[node]["distinct"]:
                    best[node] = {
                        "distinct": distinct,
                        "exposure_lines": max(1, int(vts[node] * frac)),
                        "gain": gain,
                        "mean": round(mean, 1),
                    }
            print(f"  {gain:>5} {frac:>5.2f} " + row, flush=True)

    print("\n  best per node (by distinct values):")
    profile = {}
    for node in sorted(nodes):
        b = best[node]
        # A clipped frame is useless at BOTH ends: mean 6 and mean 253 are
        # each distinct==1. Refuse to emit a setting that never escaped the
        # clip, rather than shipping the least-bad clip as a calibration.
        if b["exposure_lines"] is None or b["distinct"] <= 2:
            print(f"    node{node}: NO usable setting found "
                  f"(best distinct {b['distinct']}, mean {b['mean']}) - "
                  f"{'saturated, needs less light' if b['mean'] > 200 else 'too dark, needs more light'}")
            continue
        profile[str(node)] = {"exposure_lines": b["exposure_lines"],
                              "gain": b["gain"]}
        print(f"    node{node}: gain {b['gain']:>2} exposure "
              f"{b['exposure_lines']:>3} -> distinct {b['distinct']:>3}, "
              f"mean {b['mean']}")

    os.makedirs(os.path.dirname(PROFILE), exist_ok=True)
    with open(PROFILE, "w", encoding="utf-8") as fh:
        json.dump({"resolution": args.res, "fps": args.fps, "nodes": profile},
                  fh, indent=1)
    print(f"\n  wrote {PROFILE}")

    if args.apply:
        for node, values in profile.items():
            addr = nodes[int(node)]
            cmd(addr, f"cam rawgain {values['gain']}")
            cmd(addr, f"cam rawexp {values['exposure_lines']}")
        print("  applied to the fleet")


if __name__ == "__main__":
    main()
