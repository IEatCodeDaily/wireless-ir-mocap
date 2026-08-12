#!/usr/bin/env python3
"""
collect.py -- PC-side collector for the FTM clock-sync firmware.

Reads:
  * serial CSV streams from one or more ESP32 boards (hub + node[s])
  * UDP "M" model packets from nodes (optional)

Writes:
  * one timestamped CSV per serial source into -o <dir>
  * one combined CSV of all UDP model packets into <dir>/udp_models.csv

On Ctrl-C it prints a short summary of the last clock model per node and exits.

Usage:
    python tools/collect.py --port COM6 COM7 --udp 0.0.0.0:7777 -o logs

Dependencies:  pip install pyserial
"""
from __future__ import annotations

import argparse
import csv
import datetime as dt
import os
import queue
import signal
import socket
import statistics
import sys
import threading
import time
from pathlib import Path

try:
    import serial  # pyserial
except ImportError:
    sys.stderr.write("This script needs pyserial:  pip install pyserial\n")
    raise


STOP = threading.Event()


def utc_stamp() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def serial_worker(port: str, out_q: "queue.Queue[tuple[str, str]]") -> None:
    """Stream lines from one serial port into the queue tagged with the port."""
    try:
        ser = serial.Serial(port, baudrate=115200, timeout=1)
    except OSError as e:
        sys.stderr.write(f"[{port}] cannot open: {e}\n")
        return
    sys.stderr.write(f"[{port}] connected @115200\n")
    while not STOP.is_set():
        try:
            line = ser.readline()
        except OSError as e:
            sys.stderr.write(f"[{port}] read error: {e}\n")
            break
        if not line:
            continue
        try:
            text = line.decode("utf-8", errors="replace").rstrip("\r\n")
        except Exception:
            continue
        if text:
            out_q.put((port, text))
    ser.close()
    sys.stderr.write(f"[{port}] closed\n")


def udp_worker(addr: tuple[str, int], out_q: "queue.Queue[tuple[str, str]]") -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind(addr)
    except OSError as e:
        sys.stderr.write(f"[udp] cannot bind {addr}: {e}\n")
        return
    sock.settimeout(1.0)
    sys.stderr.write(f"[udp] listening on {addr[0]}:{addr[1]}\n")
    while not STOP.is_set():
        try:
            data, peer = sock.recvfrom(2048)
        except socket.timeout:
            continue
        except OSError as e:
            sys.stderr.write(f"[udp] recv error: {e}\n")
            break
        text = data.decode("utf-8", errors="replace").rstrip("\r\n")
        if text:
            out_q.put((f"udp:{peer[0]}", text))
    sock.close()
    sys.stderr.write("[udp] closed\n")


def parse_summary(fields: list[str]):
    """Parse an 'S' session-summary row into a dict, or None on bad shape.

    Schema (must match telemetry.c):
      S,role,node_id,session,n,n_inlier,a,b,offset_ps,resid_ns_std,
        resid_ns_max,r2,rtt_med_ns,rtt_p95_ns,model_rev,valid
    """
    if len(fields) < 16:
        return None
    try:
        slope = float(fields[6])
        return {
            "node_id": int(fields[2]),
            "session": int(fields[3]),
            "n_inlier": int(fields[5]),
            "drift_ppm": (slope - 1.0) * 1e6,   # derive from slope a
            "resid_ns_std": float(fields[9]),
            "resid_ns_max": float(fields[10]),
            "rtt_med_ns": float(fields[12]),
            "valid": int(fields[15]),
        }
    except (ValueError, IndexError):
        return None


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--port", nargs="+", default=["COM6", "COM7"],
                    help="serial port(s) (default: COM6 COM7)")
    ap.add_argument("--udp", default=None,
                    help="UDP listen addr host:port (e.g. 0.0.0.0:7777); omit to skip")
    ap.add_argument("-o", "--out", default="logs", help="output directory")
    ap.add_argument("--baud", type=int, default=115200)
    args = ap.parse_args()

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    stamp = utc_stamp()
    # one CSV per source, plus a combined UDP log
    writers: dict[str, csv.writer] = {}
    files: dict[str, object] = {}
    def get_writer(tag: str):
        if tag not in writers:
            safe = tag.replace("/", "_").replace(":", "_")
            path = out_dir / f"ftmcs_{safe}_{stamp}.csv"
            fh = open(path, "w", newline="", encoding="utf-8")
            files[tag] = fh
            w = csv.writer(fh)
            w.writerow(["pc_recv_utc", "source_line"])
            writers[tag] = w
        return writers[tag]

    udp_path = out_dir / f"udp_models_{stamp}.csv"
    udp_fh = open(udp_path, "w", newline="", encoding="utf-8")
    udp_w = csv.writer(udp_fh)
    udp_w.writerow(["pc_recv_utc", "peer", "row"])

    q: "queue.Queue[tuple[str, str]]" = queue.Queue(maxsize=100000)
    threads = []
    for p in args.port:
        t = threading.Thread(target=serial_worker, args=(p, q), daemon=True)
        t.start()
        threads.append(t)
    if args.udp:
        host, _, port = args.udp.partition(":")
        if not port:
            sys.stderr.write("--udp must be host:port\n")
            return 2
        t = threading.Thread(target=udp_worker,
                             args=((host, int(port)), q), daemon=True)
        t.start()
        threads.append(t)

    # latest summary per node, for the final report
    latest: dict[int, dict] = {}

    def on_signal(signum, frame):
        STOP.set()
    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGTERM, on_signal)

    sys.stderr.write(f"collecting -> {out_dir} (Ctrl-C to stop)\n")
    while not STOP.is_set() or not q.empty():
        try:
            tag, text = q.get(timeout=0.5)
        except queue.Empty:
            continue
        recv = dt.datetime.now(dt.timezone.utc).isoformat()
        if tag.startswith("udp:"):
            peer = tag[4:]
            udp_w.writerow([recv, peer, text])
            udp_fh.flush()
            # also mirror to console for visibility
            if text.startswith("M,"):
                sys.stdout.write(f"[mdl {peer}] {text}\n")
                sys.stdout.flush()
            continue
        w = get_writer(tag)
        w.writerow([recv, text])
        # flush lightly so the file is usable mid-run
        fields = text.split(",")
        if fields and fields[0] == "S":
            summ = parse_summary(fields)
            if summ:
                latest[summ["node_id"]] = summ
        if fields and fields[0] in ("S", "#") and not fields[0].startswith("# "):
            sys.stdout.write(f"[{tag}] {text}\n")
            sys.stdout.flush()

    for fh in files.values():
        fh.close()
    udp_fh.close()

    # ---- summary ----
    print("\n========== latest model per node ==========")
    if not latest:
        print("(no 'S' summary rows received)")
    for nid in sorted(latest):
        s = latest[nid]
        print(f"node {nid}: session={s['session']:>3}  inliers={s['n_inlier']:>3}  "
              f"resid_std={s['resid_ns_std']:7.2f} ns  resid_max={s['resid_ns_max']:8.2f} ns  "
              f"drift={s['drift_ppm']:+7.2f} ppm  rtt_med={s['rtt_med_ns']:7.1f} ns  "
              f"valid={s['valid']}")
    print("===========================================")
    print(f"CSV files in {out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
