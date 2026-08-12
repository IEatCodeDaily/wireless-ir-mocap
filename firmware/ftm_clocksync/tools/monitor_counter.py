#!/usr/bin/env python3
"""
monitor_counter.py -- sync-validation display + JPEG stream inspector.

Two modes (can run together):

  1. COUNTER mode (default): a full-screen window showing a large integer that
     increments once per monitor refresh (vsync-locked). Point 2+ synced
     cameras at this screen; if they capture the same integer, their captures
     agree to within one refresh window. Higher refresh = tighter bound.

  2. STREAM mode (--host <node_ip>): connects to a node's JPEG TCP stream
     (port 8080), decodes the new framed protocol
        [magic 'T'][8-byte LE capture_us][4-byte BE jpeg_len][jpeg bytes]
     and prints the capture timestamps + saves frames. Use this to confirm the
     trigger is firing and the timestamps are sane before pointing at the screen.

Usage:
    # Just the counter (for pointing cameras at):
    python tools/monitor_counter.py

    # Counter + inspect one node's stream:
    python tools/monitor_counter.py --host 192.168.1.50

    # Inspect a stream without the counter (headless):
    python tools/monitor_counter.py --host 192.168.1.50 --no-counter

Dependencies:
    pip install pygame numpy
    # for --host decoding (optional):
    pip install opencv-python
"""
from __future__ import annotations

import argparse
import socket
import struct
import sys
import time


# ---------------------------------------------------------------------------
# STREAM CLIENT: parse [magic 'T'][cap_us LE64][len BE32][jpeg] frames
# ---------------------------------------------------------------------------
def stream_client(host: str, port: int, out_dir: str | None, limit: int):
    print(f"[stream] connecting to {host}:{port} ...")
    try:
        sock = socket.create_connection((host, port), timeout=5)
    except OSError as e:
        print(f"[stream] connect failed: {e}")
        return

    # Read the hello line first: "FTMCS1 <w> <h>\n"
    hello = b""
    while b"\n" not in hello:
        chunk = sock.recv(64)
        if not chunk:
            break
        hello += chunk
    print(f"[stream] hello: {hello.decode(errors='replace').strip()}")

    have_cv2 = True
    try:
        import cv2
        import numpy as np
    except ImportError:
        have_cv2 = False
        print("[stream] opencv not installed; will log timestamps only (no decode/save)")

    count = 0
    t0 = time.time()
    try:
        while count < limit:
            # read 13-byte header: magic(1) + cap_us(8) + len(4)
            hdr = _recvn(sock, 13)
            if hdr is None:
                print("[stream] header EOF")
                break
            if hdr[0:1] != b"T":
                print(f"[stream] bad magic: {hdr[0]:#x}; resyncing")
                # resync: look for 'T'
                idx = hdr.find(b"T", 1)
                if idx < 0:
                    continue
                hdr = hdr[idx:] + _recvn(sock, 13 - idx)
                if hdr[0:1] != b"T":
                    continue
            cap_us = struct.unpack("<q", hdr[1:9])[0]
            jlen = struct.unpack(">I", hdr[9:13])[0]
            if jlen == 0 or jlen > 4_000_000:
                print(f"[stream] implausible jpeg len {jlen}; dropping")
                continue
            jpeg = _recvn(sock, jlen)
            if jpeg is None:
                print("[stream] jpeg EOF")
                break
            count += 1
            now = time.time()
            if count % 10 == 0 or count <= 3:
                print(f"[stream] frame {count}: cap_us={cap_us} jpeg={jlen}B "
                      f"({count/(now-t0):.1f} fps)")
            if have_cv2 and out_dir:
                arr = np.frombuffer(jpeg, dtype=np.uint8)
                img = cv2.imdecode(arr, cv2.IMREAD_COLOR)
                if img is not None:
                    fn = f"{out_dir}/frame_{count:05d}.jpg"
                    cv2.imwrite(fn, img)
    except KeyboardInterrupt:
        pass
    finally:
        sock.close()
        print(f"[stream] done: {count} frames in {time.time()-t0:.1f}s")


def _recvn(sock: socket.socket, n: int) -> bytes | None:
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            return None
        buf.extend(chunk)
    return bytes(buf)


# ---------------------------------------------------------------------------
# COUNTER WINDOW: vsync-locked integer display for sync validation
# ---------------------------------------------------------------------------
def counter_window(refresh_hint: int | None):
    try:
        import pygame
    except ImportError:
        print("[counter] pygame not installed; install with: pip install pygame")
        return

    pygame.init()
    # vsync=1 locks the flip to the monitor refresh; SCALED gives a stable
    # fullscreen surface on any resolution.
    flags = pygame.FULLSCREEN | pygame.SCALED
    try:
        screen = pygame.display.set_mode((1280, 720), flags, vsync=1)
    except pygame.error:
        screen = pygame.display.set_mode((1280, 720), flags)
    pygame.display.set_caption("FTMCS sync counter")
    clock = pygame.time.Clock()

    # fonts
    big = pygame.font.SysFont("consolas,couriernew,monospace", 240, bold=True)
    small = pygame.font.SysFont("consolas,couriernew,monospace", 28)

    counter = 0
    running = True
    fps_t0 = time.time()
    fps_count = 0
    while running:
        for ev in pygame.event.get():
            if ev.type == pygame.QUIT:
                running = False
            elif ev.type == pygame.KEYDOWN and ev.key == pygame.K_ESCAPE:
                running = False

        screen.fill((0, 0, 0))
        txt = big.render(f"{counter:012d}", True, (255, 255, 255))
        rect = txt.get_rect(center=screen.get_rect().center)
        screen.blit(txt, rect)

        fps_count += 1
        elapsed = time.time() - fps_t0
        info = small.render(
            f"counter={counter}  refresh~{fps_count/elapsed:.0f}Hz  ESC to quit",
            True, (120, 200, 120))
        screen.blit(info, (20, 20))

        pygame.display.flip()
        counter += 1
        clock.tick()   # vsync governs the rate

    pygame.quit()


# ---------------------------------------------------------------------------
def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--host", default=None, help="node IP to pull a JPEG stream from")
    ap.add_argument("--port", type=int, default=8080)
    ap.add_argument("--no-counter", action="store_true", help="don't show the counter window")
    ap.add_argument("--out", default=None, help="dir to save decoded frames (needs opencv)")
    ap.add_argument("--limit", type=int, default=1000000, help="max frames to pull")
    args = ap.parse_args()

    if args.host and args.no_counter:
        stream_client(args.host, args.port, args.out, args.limit)
    elif args.host:
        # run the stream client in a background thread, counter in foreground
        import threading
        t = threading.Thread(target=stream_client,
                             args=(args.host, args.port, args.out, args.limit),
                             daemon=True)
        t.start()
        counter_window(None)
    else:
        counter_window(None)


if __name__ == "__main__":
    main()
