"""Check the firmware's base64 encoder against Python's.

A hand-rolled encoder that is wrong only on the tail (len % 3) produces a JPEG
that still *decodes* but with a corrupt final block - the kind of bug that gets
blamed on the sensor. So compare against the stdlib for every tail length.
"""
import base64
import re
import subprocess
import textwrap
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "main" / "cam_console.c"

# Lift the encoder body straight out of the firmware so this tests the shipped
# code rather than a re-typed copy that can drift from it.
body = re.search(
    r"static void emit_base64\(const uint8_t \*jpeg, size_t len, void \*ctx\)\s*\{(.*?)\n\}",
    SRC.read_text(), re.S)
assert body, "emit_base64 not found in cam_console.c - did it get renamed?"

harness = textwrap.dedent("""
    #include <stdio.h>
    #include <stdint.h>
    #include <stddef.h>
    #include <stdlib.h>

    static void emit_base64(const uint8_t *jpeg, size_t len, void *ctx)
    {%s
    }

    int main(int argc, char **argv)
    {
        size_t len = (size_t)atoi(argv[1]);
        uint8_t *buf = malloc(len);
        for (size_t i = 0; i < len; i++) buf[i] = (uint8_t)((i * 37 + 11) & 0xff);
        emit_base64(buf, len, NULL);
        return 0;
    }
""") % body.group(1)

Path("/tmp/b64check.c").write_text(harness)
subprocess.run(["gcc", "-O1", "-o", "/tmp/b64check", "/tmp/b64check.c"], check=True)

# Cover every tail case (len % 3) plus lengths that straddle the 76-char line
# flush, because that is where an off-by-one in the column counter shows up.
for length in [1, 2, 3, 4, 5, 56, 57, 58, 59, 60, 1024, 4096, 7589]:
    out = subprocess.run(["/tmp/b64check", str(length)],
                         capture_output=True, text=True, check=True).stdout
    assert f"-----BEGIN JPEG {length}-----" in out, f"missing header for {length}"

    payload = "".join(
        line for line in out.splitlines()
        if not line.startswith("-----")
    )
    expect = base64.b64encode(
        bytes(((i * 37 + 11) & 0xff) for i in range(length))).decode()
    assert payload == expect, (
        f"len {length}: encoder disagrees with stdlib\n"
        f"  got {payload[:80]}...\n  exp {expect[:80]}...")

print("emit_base64: ok (matches stdlib for every tail and line-flush case)")
