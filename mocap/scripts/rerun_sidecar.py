"""Rerun recording sidecar: a separate process Studio can start and stop.

Why a sidecar rather than recording inside the Studio server:

Measured first - a second reader polling /api/camera/snapshot flat out cost
NOTHING (trigger rate 8.6 -> 9.2/s, snapshot p95 24.5 -> 24.3 ms). Reading is
cheap. What is NOT cheap is the other half: JPEG bytes into an .rrd, fsync, and
disk stalls. Doing that on a Studio request thread puts a filesystem hiccup
directly in the path of live preview. A separate process cannot do that - the
worst it can do is fall behind its own queue and drop recorded frames, which is
the right failure.

Design, deliberately boring:

  - one process, one HTTP control port, one recording at a time
  - the capture thread only enqueues; a writer thread does the Rerun work
  - a BOUNDED queue: when the writer falls behind, frames are DROPPED and
    counted, never buffered without limit. A recorder must never grow until it
    takes the machine down with it.

Control API (what the Studio toggle calls):

  POST /record/start  {"source": "preview"|"intrinsic"|"extrinsic"|"tracking",
                       "label": "optional-name"}
  POST /record/stop
  GET  /status        -> {recording, source, path, frames, dropped, seconds}
  GET  /recordings    -> list of finished .rrd files

Run:
  py -3.11 rerun_sidecar.py                 (control port 9091)
  py -3.11 rerun_sidecar.py --port 9091
"""

from __future__ import annotations

import argparse
import json
import queue
import struct
import threading
import time
import urllib.request
from collections import defaultdict
from datetime import datetime
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

import rerun as rr

HUB = "http://127.0.0.1:3001"
HDR = {"x-mocap-studio": "1"}
RECORD_HEADER = 29

# Recordings live beside the MCAP ones, not in gitignored scratch.
STORE = Path(__file__).resolve().parents[1] / "studio" / "recordings" / "rerun"

# Bounded on purpose: a recorder that buffers without limit eventually takes the
# machine with it. Dropping is visible in /status and is the honest failure.
QUEUE_MAX = 240

SOURCES = {"preview", "intrinsic", "extrinsic", "tracking"}


class Recorder:
    def __init__(self):
        self.lock = threading.Lock()
        self.active = False
        self.source = None
        self.path = None
        self.started = 0.0
        self.frames = 0
        self.dropped = 0
        self._queue: queue.Queue | None = None
        self._stop = threading.Event()
        self._threads: list[threading.Thread] = []

    # ---- control -------------------------------------------------------

    def start(self, source: str, label: str | None):
        with self.lock:
            if self.active:
                raise RuntimeError("already recording")
            STORE.mkdir(parents=True, exist_ok=True)
            stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
            name = f"{source}-{stamp}" + (f"-{label}" if label else "") + ".rrd"
            self.path = STORE / name
            self.source = source
            self.started = time.time()
            self.frames = 0
            self.dropped = 0
            self._queue = queue.Queue(maxsize=QUEUE_MAX)
            self._stop.clear()
            self.active = True

        rr.init(f"mocap_{source}")
        rr.save(str(self.path))

        self._threads = [
            threading.Thread(target=self._capture_loop, daemon=True),
            threading.Thread(target=self._writer_loop, daemon=True),
        ]
        for thread in self._threads:
            thread.start()
        return self.path

    def stop(self):
        with self.lock:
            if not self.active:
                raise RuntimeError("not recording")
            self._stop.set()
        for thread in self._threads:
            thread.join(timeout=10)
        with self.lock:
            self.active = False
            path = self.path
        return path

    def status(self):
        with self.lock:
            return {
                "recording": self.active,
                "source": self.source,
                "path": str(self.path) if self.path else None,
                "frames": self.frames,
                "dropped": self.dropped,
                "seconds": round(time.time() - self.started, 1) if self.active else 0,
                "queue_max": QUEUE_MAX,
            }

    # ---- threads -------------------------------------------------------

    def _capture_loop(self):
        """Poll the hub and enqueue. Never blocks on the writer."""
        while not self._stop.is_set():
            try:
                with urllib.request.urlopen(
                    urllib.request.Request(f"{HUB}/api/camera/snapshot", headers=HDR),
                    timeout=8,
                ) as response:
                    raw = response.read()
            except Exception:  # noqa: BLE001
                time.sleep(0.05)
                continue

            off = 0
            while off + RECORD_HEADER <= len(raw):
                node = raw[off]
                width, height = struct.unpack_from("<II", raw, off + 1)
                tick, capture = struct.unpack_from("<QQ", raw, off + 9)
                length = struct.unpack_from("<I", raw, off + 25)[0]
                payload = raw[off + RECORD_HEADER : off + RECORD_HEADER + length]
                off += RECORD_HEADER + length
                if payload[:2] != b"\xff\xd8":
                    continue
                try:
                    self._queue.put_nowait((node, tick, capture, payload))
                except queue.Full:
                    # The writer is behind. Drop and count - never grow.
                    with self.lock:
                        self.dropped += 1
            time.sleep(0.008)

    def _writer_loop(self):
        """Do the expensive work here, off the capture path."""
        seen = defaultdict(set)  # tick -> nodes, to mark absentees
        first_tick = None
        while not (self._stop.is_set() and self._queue.empty()):
            try:
                node, tick, capture, jpeg = self._queue.get(timeout=0.2)
            except queue.Empty:
                continue
            if node in seen[tick]:
                continue
            seen[tick].add(node)
            if first_tick is None:
                first_tick = tick

            # Log against the TRIGGER tick: that is what makes a dropped frame
            # a visible gap when scrubbing, rather than invisible.
            rr.set_time("tick", duration=(tick - first_tick) / 1e6)
            rr.set_time("trigger", sequence=tick)
            rr.log(
                f"camera/node{node}/image",
                rr.EncodedImage(contents=jpeg, media_type="image/jpeg"),
            )
            rr.log(f"camera/node{node}/bytes", rr.Scalars(len(jpeg)))
            rr.log(f"camera/node{node}/arrived", rr.Scalars(1))
            with self.lock:
                self.frames += 1


RECORDER = Recorder()


class Handler(BaseHTTPRequestHandler):
    def _send(self, code, body):
        payload = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "content-type")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_OPTIONS(self):  # noqa: N802 - CORS preflight from the Studio UI
        self._send(200, {})

    def do_GET(self):  # noqa: N802
        if self.path.startswith("/status"):
            self._send(200, RECORDER.status())
        elif self.path.startswith("/recordings"):
            STORE.mkdir(parents=True, exist_ok=True)
            files = sorted(STORE.glob("*.rrd"), key=lambda p: p.stat().st_mtime, reverse=True)
            self._send(200, {
                "store": str(STORE),
                "recordings": [
                    {"name": f.name, "bytes": f.stat().st_size, "path": str(f)}
                    for f in files
                ],
            })
        else:
            self._send(404, {"error": "no such path"})

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        try:
            body = json.loads(self.rfile.read(length) or b"{}")
        except Exception:  # noqa: BLE001
            body = {}

        if self.path.startswith("/record/start"):
            source = str(body.get("source", "preview"))
            if source not in SOURCES:
                self._send(400, {"error": f"source must be one of {sorted(SOURCES)}"})
                return
            try:
                path = RECORDER.start(source, body.get("label"))
            except RuntimeError as exc:
                self._send(409, {"error": str(exc)})
                return
            self._send(200, {"started": True, "source": source, "path": str(path)})
        elif self.path.startswith("/record/stop"):
            try:
                path = RECORDER.stop()
            except RuntimeError as exc:
                self._send(409, {"error": str(exc)})
                return
            self._send(200, {"stopped": True, "path": str(path), **RECORDER.status()})
        else:
            self._send(404, {"error": "no such path"})

    def log_message(self, *args):  # quiet
        pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=9091)
    args = parser.parse_args()
    STORE.mkdir(parents=True, exist_ok=True)
    print(f"rerun sidecar on http://127.0.0.1:{args.port}")
    print(f"recordings -> {STORE}")
    HTTPServer(("127.0.0.1", args.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
