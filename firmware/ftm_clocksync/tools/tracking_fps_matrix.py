"""Measure sustained tracking FPS per resolution on every camera node.

The `measured` field in `cam stats` is an instantaneous estimate, so this
samples the cumulative frame counter twice and divides by wall-clock elapsed
time instead - that cannot be inflated by a stale or saturating estimator.

Each resolution is started through the tracking API (so telemetry and the
recorder are wired up exactly as in normal use), given a settle period, then
sampled over a fixed window.
"""
import json
import time
import urllib.request

BASE = "http://127.0.0.1:3001"
HDRS = {"Content-Type": "application/json", "x-mocap-studio": "1"}
SETTLE_S = 12          # paced capture + AEC convergence
WINDOW_S = 25          # sampling window
RESOLUTIONS = ["qvga", "vga", "hd"]


def post(path, payload, timeout=280):
    req = urllib.request.Request(
        BASE + path, data=json.dumps(payload).encode(), headers=HDRS, method="POST")
    try:
        return True, urllib.request.urlopen(req, timeout=timeout).read().decode()
    except Exception as exc:  # noqa: BLE001 - surface the device's own text
        body = getattr(exc, "read", lambda: b"")().decode()
        return False, (body or str(exc))


def cmd(port, text, timeout=120):
    req = urllib.request.Request(
        f"{BASE}/api/nodes/{port}/command",
        data=json.dumps({"cmd": text}).encode(), headers=HDRS, method="POST")
    try:
        return urllib.request.urlopen(req, timeout=timeout).read().decode()
    except Exception as exc:  # noqa: BLE001
        return getattr(exc, "read", lambda: b"")().decode() or str(exc)


def track_fields(port):
    for line in cmd(port, "cam stats").splitlines():
        line = line.strip()
        if line.startswith("track:"):
            fields = {}
            for token in line.split():
                if "=" not in token:
                    continue
                key, _, value = token.partition("=")
                # ESP-IDF log output can be flushed mid-line, gluing a tag onto
                # a value ("frames=58cam_hal:"). Keep the leading digits.
                digits = ""
                for ch in value:
                    if not ch.isdigit() and not (ch in ".-" and not digits):
                        break
                    digits += ch
                fields[key] = digits or value
            return fields
    return {}


def as_int(fields, key):
    try:
        return int(float(fields.get(key, 0)))
    except (TypeError, ValueError):
        return 0


def main():
    nodes = json.load(urllib.request.urlopen(BASE + "/api/nodes", timeout=30))
    cams = sorted((n["node_id"], n["port"]) for n in nodes
                  if n["node_id"] is not None and n["role"] == "NODE")
    print("cameras:", [c[0] for c in cams])

    results = []
    for res in RESOLUTIONS:
        post("/api/tracking/stop", {})
        time.sleep(6)
        ok, reply = post("/api/tracking/start",
                         {"target_node_ids": [c[0] for c in cams], "resolution": res})
        if not ok:
            print(f"\n{res}: START FAILED - {reply.splitlines()[0][:100]}")
            for nid, _ in cams:
                results.append({"resolution": res, "node": nid, "fps": None,
                                "note": "fleet start failed"})
            continue

        time.sleep(SETTLE_S)
        first = {nid: track_fields(port) for nid, port in cams}
        t0 = time.time()
        time.sleep(WINDOW_S)
        second = {nid: track_fields(port) for nid, port in cams}
        elapsed = time.time() - t0

        print(f"\n{res.upper()}  (window {elapsed:.1f}s)")
        for nid, _ in cams:
            a, b = first[nid], second[nid]
            df = as_int(b, "frames") - as_int(a, "frames")
            dm = as_int(b, "markers") - as_int(a, "markers")
            fps = df / elapsed if elapsed > 0 else 0.0
            cap_fail = as_int(b, "capture_fail") - as_int(a, "capture_fail")
            running = b.get("running")
            per_frame = dm / df if df else 0.0
            print(f"  node {nid}: {fps:6.2f} fps  frames={df:5d}  markers={dm:5d} "
                  f"({per_frame:4.2f}/frame)  capfail={cap_fail}  running={running}")
            results.append({"resolution": res, "node": nid, "fps": round(fps, 2),
                            "frames": df, "markers": dm, "capture_fail": cap_fail,
                            "running": running})

    post("/api/tracking/stop", {})
    out = "test-output/tracking-fps-by-resolution.json"
    with open(out, "w", encoding="utf-8") as fh:
        json.dump(results, fh, indent=1)
    print(f"\nwrote {out}")


if __name__ == "__main__":
    main()
