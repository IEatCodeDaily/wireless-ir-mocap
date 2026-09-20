"""Does the tracking field of view match the calibration field of view?

The question that matters for triangulation is NOT whether the sensor crop
registers differ between modes - it is whether a marker at a fixed physical
position lands on the same normalized image coordinate in tracking as it does
in the mode the intrinsics were calibrated at.

Register snapshots cannot answer this: `cam sensorregs` returns a CACHED blob,
which reported 1280x720 for every mode while the delivered JPEGs were correctly
640x480, 1280x720 and 320x240. Measure the delivered pixels instead.

Method: put a bright fixed object in view, capture at each mode, find its
centroid, and convert to a normalized (0..1) coordinate. Same physical point +
same field of view => same normalized coordinate, regardless of pixel count.
A field-of-view change shows up as a normalized shift.
"""
import io
import json
import socket
import sys
import time
import urllib.parse
import urllib.request

STUDIO = "http://127.0.0.1:3001"
HDR = {"Content-Type": "application/json", "x-mocap-studio": "1"}
NODE = "192.168.137.247"


def post(path, data):
    req = urllib.request.Request(
        STUDIO + path, data=json.dumps(data).encode(), headers=HDR, method="POST"
    )
    return urllib.request.urlopen(req, timeout=120).read().decode()


def console(ip, cmd, wait=2.5):
    s = socket.create_connection((ip, 8081), timeout=10)
    s.settimeout(5)
    try:
        try:
            s.recv(4096)
        except Exception:
            pass
        s.sendall(cmd.encode() + b"\n")
        time.sleep(wait)
        data = b""
        try:
            while True:
                c = s.recv(8192)
                if not c:
                    break
                data += c
        except Exception:
            pass
        return data.decode(errors="replace")
    finally:
        s.close()


def grab(res, exposure):
    cfg = {
        "resolution": res, "transport": "udp", "synchronized": True,
        "capture_fps": 10, "prefer_jpeg": True,
        "exposure_lines": exposure, "gain": 8, "white_balance": 1,
        "jpeg_quality": 20,
    }
    session = json.loads(post("/api/camera/configure", cfg))["session"]
    console(NODE, "collector 192.168.137.1", 1.5)
    console(NODE, f"mode udp 10 {res} sync", 3.0)
    time.sleep(5)
    key = urllib.parse.quote(f"net@{NODE}", safe="")
    raw = urllib.request.urlopen(
        f"{STUDIO}/api/nodes/{key}/frame?session={session}", timeout=20
    ).read()
    soi = raw.find(b"\xff\xd8\xff")
    if soi < 0:
        return None
    from PIL import Image
    return Image.open(io.BytesIO(raw[soi:]))


def bright_centroid(im):
    """Centroid of the brightest region, as a normalized (0..1) coordinate."""
    g = im.convert("L")
    w, h = g.size
    px = list(g.get_flattened_data())
    peak = max(px)
    if peak < 40:
        return None, peak, 0
    cut = max(peak - 25, int(peak * 0.85))
    sx = sy = n = 0
    for i, v in enumerate(px):
        if v >= cut:
            sx += i % w
            sy += i // w
            n += 1
    if n == 0:
        return None, peak, 0
    return (sx / n / w, sy / n / h), peak, n


def main():
    # Exposure is in sensor ROWS and must stay under VTS, which differs per
    # mode. Use a value valid for the smallest VTS so no mode blows out.
    exposure = int(sys.argv[1]) if len(sys.argv) > 1 else 200
    print(f"{'mode':<6} {'size':<12} {'peak':>5} {'blob_px':>8}  normalized centroid")
    seen = {}
    for res in ("qvga", "vga", "hd"):
        im = grab(res, exposure)
        if im is None:
            print(f"{res:<6} no frame")
            continue
        c, peak, n = bright_centroid(im)
        seen[res] = c
        size = f"{im.size[0]}x{im.size[1]}"
        if c is None:
            print(f"{res:<6} {size:<12} {peak:>5} {n:>8}  (nothing bright enough)")
        else:
            print(f"{res:<6} {size:<12} {peak:>5} {n:>8}  ({c[0]:.3f}, {c[1]:.3f})")

    print()
    have = {k: v for k, v in seen.items() if v}
    if len(have) < 2:
        print("VERDICT: need a bright fixed object visible in >=2 modes to compare.")
        return
    xs = [v[0] for v in have.values()]
    ys = [v[1] for v in have.values()]
    dx, dy = max(xs) - min(xs), max(ys) - min(ys)
    print(f"normalized spread across modes: dx={dx:.3f} dy={dy:.3f}")
    if dx < 0.05 and dy < 0.05:
        print("VERDICT: same field of view across modes - intrinsics transfer.")
    else:
        print("VERDICT: FIELD OF VIEW DIFFERS - a per-resolution intrinsic is required,")
        print("         and tracking must be calibrated at the resolution it runs at.")


if __name__ == "__main__":
    main()
