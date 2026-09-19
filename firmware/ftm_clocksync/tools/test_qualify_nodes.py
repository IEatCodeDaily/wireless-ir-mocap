"""Check the node-qualification verdicts against known-bad frame signatures.

The verdict logic is the part that must not be wrong: it decides whether a
node gets replaced. Every case here is a real measurement taken from this
fleet, including the ones that previously produced a WRONG verdict by hand.

Run: py -3.11 test_qualify_nodes.py    (or python3 - no hardware needed)
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from qualify_nodes import flat_tail_rows, verdict_for  # noqa: E402


def healthy(**over):
    """A node measuring like nodes 0/2/3 in a lit room at gain 31/exp 700."""
    base = {"frames": 160, "fps": 15.0, "bad_jpeg": 0, "decode_fail": 0,
            "width": 1280, "height": 720, "mean": 89.0, "p5": 53, "p95": 123,
            "neighbour_diff": 0.48, "flat_tail": 0}
    base.update(over)
    return base


def test_flat_tail():
    varied = [[10, 200, 45] for _ in range(20)]
    assert flat_tail_rows(varied) == 0

    # Truncated frame: decoder filled the tail with a constant.
    truncated = [[10, 200, 45] for _ in range(10)] + [[128, 128, 128]] * 8
    assert flat_tail_rows(truncated) == 8

    # Tolerates dither of +/-1 in an otherwise flat fill.
    nearly = [[10, 200, 45]] + [[128, 129, 128]] * 3
    assert flat_tail_rows(nearly) == 3
    assert flat_tail_rows([]) == 0


def test_healthy_node_passes():
    peers = [healthy(), healthy(neighbour_diff=0.61), healthy(neighbour_diff=0.66)]
    verdict, _ = verdict_for(0, healthy(), peers)
    assert verdict == "PASS", verdict


def test_dark_room_is_not_a_fault():
    """A dark IR scene is ~99% dark with isolated peaks - this is CORRECT.

    Calling it a blank frame was a real false verdict on this fleet.
    """
    dark = healthy(mean=6.8, p5=2, p95=211, neighbour_diff=0.30)
    peers = [dark, dark, dark]
    verdict, _ = verdict_for(0, dark, peers)
    assert verdict == "PASS", verdict


def test_truncated_frame_detected():
    """node1 at 720p: 144 flat rows of 720 after a hard seam."""
    broken = healthy(neighbour_diff=14.0, flat_tail=144)
    peers = [healthy(), healthy(neighbour_diff=0.61), healthy(neighbour_diff=0.66)]
    verdict, reason = verdict_for(1, broken, peers)
    assert verdict == "TRUNCATED", f"{verdict}: {reason}"


def test_noisy_node_detected_against_peers():
    noisy = healthy(neighbour_diff=5.40, median_bytes=85044)
    peers = [healthy(neighbour_diff=0.41), healthy(neighbour_diff=0.45),
             healthy(neighbour_diff=0.56)]
    verdict, reason = verdict_for(1, noisy, peers)
    assert verdict == "NOISY", f"{verdict}: {reason}"


def test_quiet_fleet_does_not_false_flag():
    """All nodes near zero: small absolute gaps must not trip the ratio test.

    0.66 is 2.2x the 0.30 median but only +0.36 in absolute terms - noise in
    the measurement, not a broken node.
    """
    peers = [healthy(neighbour_diff=0.30), healthy(neighbour_diff=0.32),
             healthy(neighbour_diff=0.35)]
    verdict, _ = verdict_for(3, healthy(neighbour_diff=0.66), peers)
    assert verdict == "PASS", verdict


def test_noise_verdict_is_peer_relative_not_absolute():
    """The SAME reading must pass or fail depending on what peers do.

    This is the false-verdict class that wasted hours on this fleet: a fixed
    threshold called a whole grainy-but-working fleet broken, and called a
    quiet fleet healthy when one node was 3x its siblings. Any absolute cutoff
    substituted for the peer comparison must fail this test.
    """
    reading = 2.5

    # Grainy scene, whole fleet alike -> nothing is wrong with this node.
    noisy_fleet = [healthy(neighbour_diff=2.3), healthy(neighbour_diff=2.6),
                   healthy(neighbour_diff=2.4)]
    verdict, _ = verdict_for(0, healthy(neighbour_diff=reading), noisy_fleet)
    assert verdict == "PASS", (
        f"{reading} matches its peers and must pass, got {verdict}")

    # Identical reading, quiet peers -> this node is the outlier.
    quiet_fleet = [healthy(neighbour_diff=0.30), healthy(neighbour_diff=0.31),
                   healthy(neighbour_diff=0.33)]
    verdict, _ = verdict_for(0, healthy(neighbour_diff=reading), quiet_fleet)
    assert verdict == "NOISY", (
        f"{reading} is 8x its peers and must flag, got {verdict}")


def test_exposure_must_fit_vts():
    """Exposure rows must stay below VTS, which CHANGES with resolution.

    The OV5640 requires exposure < VTS. VTS is 500 at QVGA and 744 at 720p, so
    a fleet-wide constant cannot be right: 700 rows is valid at 720p and
    illegal at QVGA, where the sensor clamps and the frame reads flat. This is
    what made healthy nodes report FLAT.
    """
    from qualify_nodes import EXPOSURE_FRACTION

    for vts in (500, 744, 984):
        rows = max(1, int(vts * EXPOSURE_FRACTION))
        assert rows < vts, f"VTS {vts}: exposure {rows} must stay below VTS"
        assert rows > vts * 0.5, (
            f"VTS {vts}: exposure {rows} is too dark to be useful")


def test_no_frames_and_slow():
    peers = [healthy(), healthy(), healthy()]
    assert verdict_for(1, healthy(frames=0), peers)[0] == "NO_FRAMES"
    slow = healthy(frames=25, fps=2.0)
    assert verdict_for(1, slow, peers)[0] == "SLOW"


def test_silent_node_causes_are_distinguished():
    """Zero frames has three causes needing three different responses.

    Treating them alike is how a settle-time artifact got read as hardware
    failure across the whole fleet.
    """
    peers = [healthy(), healthy(), healthy()]

    # Capturing and sending, nothing arrives -> transport/collector fault.
    sending = healthy(frames=0, counters={"frames": 400, "tx_sent": 380})
    assert verdict_for(1, sending, peers)[0] == "NOT_ARRIVING"

    # Node idle -> almost always too short a settle, not a broken node.
    idle = healthy(frames=0, counters={"frames": 0, "tx_sent": 0})
    assert verdict_for(1, idle, peers)[0] == "NOT_STARTED"

    # Unreachable -> cannot even read counters.
    assert verdict_for(1, healthy(frames=0, counters={}), peers)[0] == "NO_FRAMES"


def test_corrupt_and_undecodable():
    peers = [healthy(), healthy(), healthy()]
    assert verdict_for(1, healthy(bad_jpeg=3), peers)[0] == "CORRUPT"
    assert verdict_for(1, healthy(decode_fail=2), peers)[0] == "DECODE_FAIL"


def test_flat_frame_flagged():
    """Blocked lens or a mistuned node: no tonal range at all."""
    flat = healthy(mean=6.4, p5=6, p95=8, neighbour_diff=0.02)
    peers = [healthy(), healthy(), healthy()]
    verdict, reason = verdict_for(0, flat, peers)
    assert verdict == "FLAT", f"{verdict}: {reason}"


def test_truncation_outranks_noise():
    """A truncated frame is also noisy; the specific cause must win."""
    both = healthy(neighbour_diff=19.0, flat_tail=200)
    peers = [healthy(), healthy(), healthy()]
    assert verdict_for(1, both, peers)[0] == "TRUNCATED"


if __name__ == "__main__":
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
            print(f"  ok  {name}")
    print("\nPASS: verdict logic matches every recorded fleet signature")
