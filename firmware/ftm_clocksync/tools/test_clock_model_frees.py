"""Every early return in clock_model refit() must free its working arrays.

refit() allocates four heap arrays (rtts, lx, ly, rtts_sorted) and has several
early returns. The RTT-validity guard returned without freeing any of them,
and because that guard fires on EVERY refit while a node ranges badly, it bled
the heap continuously: node 3 fell from largest_dma=31744 to 768 over 6.7 h
until the camera could no longer allocate its ~61 kB contiguous DMA buffer and
reported "no sensor detected".

The compiler cannot see this and the leak is invisible in a short run, so the
check greps the real source: within refit(), any `return` that happens after an
allocation must be preceded by frees for the arrays live at that point.

Run: python3 test_clock_model_frees.py
"""

import re
import sys
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[1] / "main" / "clock_model.c"
ALLOCATIONS = ["rtts", "lx", "ly", "rtts_sorted"]


def refit_body(text):
    """The refit function body, which is where the working arrays live."""
    start = text.index("static void refit")
    depth = 0
    for index in range(start, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return text[start : index + 1], start
    raise AssertionError("could not find the end of refit()")


def live_arrays_at(body, offset):
    """Which arrays have been malloc'd before this point in the body."""
    prefix = body[:offset]
    return [
        name
        for name in ALLOCATIONS
        if re.search(rf"\b{name}\s*=\s*(?:malloc|calloc)", prefix)
    ]


def main():
    text = SOURCE.read_text(encoding="utf-8", errors="replace")
    body, _ = refit_body(text)

    failures = []
    for match in re.finditer(r"\breturn\b", body):
        offset = match.start()
        live = live_arrays_at(body, offset)
        if not live:
            continue  # returns before any allocation are fine

        # Look back a short window for the frees guarding this return.
        window = body[max(0, offset - 400) : offset]
        missing = [
            name
            for name in live
            # An array is fine if freed here, or if it is the allocation that
            # just failed (its own NULL check frees the others).
            if not re.search(rf"free\s*\(\s*{name}\s*\)", window)
            and not re.search(rf"!\s*{name}\b", window)
        ]
        if missing:
            line = body[:offset].count("\n") + text[: text.index(body)].count("\n") + 1
            failures.append((line, missing))

    if failures:
        print("FAIL: refit() returns that leak their working arrays:")
        for line, missing in failures:
            print(f"  clock_model.c:{line} does not free {', '.join(missing)}")
        return 1

    print(f"ok: every return in refit() frees the arrays live at that point")
    return 0


if __name__ == "__main__":
    sys.exit(main())
