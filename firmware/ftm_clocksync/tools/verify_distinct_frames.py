"""Prove two-buffer capture delivers distinct frames, not repeats.

grab time fell from 27.7 ms to ~70 us when the paced Y8 path moved to two
framebuffers. That is not a 400x speedup - the wait moved off the critical
path because the sensor now fills frame N+1 while the detector scans N. The
risk with any such change is that the extra "frames" are the same image
counted twice.

Reads the IRP1 centroid stream straight off the wire and checks the
sensor-supplied capture timestamps, which the firmware cannot fake by
re-delivering a buffer: a repeated frame would repeat its capture_ts.

IRP1 layout (see irp1.rs):
  magic u32 | marker_count u8 | ... | sequence u32 @8 | capture_ts u64 @12
"""
import socket
import struct
import sys
from collections import defaultdict

PORT = 7777


def main(seconds=20):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind(("0.0.0.0", PORT))
    sock.settimeout(seconds)

    seqs = defaultdict(list)
    stamps = defaultdict(list)
    import time
    end = time.time() + seconds
    while time.time() < end:
        try:
            data, addr = sock.recvfrom(2048)
        except socket.timeout:
            break
        if len(data) < 20:
            continue
        seq = struct.unpack_from("<I", data, 8)[0]
        ts = struct.unpack_from("<Q", data, 12)[0]
        seqs[addr[0]].append(seq)
        stamps[addr[0]].append(ts)

    if not seqs:
        print("no IRP1 packets seen on :%d - is tracking running via the API?" % PORT)
        return 1

    for ip in sorted(seqs):
        s, t = seqs[ip], stamps[ip]
        dup_seq = len(s) - len(set(s))
        dup_ts = len(t) - len(set(t))
        gaps = [b - a for a, b in zip(s, s[1:])]
        deltas = sorted(b - a for a, b in zip(t, t[1:]) if b > a)
        med = deltas[len(deltas) // 2] if deltas else 0
        print(f"{ip}:")
        print(f"  packets={len(s)}  duplicate sequences={dup_seq}  duplicate capture_ts={dup_ts}")
        print(f"  sequence steps: {sorted(set(gaps))[:6]}  (1 = no dropped frames)")
        print(f"  median capture_ts delta = {med} us -> {1e6/med if med else 0:.2f} fps")
        verdict = "DISTINCT frames" if dup_ts == 0 and dup_seq == 0 else "REPEATS DETECTED"
        print(f"  verdict: {verdict}")
    return 0


if __name__ == "__main__":
    sys.exit(main(int(sys.argv[1]) if len(sys.argv) > 1 else 20))
