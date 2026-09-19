"""Stream live node telemetry into Rerun.

Rerun already ships with this repo (0.37.0 in mocap/.venv) and mcap_to_rerun.py
already replays recordings, so this adds the missing piece: LIVE telemetry
while the fleet runs, instead of a post-hoc file.

Why Rerun rather than a TSDB: every series here is short-lived experiment
telemetry that is only interesting next to the frames and markers it explains,
which is exactly what Rerun's timeline gives for free. A Prometheus/Influx
deployment would add a service to operate and still need a viewer. If these
series ever need to outlive an experiment or be queried across weeks, revisit -
Rerun .rrd files are recordings, not a queryable store.

Logs, per node:
  heap/*     largest_dma, free_internal   (the leak watch)
  track/*    fps, markers_per_frame, skipped, truncated
  sync/*     frames, tx_sent, send_errors, retries

Usage:
  py -3.11 rerun_telemetry.py --seconds 120
  py -3.11 rerun_telemetry.py --seconds 120 --save telemetry.rrd
"""

from __future__ import annotations

import argparse
import json
import re
import socket
import time
import urllib.request
from pathlib import Path

import rerun as rr

NODES = {0: "192.168.137.247", 1: "192.168.137.77", 3: "192.168.137.241"}
RESPONDER = {2: "192.168.137.169"}  # no camera: the control series


def console(ip, text, wait=1.0, timeout=10):
    try:
        sock = socket.create_connection((ip, 8081), timeout=timeout)
    except Exception:  # noqa: BLE001
        return ""
    try:
        sock.settimeout(timeout)
        sock.recv(64)
        sock.sendall(text.encode() + b"\n")
        time.sleep(wait)
        data = b""
        while True:
            chunk = sock.recv(4096)
            if not chunk:
                break
            data += chunk
            if data.rstrip().endswith(b"ftmcs>"):
                break
        return data.decode(errors="replace")
    except socket.timeout:
        return ""
    finally:
        sock.close()


def health(ip):
    try:
        with urllib.request.urlopen(f"http://{ip}:8082/health", timeout=5) as response:
            return json.loads(response.read().decode())
    except Exception:  # noqa: BLE001
        return {}


def line_fields(text, prefix):
    """Parse `key=value` pairs from the one stats line starting with prefix."""
    line = next((l for l in text.splitlines() if l.startswith(prefix)), "")
    return {m.group(1): m.group(2) for m in re.finditer(r"(\w+)=([\d.]+)", line)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--seconds", type=float, default=120.0)
    parser.add_argument("--interval", type=float, default=2.0)
    parser.add_argument("--save", type=Path, default=None)
    args = parser.parse_args()

    rr.init("mocap_telemetry", spawn=args.save is None)
    if args.save:
        rr.save(str(args.save))

    everything = {**NODES, **RESPONDER}
    start = time.time()
    previous = {}

    while time.time() - start < args.seconds:
        elapsed = time.time() - start
        rr.set_time("wall", duration=elapsed)

        for node, ip in sorted(everything.items()):
            h = health(ip)
            if h:
                # The leak watch: largest_dma falling over time is the signal.
                rr.log(f"heap/node{node}/largest_dma", rr.Scalars(h.get("largest_dma", 0)))
                rr.log(f"heap/node{node}/free_internal", rr.Scalars(h.get("free_internal", 0)))
                rr.log(f"heap/node{node}/uptime_s", rr.Scalars(h.get("uptime_us", 0) / 1e6))

            if node not in NODES:
                continue  # responder has no camera counters

            stats = console(ip, "cam stats")
            if not stats:
                continue

            track = line_fields(stats, "track:")
            sync = line_fields(stats, "sync:")

            if track:
                frames = float(track.get("frames", 0))
                markers = float(track.get("markers", 0))
                key = (node, "track")
                before = previous.get(key)
                previous[key] = (elapsed, frames, markers)
                if before:
                    dt = elapsed - before[0]
                    df = frames - before[1]
                    dm = markers - before[2]
                    if dt > 0:
                        rr.log(f"track/node{node}/fps", rr.Scalars(df / dt))
                    if df > 0:
                        # markers is CUMULATIVE; only the delta is meaningful
                        rr.log(f"track/node{node}/markers_per_frame", rr.Scalars(dm / df))
                rr.log(f"track/node{node}/measured", rr.Scalars(float(track.get("measured", 0))))
                rr.log(f"track/node{node}/skipped", rr.Scalars(float(track.get("skipped", 0))))
                rr.log(f"track/node{node}/truncated", rr.Scalars(float(track.get("truncated", 0))))
                rr.log(f"track/node{node}/peak_last", rr.Scalars(float(track.get("peak_last", 0))))

            if sync:
                rr.log(f"sync/node{node}/frames", rr.Scalars(float(sync.get("frames", 0))))
                rr.log(f"sync/node{node}/tx_sent", rr.Scalars(float(sync.get("tx_sent", 0))))

            budget = line_fields(stats, "udp budget")
            if budget:
                rr.log(f"sync/node{node}/send_errors", rr.Scalars(float(budget.get("send_errors", 0))))
                rr.log(f"sync/node{node}/send_retries", rr.Scalars(float(budget.get("send_retries", 0))))

            admission = line_fields(stats, "udp admission")
            if admission and float(admission.get("copied", 0)):
                per_frame = float(admission["copied_bytes"]) / float(admission["copied"])
                rr.log(f"sync/node{node}/bytes_per_frame", rr.Scalars(per_frame))

        time.sleep(args.interval)

    print(f"logged {args.seconds:.0f}s of telemetry")
    if args.save:
        print(f"saved to {args.save}  (view: rerun {args.save})")


if __name__ == "__main__":
    main()
