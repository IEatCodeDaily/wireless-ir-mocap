#!/usr/bin/env python3
"""
usb_sync_test.py -- multi-port USB serial frame-sync validator.

Opens N serial ports simultaneously, reads the per-frame timing CSV emitted by
each node in FRAME_SYNC mode:
    FS,<node_id>,<tick_us>,<cap_us>,<latency_us>

Pairs frames across nodes by the tick grid (mod period) and reports:
  - TICK delta (scheduler alignment -- should be ~0 us)
  - CAP delta (including FREX latency spread)
  - Per-node latency stats

Usage:
    python tools/usb_sync_test.py COM7 COM12 COM13
    python tools/usb_sync_test.py COM7 COM12 --time 30
"""
from __future__ import annotations
import argparse, re, sys, threading, time
from collections import defaultdict

try:
    import serial
except ImportError:
    print("pip install pyserial"); sys.exit(1)

def reader(port, out_q, stop):
    try:
        s = serial.Serial(port, 115200, timeout=1)
    except OSError as e:
        print(f"[{port}] open fail: {e}"); return
    while not stop.is_set():
        line = s.readline()
        if not line: continue
        try:
            text = line.decode("utf-8", "replace").rstrip()
        except: continue
        m = re.match(r"FS,(\d+),(-?\d+),(-?\d+),(-?\d+)", text)
        if m:
            node_id = int(m.group(1))
            tick = int(m.group(2))
            cap = int(m.group(3))
            lat = int(m.group(4))
            out_q.put((node_id, port, tick, cap, lat))
    s.close()

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("ports", nargs="+", help="serial ports (e.g. COM7 COM12 COM13)")
    ap.add_argument("--time", type=int, default=20, help="collection duration (seconds)")
    args = ap.parse_args()

    import queue
    q = queue.Queue()
    stop = threading.Event()
    threads = []
    for port in args.ports:
        t = threading.Thread(target=reader, args=(port, q, stop), daemon=True)
        t.start(); threads.append(t)

    frames = defaultdict(list)  # node_id -> [(tick, cap, lat)]
    print(f"collecting for {args.time}s from {len(args.ports)} ports...")
    deadline = time.time() + args.time
    count = 0
    while time.time() < deadline:
        try:
            node_id, port, tick, cap, lat = q.get(timeout=1)
            frames[node_id].append((tick, cap, lat))
            count += 1
        except queue.Empty:
            pass
    stop.set()
    time.sleep(1)

    print(f"\n=== collected {count} frames ===")
    for nid in sorted(frames):
        fl = frames[nid]
        print(f"  node {nid}: {len(fl)} frames")

    if len(frames) < 2:
        print("need at least 2 nodes"); return

    # detect period from the most active node
    node_ids = sorted(frames)
    ref = node_ids[0]
    ref_ticks = sorted(t for t, _, _ in frames[ref])
    spacings = [ref_ticks[i+1]-ref_ticks[i] for i in range(len(ref_ticks)-1)]
    spacings = [s for s in spacings if s > 1000]
    period = min(spacings) if spacings else 100000
    print(f"  (period: {period} us)")

    # cross-node deltas: pair each node's frames to the reference by tick grid
    print(f"\n=== CROSS-NODE SYNC (ref=node {ref}) ===")
    for nid in node_ids[1:]:
        f1 = frames[ref]
        f2 = frames[nid]
        tick_deltas = []
        cap_deltas = []
        lat_ref = []
        lat_nid = []
        for tick1, cap1, l1 in f1:
            best = None; best_gd = 1e18
            for tick2, cap2, l2 in f2:
                d = (tick1 - tick2) % period
                if d > period/2: d = period - d
                if d < best_gd:
                    best_gd = d
                    best = (tick2, cap2, l2)
            if best:
                _, cap2, l2 = best
                tick_deltas.append(best_gd)
                cd = abs(cap2 - cap1) % period
                if cd > period/2: cd = period - cd
                cap_deltas.append(cd)
                lat_ref.append(l1)
                lat_nid.append(l2)

        tick_deltas.sort(); cap_deltas.sort()
        lat_ref.sort(); lat_nid.sort()
        n = len(tick_deltas)
        if n == 0:
            print(f"  node {ref} <-> node {nid}: no matching frames"); continue
        print(f"  node {ref} <-> node {nid} ({n} pairs):")
        print(f"    TICK delta: min={tick_deltas[0]}us median={tick_deltas[n//2]}us "
              f"max={tick_deltas[-1]}us")
        print(f"    CAP delta:  min={cap_deltas[0]}us median={cap_deltas[n//2]}us "
              f"max={cap_deltas[-1]}us")
        if lat_ref:
            nr = len(lat_ref)
            print(f"    latency[{ref}]: median={lat_ref[nr//2]}us spread={lat_ref[-1]-lat_ref[0]}us")
            print(f"    latency[{nid}]: median={lat_nid[nr//2]}us spread={lat_nid[-1]-lat_nid[0]}us")

    # per-node latency summary
    print(f"\n=== PER-NODE LATENCY (cap - tick) ===")
    for nid in sorted(frames):
        lats = sorted(l for _, _, l in frames[nid])
        if lats:
            n = len(lats)
            print(f"  node {nid}: min={lats[0]}us median={lats[n//2]}us max={lats[-1]}us "
                  f"spread={lats[-1]-lats[0]}us")

if __name__ == "__main__":
    main()
