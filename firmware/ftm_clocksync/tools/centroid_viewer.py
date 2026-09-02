#!/usr/bin/env python3
"""
centroid_viewer.py -- listen for IRP1 centroid packets from ESP32-S3 nodes.

Each node in LIVE_TRACK mode sends one UDP datagram per frame:
  header (34 bytes in v2; 32 in v1): magic 'IRP1', version, cam_id, flags, marker_count,
                     seq, capture_us, frame_ready_us, detection_us, tx_us,
                     clock_rev, clock_uncertainty_us, boot_nonce
  per marker (8 bytes): x_q4, y_q4, area, peak_luma, flags

This tool prints live stats and (optionally) draws the centroids on a canvas.

Usage:
    python tools/centroid_viewer.py                 # listen on 0.0.0.0:7777
    python tools/centroid_viewer.py --port 7777 --host 0.0.0.0
    python tools/centroid_viewer.py --csv out.csv   # also log to CSV
"""
from __future__ import annotations

import argparse
import csv
import os
import socket
import struct
import sys
import time
from collections import defaultdict
from dataclasses import dataclass


IRP1_MAGIC = 0x31505249   # 'IRP1' little-endian
HEADER_V1_FMT = "<IBBBBIQHHHHHH"  # final field is legacy u16 nonce/reserved
HEADER_V2_FMT = "<IBBBBIQHHHHHI"  # final field is v2 u32 boot nonce
HEADER_V1_LEN = struct.calcsize(HEADER_V1_FMT)
HEADER_V2_LEN = struct.calcsize(HEADER_V2_FMT)
MARKER_FMT = "<HHHBB"
MARKER_LEN = struct.calcsize(MARKER_FMT)


@dataclass
class Frame:
    cam_id: int
    seq: int
    capture_us: int
    frame_ready_us: int
    detection_us: int
    boot_nonce: int
    markers: list  # list of (x_q4, y_q4, area, peak, flags)


def parse_packet(data: bytes) -> Frame | None:
    if len(data) < HEADER_V1_LEN or data[:4] != b"IRP1":
        return None
    version = data[4]
    if version == 1:
        header_fmt, header_len = HEADER_V1_FMT, HEADER_V1_LEN
    elif version == 2:
        header_fmt, header_len = HEADER_V2_FMT, HEADER_V2_LEN
    else:
        return None
    if len(data) < header_len:
        return None
    magic, ver, cam, flags, count, seq, cap, fr, det, tx, rev, unc, boot_nonce = \
        struct.unpack(header_fmt, data[:header_len])
    expected_len = header_len + count * MARKER_LEN
    if magic != IRP1_MAGIC or len(data) != expected_len:
        return None
    markers = []
    off = header_len
    for _ in range(count):
        x, y, area, peak, mflags = struct.unpack(MARKER_FMT, data[off:off+MARKER_LEN])
        markers.append((x, y, area, peak, mflags))
        off += MARKER_LEN
    return Frame(cam, seq, cap, fr, det, boot_nonce, markers)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--host", default="0.0.0.0")
    ap.add_argument("--port", type=int, default=7777)
    ap.add_argument("--csv", default=None, help="log every packet to this CSV file")
    args = ap.parse_args()

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((args.host, args.port))
    print(f"[centroid_viewer] listening on {args.host}:{args.port}")

    csv_fh = None
    csv_w = None
    if args.csv:
        csv_fh = open(args.csv, "w", newline="")
        csv_w = csv.writer(csv_fh)
        csv_w.writerow(["pc_recv_s", "cam_id", "seq", "capture_us",
                        "frame_ready_us", "detection_us", "marker_count",
                        "markers"])

    # per-camera stats
    stats = defaultdict(lambda: {"frames": 0, "markers": 0, "t0": time.time()})
    last_report = time.time()

    try:
        while True:
            try:
                data, addr = sock.recvfrom(4096)
            except socket.timeout:
                continue
            f = parse_packet(data)
            if not f:
                continue
            t = time.time()
            st = stats[f.cam_id]
            st["frames"] += 1
            st["markers"] += len(f.markers)

            # live line for the first few markers
            if f.markers:
                m = f.markers[0]
                # x_q4 is in 1/16 px
                mx, my = m[0] / 16.0, m[1] / 16.0
                preview = f"  markers: {len(f.markers)}  first=({mx:.1f},{my:.1f}) area={m[2]} peak={m[3]}"
            else:
                preview = "  markers: 0"
            print(f"[cam {f.cam_id}] seq={f.seq:6d} cap_us={f.capture_us} "
                  f"det={f.detection_us}us{preview}")

            if csv_w:
                csv_w.writerow([f"{t:.6f}", f.cam_id, f.seq, f.capture_us,
                                f.frame_ready_us, f.detection_us,
                                len(f.markers),
                                ";".join(f"{m[0]},{m[1]},{m[2]},{m[3]}" for m in f.markers)])
                csv_fh.flush()

            # periodic summary
            if t - last_report > 5:
                for cam_id, s in sorted(stats.items()):
                    elapsed = t - s["t0"]
                    fps = s["frames"] / elapsed if elapsed > 0 else 0
                    avg_m = s["markers"] / s["frames"] if s["frames"] else 0
                    print(f"  --- cam {cam_id}: {s['frames']} frames, {fps:.1f} fps, "
                          f"{avg_m:.1f} markers/frame ---")
                last_report = t

    except KeyboardInterrupt:
        print("\n[centroid_viewer] stopped")
    finally:
        sock.close()
        if csv_fh:
            csv_fh.close()


if __name__ == "__main__":
    main()
