from collections import deque

import pytest

from irtracking.world import _select_timestamp_group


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
