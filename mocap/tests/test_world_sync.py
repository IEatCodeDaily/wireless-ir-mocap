from collections import deque
from queue import Empty, Queue

import numpy as np
import pytest

from irtracking.world import _select_timestamp_group, _triangulation_worker
import irtracking.world as world


def _sample(timestamp, label):
    return (timestamp, label)


def test_timestamp_group_handles_different_camera_frame_rates():
    buffers = {
        0: deque([_sample(0.000, "0a"), _sample(0.033, "0b"), _sample(0.066, "0c"), _sample(0.099, "0d")]),
        1: deque([_sample(0.000, "1a"), _sample(0.100, "1b")]),
        2: deque([_sample(0.020, "2a"), _sample(0.070, "2b"), _sample(0.120, "2c")]),
    }

    group = _select_timestamp_group(buffers, maximum_skew_seconds=0.075)

    assert {camera_id: value[1] for camera_id, value in group.items()} == {
        0: "0d",
        1: "1b",
        2: "2c",
    }
    assert max(value[0] for value in group.values()) - min(value[0] for value in group.values()) == pytest.approx(0.021)


def test_timestamp_group_drops_only_stale_sample_when_skew_is_too_large():
    buffers = {
        0: deque([_sample(0.0, "stale")]),
        1: deque([_sample(1.0, "new")]),
    }

    assert _select_timestamp_group(buffers, maximum_skew_seconds=0.075) is None
    assert not buffers[0]
    assert list(buffers[1]) == [_sample(1.0, "new")]


class _StopWhenDrained:
    """Finite `running` flag: clears itself once the input queue is exhausted."""

    def __init__(self):
        self.active = True

    def is_set(self):
        return self.active


class _FiniteQueue:
    def __init__(self, items, running):
        self._items = iter(items)
        self._running = running

    def get(self, timeout=None):
        try:
            return next(self._items)
        except StopIteration:
            self._running.active = False
            raise Empty


class _NoOpTracker:
    """The defect precedes association, so geometry is irrelevant here."""

    def __init__(self, **kwargs):
        pass

    def update(self, *args):
        return [], {}


def test_worker_gate_uses_group_sequence_not_camera_frame_counters(monkeypatch):
    """Camera frame counters must not overwrite the group chronology gate.

    Before the fix, unpacking each camera tuple into `frame_number` replaced
    the reconstruction group id with the last camera's own counter, so the
    `frame_number <= last_frame_number` gate then discarded every ordinary
    group until the group sequence overtook that counter. Three groups in,
    only one result came out.
    """
    monkeypatch.setattr(world, "SpatiotemporalMarkerTracker", _NoOpTracker)
    running = _StopWhenDrained()
    # Realistic pre-existing per-camera counters: camera 0 at 100+, camera 1 at 200+.
    groups = [
        (
            group_id,
            {
                0: (group_id / 30.0, 0, None, None, [], [], None, 100 + group_id),
                1: (group_id / 30.0, 1, None, None, [], [], None, 200 + group_id),
            },
        )
        for group_id in range(3)
    ]
    results = Queue()

    _triangulation_worker(_FiniteQueue(groups, running), results, running)

    emitted = []
    while not results.empty():
        emitted.append(results.get()[0])
    assert emitted == [0, 1, 2], f"expected every group, got {emitted}"
