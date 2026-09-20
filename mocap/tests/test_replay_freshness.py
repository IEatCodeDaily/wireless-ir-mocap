"""Regression: replay must group by capture time and expire stale cameras.

The old replay kept an unbounded latest-value cache with no timestamps, so a
camera that stopped delivering kept pairing its last position with every
future frame from its peers - rendering a confident, low-reprojection-error
false depth change instead of a no-quorum gap.

Runnable without pytest:  python tests/test_replay_freshness.py
"""
import importlib.util
import sys
from collections import deque
from pathlib import Path

_REPLAY = Path(__file__).resolve().parents[1] / "scripts" / "mcap_to_rerun.py"


def _load_replay():
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    spec = importlib.util.spec_from_file_location("mcap_to_rerun", _REPLAY)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _record(capture_us, y=0.0, flags=0x01, row_period_ns=0):
    return {
        "capture_us": capture_us,
        "row_period_ns": row_period_ns,
        "flags": flags,
        "markers": [{"x": 320.0, "y": y}],
    }


def _demo():
    replay = _load_replay()

    # 1. Capture time comes from the node's hub clock, not the host log time.
    #    Two nodes logged 1 s apart by the host but captured 5 ms apart must
    #    end up 5 ms apart, or grouping measures Wi-Fi queuing, not exposure.
    offset = []
    a = replay._capture_time_s(_record(10_000_000), 50_000_000_000, offset)
    b = replay._capture_time_s(_record(10_005_000), 51_000_000_000, offset)
    assert abs((b - a) - 0.005) < 1e-9, f"capture separation {b - a}"

    # 2. Rolling shutter: a marker at row 400 with a 25.75 us row period is
    #    captured 10.3 ms after row 0, over half the 20 ms sync window.
    offset = []
    row0 = replay._capture_time_s(_record(10_000_000, y=0.0, row_period_ns=25_750),
                                  0, offset)
    row400 = replay._capture_time_s(_record(10_000_000, y=400.0, row_period_ns=25_750),
                                    0, offset)
    assert abs((row400 - row0) - 0.0103) < 1e-9, f"row offset {row400 - row0}"

    # 3. An invalid clock model must fall back to host log time: a raw
    #    boot-relative capture_us is not comparable across nodes.
    offset = []
    host = replay._capture_time_s(_record(999, flags=0x00), 7_000_000_000, offset)
    assert host == 7.0, host

    # 4. THE DEFECT: a camera that stopped delivering must not pair forever.
    markers = [{"x": 320.0, "y": 240.0}]
    buffers = {
        0: deque([(1.000, markers)], maxlen=2),   # dead camera, one old sample
        1: deque([(9.000, markers)], maxlen=2),   # live camera, 8 s later
    }
    group = replay._next_group(buffers)
    assert group is None, f"8 s-apart samples must not form a group, got {group}"
    assert not buffers[0], "the globally oldest stale sample must be dropped"
    assert list(buffers[1]) == [(9.000, markers)], "live camera must be kept"

    # 5. Positive control: genuinely synchronized samples still group and are
    #    consumed, so the same pair cannot be triangulated twice.
    buffers = {
        0: deque([(2.000, markers)], maxlen=2),
        1: deque([(2.005, markers)], maxlen=2),
    }
    group = replay._next_group(buffers)
    assert group is not None and set(group) == {0, 1}, group
    assert replay._next_group(buffers) is None, "group must be consumed"

    # 6. One camera alone is never a group.
    assert replay._next_group({0: deque([(3.0, markers)])}) is None

    print("replay freshness regression: ok (capture-time grouping, rolling "
          "shutter offset, host fallback, stale expiry, consumption)")


def test_replay_groups_on_capture_time_and_expires_stale():
    _demo()


if __name__ == "__main__":
    sys.exit(_demo())
