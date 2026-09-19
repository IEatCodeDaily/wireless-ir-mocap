"""Check the sync-sweep verdicts.

These decide which configurations get claimed as "frame synchronized", so the
failure modes matter more than the happy path. Cases encode real behaviour
measured on this fleet.

Run: py -3.11 test_sync_sweep.py   (no hardware needed)
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from sync_sweep import ESTIMATOR_WINDOW_US, verdict  # noqa: E402


def result(**over):
    """A healthy configuration: tight slots, most triggers seen by everyone."""
    base = {
        "slots_all_cameras": 260,
        "slots_seen": 300,
        "full_slot_yield": 0.87,
        "full_slots_per_s": 8.7,
        "spread_min_us": 3,
        "spread_median_us": 171,
        "spread_p95_us": 1630,
        "spread_max_us": 4365,
    }
    base.update(over)
    return base


def test_tight_sync_passes():
    # Measured at 720p: 260/260 shared slots inside the 20 ms window.
    state, _ = verdict(result(), 4)
    assert state == "PASS", state


def test_spread_beyond_the_estimator_window_fails():
    """A slot wider than the window cannot be treated as one instant."""
    state, reason = verdict(result(spread_p95_us=35_000), 4)
    assert state == "LOOSE", f"{state}: {reason}"
    assert "20000" in reason or "estimator" in reason


def test_no_full_slots_is_not_a_pass():
    """Rate is not evidence: nodes can stream fast and never share a slot.

    This was real - every node reported ~15 fps while only 8 slots in 481 had
    all four cameras.
    """
    state, _ = verdict(result(slots_all_cameras=0, full_slot_yield=0.0), 4)
    assert state == "NO_FULL_SLOTS", state


def test_low_yield_is_not_a_pass():
    """Tight slots do not help if the fleet rarely lands in one together.

    8 full slots out of 481 is 1.7% yield with excellent spread - useless for
    triangulation, and it must not read as success.
    """
    state, reason = verdict(
        result(slots_all_cameras=8, slots_seen=481, full_slot_yield=0.017,
               spread_median_us=858, spread_p95_us=1200), 4)
    assert state == "LOW_YIELD", f"{state}: {reason}"


def test_yield_boundary():
    """Just over half the slots is acceptable; well under is not."""
    assert verdict(result(full_slot_yield=0.51), 4)[0] == "PASS"
    assert verdict(result(full_slot_yield=0.49), 4)[0] == "LOW_YIELD"


def test_spread_boundary_is_the_estimator_window():
    assert verdict(result(spread_p95_us=ESTIMATOR_WINDOW_US), 4)[0] == "PASS"
    assert verdict(result(spread_p95_us=ESTIMATOR_WINDOW_US + 1), 4)[0] == "LOOSE"


def test_missing_measurements_never_pass():
    state, _ = verdict(result(spread_p95_us=None), 4)
    assert state == "NO_DATA", state


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print(f"  ok  {name}")
    print("\nPASS: sync verdicts reject loose slots, empty slots and low yield")
