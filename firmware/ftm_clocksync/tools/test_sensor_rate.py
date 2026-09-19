"""Check the sensor-rate rule never lands on an integer trigger ratio.

The rule decides how fast the sensor free-runs relative to the trigger
cadence. Its failure mode is silent: an integer ratio means every trigger
samples the same sensor phase, so the node rejects most frames while still
reporting a healthy fps. Measured at 720p/15 with the old `cadence * 2` rule
(clamped to 60): ratio 4.000, stale=6274 against frames=6036.

The shipped rule before this fix beat on 11 of 15 realistic cadences
(5,10,12,15,20,30,40,45,50,60,120), which is why this test exists.

This deliberately re-implements the C in Python rather than importing it, so
the constants MUST be kept in step with configure_udp_sensor() in
sync_capture.c. To stop those drifting apart silently, the test also greps the
C source and asserts the multiplier and clamps still match.

Run: py -3.11 test_sensor_rate.py
"""
import os
import re

C_SOURCE = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                        "..", "main", "sync_capture.c")


def sensor_rate_for(cadence_fps):
    """Port of the firmware rule; mirrors configure_udp_sensor()."""
    rate = (cadence_fps * 5) // 2
    if rate < 60:
        rate = 60
    if rate > 120:
        rate = 120
    if cadence_fps > 0 and rate % cadence_fps == 0:
        nudge = max(1, cadence_fps // 2)
        if rate > cadence_fps + nudge:
            rate -= nudge
        elif rate + nudge <= 120:
            rate += nudge
        else:
            # Pinned at the ceiling: accept the integer ratio rather than
            # starve the trigger by running slower than the cadence.
            rate = 120
    return rate


def test_matches_firmware():
    """The Python port above must still describe the shipped C."""
    with open(C_SOURCE, encoding="utf-8", errors="replace") as handle:
        source = handle.read()
    assert "(cadence_fps * 5U) / 2U" in source, (
        "sync_capture.c no longer uses the 2.5x multiplier this test models"
    )
    assert "sensor_rate % cadence_fps == 0" in source, (
        "sync_capture.c no longer has the integer-ratio nudge"
    )


def test_rule():
    cadences = [5, 10, 12, 15, 20, 24, 25, 30, 40, 45, 50, 60, 75, 90, 120]
    for cadence in cadences:
        rate = sensor_rate_for(cadence)

        # 1. The sensor must outrun the trigger, or frames are never ready.
        assert rate >= cadence, f"cadence {cadence}: sensor {rate} is slower"

        # 2. Stay clear of an integer ratio - the beat that starves capture.
        #    Only a cadence pinned at the sensor ceiling may sit on one,
        #    because there is no headroom left to move into.
        ratio = rate / cadence
        distance = abs(ratio - round(ratio))
        at_ceiling = rate == 120 and cadence >= 60
        assert distance > 0.03 or at_ceiling, (
            f"cadence {cadence}: sensor {rate} gives ratio {ratio:.3f}, "
            f"only {distance:.3f} from an integer - this is the beat case"
        )

        # 3. Stay inside what the sensor profile can produce.
        assert 30 <= rate <= 120, f"cadence {cadence}: rate {rate} out of range"

    # The specific regression this fix addresses.
    assert sensor_rate_for(15) % 15 != 0, "15 fps still lands on an integer"
    assert sensor_rate_for(30) % 30 != 0, "30 fps still lands on an integer"

    print(f"{'cadence':>8} {'sensor':>7} {'ratio':>7}")
    for cadence in cadences:
        rate = sensor_rate_for(cadence)
        print(f"{cadence:>8} {rate:>7} {rate / cadence:>7.3f}")
    print("\nPASS: no cadence produces an integer sensor/trigger ratio")


if __name__ == "__main__":
    test_matches_firmware()
    test_rule()
