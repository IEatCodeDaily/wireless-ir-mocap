"""Check that ota_fleet's pin expectation comes from the build, not a literal.

The old verifier asserted 'gpio=41 identify_gpio=2' while the shipped config
sets identify_gpio=48, so every successful flash was reported as a failure.
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from ota_fleet import expected_gpios  # noqa: E402


def demo(tmp):
    build = Path(tmp) / "build-perf" / "config"
    build.mkdir(parents=True)
    (build / "sdkconfig.h").write_text(
        "#define CONFIG_FTMCS_STROBE_GPIO 41\n"
        "#define CONFIG_FTMCS_IDENTIFY_RGB_GPIO 48\n"
    )
    got = expected_gpios(build.parent)
    assert got == {"strobe": 41, "identify": 48}, got

    # The real node reply. The old literal expectation is what broke.
    mode = "mode: OFF (threshold=180 width=10us gpio=41 identify_gpio=48)"
    assert "gpio=%d identify_gpio=%d" % (got["strobe"], got["identify"]) in mode
    assert "gpio=41 identify_gpio=2" not in mode, "stale literal must not match"

    # A build with different pins must produce a different expectation rather
    # than silently reusing the old one.
    (build / "sdkconfig.h").write_text(
        "#define CONFIG_FTMCS_STROBE_GPIO 7\n"
        "#define CONFIG_FTMCS_IDENTIFY_RGB_GPIO 9\n"
    )
    assert expected_gpios(build.parent) == {"strobe": 7, "identify": 9}

    # Missing header: return nothing so the caller skips the pin check instead
    # of asserting against a guess.
    assert expected_gpios(Path(tmp) / "nope") == {}
    print("ok")


if __name__ == "__main__":
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        demo(tmp)
