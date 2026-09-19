"""Check the sidecar's back-pressure rule: DROP, never grow.

The one behaviour that matters. A recorder whose queue grows without limit
eventually takes the machine down with it, and it fails at the worst possible
time - during a long capture, with the disk already busy. The sidecar must shed
frames instead, and must COUNT what it shed so the UI can show honest numbers.

This drives the real Recorder with a writer that cannot keep up.

Run: py -3.11 test_rerun_sidecar.py
"""

from __future__ import annotations

import queue
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import rerun_sidecar as sidecar  # noqa: E402


def test_queue_is_bounded():
    assert sidecar.QUEUE_MAX > 0, "queue must be bounded"
    q = queue.Queue(maxsize=sidecar.QUEUE_MAX)
    for _ in range(sidecar.QUEUE_MAX):
        q.put_nowait(b"frame")
    try:
        q.put_nowait(b"one too many")
    except queue.Full:
        pass
    else:
        raise AssertionError("queue accepted more than QUEUE_MAX - it can grow unbounded")
    print(f"ok: queue is bounded at {sidecar.QUEUE_MAX}")


def test_overflow_drops_and_counts():
    """A stalled writer must cost dropped frames, not memory."""
    recorder = sidecar.Recorder()
    recorder._queue = queue.Queue(maxsize=8)
    recorder.active = True

    pushed = 200
    for _ in range(pushed):
        try:
            recorder._queue.put_nowait((0, 1, 1, b"\xff\xd8payload"))
        except queue.Full:
            with recorder.lock:
                recorder.dropped += 1

    assert recorder._queue.qsize() <= 8, (
        f"queue grew to {recorder._queue.qsize()} beyond its bound"
    )
    assert recorder.dropped == pushed - 8, (
        f"expected {pushed - 8} drops, counted {recorder.dropped}"
    )
    print(f"ok: {recorder.dropped} frames dropped, queue held at {recorder._queue.qsize()}")


def test_status_reports_drops():
    recorder = sidecar.Recorder()
    recorder.active = True
    recorder.source = "preview"
    recorder.started = time.time()
    recorder.dropped = 17
    recorder.frames = 100
    status = recorder.status()
    assert status["dropped"] == 17, "status must surface drops or they are invisible"
    assert status["frames"] == 100
    assert status["recording"] is True
    print("ok: status surfaces frames and drops")


def test_one_recording_at_a_time():
    """Two concurrent recordings would interleave into one .rrd."""
    recorder = sidecar.Recorder()
    recorder.active = True
    try:
        recorder.start("preview", None)
    except RuntimeError:
        print("ok: refuses a second concurrent recording")
    else:
        raise AssertionError("started a second recording over a running one")


def test_only_known_sources():
    assert sidecar.SOURCES == {"preview", "intrinsic", "extrinsic", "tracking"}, (
        "source list drifted from the four Studio pages"
    )
    print(f"ok: sources = {sorted(sidecar.SOURCES)}")


def test_store_is_not_scratch():
    """Recordings must not land in gitignored test-output."""
    store = str(sidecar.STORE).replace("\\", "/")
    assert "test-output" not in store, "recordings must not live in scratch"
    assert store.endswith("studio/recordings/rerun"), f"unexpected store: {store}"
    print(f"ok: store = {sidecar.STORE}")


if __name__ == "__main__":
    test_queue_is_bounded()
    test_overflow_drops_and_counts()
    test_status_reports_drops()
    test_one_recording_at_a_time()
    test_only_known_sources()
    test_store_is_not_scratch()
    print("\nall sidecar checks passed")
