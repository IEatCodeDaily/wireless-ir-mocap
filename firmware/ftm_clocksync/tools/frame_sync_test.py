#!/usr/bin/env python3
"""
frame_sync_test.py -- pull JPEG streams from 2+ nodes in FRAME_SYNC mode,
pair frames by the scheduled tick_us, and report sync quality.

New framing: ['T'][tick_us LE64][cap_us LE64][jpeg_len BE32][jpeg]  (21-byte hdr)

tick_us = the model-aligned scheduled instant (should agree across nodes to
          ~10-50 us = esp_timer jitter).
cap_us  = the sensor's VSYNC time (may differ by up to one frame period due
          to independent sensor XCLK phase).

Usage:
    python tools/frame_sync_test.py 192.168.137.250 192.168.137.61 --frames 50
"""
from __future__ import annotations
import argparse, socket, struct, sys, threading, time, queue

HDR_LEN = 21  # 'T'(1) + tick_us(8) + cap_us(8) + len(4)

def pull_stream(host, port, out_q, max_frames):
    try:
        sock = socket.create_connection((host, port), timeout=5)
    except OSError as e:
        out_q.put(("error", host, str(e))); return
    hello = b""
    while b"\n" not in hello:
        c = sock.recv(64)
        if not c: break
        hello += c
    n = 0
    try:
        while n < max_frames:
            hdr = b""
            while len(hdr) < HDR_LEN:
                c = sock.recv(HDR_LEN - len(hdr))
                if not c: return
                hdr += c
            if hdr[0:1] != b"T":
                idx = hdr.find(b"T")
                if idx < 0: continue
                hdr = hdr[idx:] + sock.recv(HDR_LEN - idx)
                if hdr[0:1] != b"T": continue
            tick_us = struct.unpack("<q", hdr[1:9])[0]
            cap_us  = struct.unpack("<q", hdr[9:17])[0]
            jlen    = struct.unpack(">I", hdr[17:21])[0]
            if jlen == 0 or jlen > 4_000_000: continue
            jpeg = b""
            while len(jpeg) < jlen:
                c = sock.recv(jlen - len(jpeg))
                if not c: return
                jpeg += c
            out_q.put(("frame", host, tick_us, cap_us, jpeg))
            n += 1
    finally:
        sock.close()

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("hosts", nargs="+")
    ap.add_argument("--port", type=int, default=8080)
    ap.add_argument("--frames", type=int, default=50)
    args = ap.parse_args()

    q = queue.Queue()
    threads = []
    for h in args.hosts:
        t = threading.Thread(target=pull_stream, args=(h, args.port, q, args.frames), daemon=True)
        t.start(); threads.append(t)

    frames_by_host = {h: [] for h in args.hosts}
    total = 0
    deadline = time.time() + 40
    while time.time() < deadline and total < args.frames * len(args.hosts):
        try:
            item = q.get(timeout=2)
        except queue.Empty:
            if not any(t.is_alive() for t in threads): break
            continue
        if item[0] == "error":
            print(f"[{item[1]}] ERROR: {item[2]}"); continue
        _, host, tick_us, cap_us, jpeg = item
        frames_by_host[host].append((tick_us, cap_us, jpeg))
        total += 1

    for t in threads: t.join(timeout=2)

    print(f"\n=== collected {total} frames ===")
    for h in args.hosts:
        fl = frames_by_host[h]
        if fl:
            print(f"[{h}] {len(fl)} frames, tick range [{fl[0][0]}, {fl[-1][0]}]")

    if len(args.hosts) < 2: return

    h1, h2 = args.hosts[0], args.hosts[1]
    f1, f2 = frames_by_host[h1], frames_by_host[h2]
    if not f1 or not f2:
        print("not enough frames"); return

    # Pair by grid-aligned delta. Both nodes schedule on the same period grid
    # but their esp_timer clocks have a boot-time offset. Pairing by
    # (tick1 - tick2) mod period finds same-tick frames across the offset.
    all_ticks = sorted([t for t, _, _ in f1] + [t for t, _, _ in f2])
    spacings = [all_ticks[i+1] - all_ticks[i] for i in range(len(all_ticks)-1)]
    spacings = [s for s in spacings if s > 1000]
    period = min(spacings) if spacings else 100000
    print(f"  (detected period: {period} us)")

    tick_deltas = []
    cap_deltas = []
    lat1, lat2 = [], []
    for tick1, cap1, jpg1 in f1:
        best = None
        best_gd = 1e18
        for t2, c2, j2 in f2:
            d = (tick1 - t2) % period
            if d > period / 2: d = period - d
            if d < best_gd:
                best_gd = d
                best = (t2, c2, j2)
        if best:
            t2, c2, j2 = best
            tick_deltas.append(best_gd)
            cd = abs(c2 - cap1)
            cd_g = cd % period
            if cd_g > period / 2: cd_g = period - cd_g
            cap_deltas.append(cd_g)
            lat1.append(cap1 - tick1)
            lat2.append(c2 - t2)

    tick_deltas.sort()
    cap_deltas.sort()
    lat1.sort(); lat2.sort()
    n = len(tick_deltas)

    print(f"\n=== SYNC QUALITY ({n} pairs, paired by tick_us) ===")
    print(f"  TICK delta (scheduler alignment -- should be ~us):")
    print(f"    min={tick_deltas[0]}us  median={tick_deltas[n//2]}us  "
          f"p95={tick_deltas[int(n*0.95)]}us  max={tick_deltas[-1]}us")
    print(f"  CAP delta (incl. sensor VSYNC phase):")
    print(f"    min={cap_deltas[0]}us  median={cap_deltas[n//2]}us  "
          f"p95={cap_deltas[int(n*0.95)]}us  max={cap_deltas[-1]}us")
    if lat1:
        nl = len(lat1)
        print(f"  [{h1}] sensor latency (cap-tick): median={lat1[nl//2]}us min={lat1[0]}us max={lat1[-1]}us")
        print(f"  [{h2}] sensor latency (cap-tick): median={lat2[nl//2]}us min={lat2[0]}us max={lat2[-1]}us")

if __name__ == "__main__":
    main()
