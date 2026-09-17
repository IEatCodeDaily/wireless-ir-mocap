"""Verify the raw DMA ring shrinks to fit scarce internal RAM.

The ring lives in DMA-capable internal RAM, which fragments differently per
board. A node whose largest free block was 48 KB could not serve the 64 KiB
VGA ring and failed camera init with ESP_FAIL, so Y8 VGA tracking would not
start at all; an identical sibling with an 80 KB block was fine.

Compiles the real ftmcs_camera_raw_dma_ring_bytes() against a stub heap so the
sizing rule is checked rather than re-modelled in Python.
"""
import ctypes
import pathlib
import subprocess
import tempfile

SRC = r"""
#include <stddef.h>
#include <stdint.h>
#define MALLOC_CAP_DMA      (1<<3)
#define MALLOC_CAP_INTERNAL (1<<11)

static size_t g_largest;
void set_largest(size_t v) { g_largest = v; }
size_t heap_caps_get_largest_free_block(uint32_t caps) { (void)caps; return g_largest; }

/* Mirrors camera_capture.c's override knob. */
static unsigned s_raw_dma_ring_kib;
void set_override(unsigned kib) { s_raw_dma_ring_kib = kib; }

#include "ring.inc"
"""


def extract_function(path: pathlib.Path) -> str:
    text = path.read_text(encoding="utf-8", errors="replace")
    start = text.index("size_t ftmcs_camera_raw_dma_ring_bytes")
    depth, i, seen = 0, text.index("{", start), False
    while i < len(text):
        if text[i] == "{":
            depth += 1
            seen = True
        elif text[i] == "}":
            depth -= 1
            if seen and depth == 0:
                return text[start:i + 1]
        i += 1
    raise SystemExit("could not extract ftmcs_camera_raw_dma_ring_bytes")


def main() -> None:
    root = pathlib.Path(__file__).resolve().parents[1]
    body = extract_function(root / "main" / "camera_capture.c")

    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        (tmp / "ring.inc").write_text(body, encoding="utf-8")
        (tmp / "t.c").write_text(SRC, encoding="utf-8")
        lib = tmp / "ring.so"
        subprocess.run(
            ["cc", "-shared", "-fPIC", "-I", str(tmp), "-o", str(lib), str(tmp / "t.c")],
            check=True,
        )
        dll = ctypes.CDLL(str(lib))
        dll.ftmcs_camera_raw_dma_ring_bytes.restype = ctypes.c_size_t
        dll.ftmcs_camera_raw_dma_ring_bytes.argtypes = [ctypes.c_uint, ctypes.c_uint]
        dll.set_largest.argtypes = [ctypes.c_size_t]
        dll.set_override.argtypes = [ctypes.c_uint]

        ring = dll.ftmcs_camera_raw_dma_ring_bytes

        # A roomy board keeps the qualified sizes: 64 KiB VGA, 32 KiB QVGA.
        dll.set_override(0)
        dll.set_largest(81920)          # node 0, works
        assert ring(640, 480) == 65536, ring(640, 480)
        assert ring(320, 240) == 32768, ring(320, 240)

        # The board that failed: 48 KB largest block cannot hold 64 KiB plus
        # headroom, so VGA must shrink instead of failing camera init.
        dll.set_largest(49152)          # node 3, ESP_FAIL before this fix
        assert ring(640, 480) == 32768, ring(640, 480)
        assert ring(320, 240) == 32768, ring(320, 240)

        # Severe pressure keeps halving, but never below the 8 KiB floor.
        # 16 KiB needs 16384 + 4096 = 20480 bytes of headroom, so a 20000-byte
        # block is not enough and the loop takes one more step down.
        dll.set_largest(24576)
        assert ring(640, 480) == 16384, ring(640, 480)
        dll.set_largest(1024)
        assert ring(640, 480) == 8192, ring(640, 480)

        # An explicit operator override is honoured even when it will not fit,
        # so A/B testing a size still does what the operator asked.
        dll.set_override(64)
        dll.set_largest(1024)
        assert ring(640, 480) == 65536, ring(640, 480)

    print("ok: raw DMA ring sizing")


if __name__ == "__main__":
    main()
