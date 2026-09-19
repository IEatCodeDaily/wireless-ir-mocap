"""Serve recorded framesync footage to a Rerun web viewer.

Rerun's web viewer is a normal HTTP page, so Studio can embed it in an iframe
rather than requiring the desktop app - this is the server half of "Rerun inside
Studio". It intentionally does NOT touch the Studio server or frontend, so it
can land while other work is in flight there; wiring the iframe is a one-line
frontend change against the URL this prints.

Two modes:

  --rrd FILE    serve an existing recording (scrub past footage)
  --record N    capture N seconds of live framesync footage first, then serve it

The recording logic is shared with record_frames_rerun.py, which stays the
command-line path. Frames are logged against the trigger tick they answered, so
a dropped frame is a visible gap in one node's row while its peers have data -
the thing that distinguishes real loss from a rendering problem.

Usage:
  py -3.11 serve_footage_rerun.py --record 30
  py -3.11 serve_footage_rerun.py --rrd test-output/footage.rrd
"""

from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path

import rerun as rr

sys.path.insert(0, str(Path(__file__).resolve().parent))

from record_frames_rerun import parse, snapshot  # noqa: E402

DEFAULT_WEB_PORT = 9090
DEFAULT_GRPC_PORT = 9876


def record_live(seconds: float, poll_ms: int = 8):
    """Log live framesync footage into the active recording stream."""
    from collections import defaultdict

    slots = defaultdict(dict)
    nodes = set()
    start = time.time()
    while time.time() - start < seconds:
        for node, width, height, tick, capture, jpeg in parse(snapshot()):
            nodes.add(node)
            slots[tick].setdefault(node, (capture, width, height, jpeg))
        time.sleep(poll_ms / 1000.0)

    if not slots:
        raise SystemExit("no frames captured - is a synchronized preview running?")

    first = min(slots)
    for tick in sorted(slots):
        answered = slots[tick]
        rr.set_time("tick", duration=(tick - first) / 1e6)
        rr.set_time("trigger", sequence=tick)
        for node in sorted(nodes):
            if node in answered:
                _, _, _, jpeg = answered[node]
                rr.log(
                    f"camera/node{node}/image",
                    rr.EncodedImage(contents=jpeg, media_type="image/jpeg"),
                )
                rr.log(f"camera/node{node}/bytes", rr.Scalars(len(jpeg)))
                rr.log(f"camera/node{node}/arrived", rr.Scalars(1))
            else:
                rr.log(f"camera/node{node}/arrived", rr.Scalars(0))
        rr.log("slot/complete", rr.Scalars(len(answered)))
        if len(answered) > 1:
            times = [v[0] for v in answered.values()]
            rr.log("slot/spread_us", rr.Scalars(max(times) - min(times)))

    complete = sum(1 for s in slots.values() if len(s) == len(nodes))
    print(f"recorded {len(slots)} triggers, {complete} complete ({complete/len(slots)*100:.0f}%)")
    return slots, nodes


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rrd", type=Path, help="serve an existing recording")
    parser.add_argument("--record", type=float, help="record N seconds live, then serve")
    parser.add_argument("--web-port", type=int, default=DEFAULT_WEB_PORT)
    parser.add_argument("--grpc-port", type=int, default=DEFAULT_GRPC_PORT)
    args = parser.parse_args()

    if not args.rrd and not args.record:
        parser.error("pass --rrd FILE or --record SECONDS")

    rr.init("mocap_footage")
    # serve_web_viewer hosts the viewer page; serve_grpc carries the data.
    rr.serve_web_viewer(web_port=args.web_port, open_browser=False)
    rr.serve_grpc(grpc_port=args.grpc_port)

    if args.record:
        record_live(args.record)
    else:
        if not args.rrd.exists():
            raise SystemExit(f"no such recording: {args.rrd}")
        rr.log_file_from_path(str(args.rrd))
        print(f"serving {args.rrd}")

    url = f"http://127.0.0.1:{args.web_port}"
    print(f"\nRerun web viewer: {url}")
    print(f"Embed in Studio:  <iframe src=\"{url}?url=rerun%2Bhttp://127.0.0.1:{args.grpc_port}/proxy\" />")
    print("Ctrl-C to stop.")
    try:
        while True:
            time.sleep(1)
    except KeyboardInterrupt:
        print("stopped")


if __name__ == "__main__":
    main()
