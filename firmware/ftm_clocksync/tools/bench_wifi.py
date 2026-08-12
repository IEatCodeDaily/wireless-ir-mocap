#!/usr/bin/env python3
"""
bench_wifi.py -- A/B benchmark for Wi-Fi link + FTM clock-sync quality.

Captures, for a fixed duration:
  * ICMP ping (Windows) to the node -> RTT min/avg/max + packet loss
  * UDP telemetry on :7777 from the node -> RSSI (F= frames) and clock-model
    quality (M= lines: resid_ns_std, resid_ns_max, rtt_med_ns, drift_ppm)

Run once per condition (e.g. label=A "in casing", label=B "screws removed"),
then eyeball or diff the two summaries to see if the casing/metal degrades
the link or the clock sync.

Prereqs:
  * The node must be on Wi-Fi and emitting telemetry to this host:7777.
    Point a node's telemetry at the PC over its console, e.g. via cmd_server
    (TCP :8081):  `collector <PC_IP> 7777`

Example:
  python tools/bench_wifi.py --ip 192.168.137.21 --seconds 60 --label A_in_casing
"""
from __future__ import annotations

import argparse
import re
import socket
import statistics
import subprocess
import sys
import time


def run_ping(ip: str, seconds: int) -> dict:
    """Windows ping for ~seconds; parse RTT + loss."""
    count = max(4, int(seconds))  # 1 packet/sec on Windows by default
    try:
        out = subprocess.run(
            ["ping", "-n", str(count), "-w", "2000", ip],
            capture_output=True, text=True, timeout=seconds + 30,
        ).stdout
    except Exception as e:
        return {"error": str(e)}
    res = {"loss_pct": None, "rtt_min_ms": None, "rtt_avg_ms": None, "rtt_max_ms": None}
    m = re.search(r"Lost = (\d+) \((\d+)%\)", out)
    if m:
        res["loss_pct"] = float(m.group(2))
    m = re.search(r"Minimum = (\d+)ms, Maximum = (\d+)ms, Average = (\d+)ms", out)
    if m:
        res["rtt_min_ms"] = float(m.group(1))
        res["rtt_max_ms"] = float(m.group(2))
        res["rtt_avg_ms"] = float(m.group(3))
    return res


def capture_udp(port: int, seconds: int) -> dict:
    """Listen on UDP :port for `seconds`; collect M= and F= telemetry lines."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("0.0.0.0", port))
    sock.settimeout(1.0)
    rssi = []
    resid_std = []
    resid_max = []
    rtt_med = []
    drift = []
    m_count = 0
    f_count = 0
    end = time.time() + seconds
    while time.time() < end:
        try:
            data, _ = sock.recvfrom(4096)
        except socket.timeout:
            continue
        try:
            line = data.decode("ascii", errors="replace").strip()
        except Exception:
            continue
        if line.startswith("M=model_udp"):
            parts = line.split(" ", 1)
            if len(parts) < 2:
                continue
            fields = parts[1].split(",")
            # role,node_id,model_rev,drift_ppm,resid_ns_std,resid_ns_max,rtt_med_ns,age_us
            if len(fields) < 7:
                continue
            try:
                m_count += 1
                drift.append(float(fields[3]))
                resid_std.append(float(fields[4]))
                resid_max.append(float(fields[5]))
                rtt_med.append(float(fields[6]))
            except ValueError:
                pass
        elif line.startswith("F=frame"):
            parts = line.split(" ", 1)
            if len(parts) < 2:
                continue
            fields = parts[1].split(",")
            # role,node_id,session,frame,T1,T2,T3,T4,rtt_ps,remote_ps,local_ps,rssi
            if len(fields) < 12:
                continue
            try:
                r = float(fields[11])
                if r < 0:  # dBm is negative
                    rssi.append(r)
                    f_count += 1
            except ValueError:
                pass
    sock.close()

    def med(x):
        return statistics.median(x) if x else None

    return {
        "rssi_median_dbm": med(rssi), "rssi_min_dbm": min(rssi) if rssi else None,
        "rssi_n": len(rssi),
        "resid_ns_std_median": med(resid_std), "resid_ns_max_median": med(resid_max),
        "rtt_med_ns_median": med(rtt_med), "drift_ppm_median": med(drift),
        "model_packets": m_count, "frame_packets": f_count,
    }


def fmt(v, unit=""):
    if v is None:
        return "  --  "
    if isinstance(v, float):
        return f"{v:.2f}{unit}"
    return f"{v}{unit}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ip", required=True, help="node IP (for ping)")
    ap.add_argument("--seconds", type=int, default=60, help="capture duration")
    ap.add_argument("--label", default="run", help="condition label (e.g. A_in_casing)")
    ap.add_argument("--port", type=int, default=7777, help="UDP telemetry port")
    args = ap.parse_args()

    print(f"\n=== bench: label={args.label}  ip={args.ip}  {args.seconds}s ===")
    print(f"pinging + listening UDP :{args.port} ...")
    t0 = time.time()
    ping = run_ping(args.ip, args.seconds)
    udp = capture_udp(args.port, args.seconds)
    dt = time.time() - t0

    print(f"\n--- {args.label}  (took {dt:.1f}s) ---")
    print(f"  Ping:        loss = {fmt(ping.get('loss_pct'), '%'):>8}   "
          f"RTT min/avg/max = {fmt(ping.get('rtt_min_ms'),'ms')} / "
          f"{fmt(ping.get('rtt_avg_ms'),'ms')} / {fmt(ping.get('rtt_max_ms'),'ms')}")
    print(f"  RSSI:        median = {fmt(udp['rssi_median_dbm'],' dBm'):>10}   "
          f"min = {fmt(udp['rssi_min_dbm'],' dBm')}   (n={udp['rssi_n']})")
    print(f"  FTM model:   resid_std = {fmt(udp['resid_ns_std_median'],' ns'):>8}   "
          f"resid_max = {fmt(udp['resid_ns_max_median'],' ns')}   "
          f"rtt_med = {fmt(udp['rtt_med_ns_median'],' ns')}")
    print(f"  drift:       {fmt(udp['drift_ppm_median'],' ppm')}")
    print(f"  packets:     model={udp['model_packets']}  frames={udp['frame_packets']}")
    if udp["model_packets"] == 0 and udp["frame_packets"] == 0:
        print("  !! no telemetry received -- is the node pointing UDP at this host:7777?")
    print()


if __name__ == "__main__":
    main()
