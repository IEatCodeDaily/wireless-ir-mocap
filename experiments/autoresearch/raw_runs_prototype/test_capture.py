"""Offline chunk-capture contracts and scalar row-run oracle; no hardware access."""
import argparse
import ctypes as C
import hashlib
import json
import random
import subprocess
from pathlib import Path
from test_native import Run

WRAPPER = r'''
#include "raw_run_capture.h"
__declspec(dllexport) int capture(const uint8_t *pixels, uint16_t w, uint16_t h,
    uint8_t threshold, size_t rows_per_chunk, raw_run_t *runs, size_t capacity,
    size_t *count)
{
    raw_run_capture_t s;
    *count = 0;
    if (!pixels || !rows_per_chunk ||
        !raw_run_capture_begin(&s, UINT64_MAX, runs, capacity, w, h, threshold))
        return 2;
    size_t offset = 0, index = 0;
    while (offset < (size_t)w*h) {
        size_t rows = h - offset/w;
        if (rows > rows_per_chunk) rows = rows_per_chunk;
        if (!raw_run_capture_feed(&s, UINT64_MAX, index++, offset,
                                  pixels+offset, rows*w)) {
            *count = s.encoder.count;
            return s.encoder.overflow ? 1 : 2;
        }
        offset += rows*w;
    }
    *count = s.encoder.count;
    return raw_run_capture_finish(&s, UINT64_MAX, offset, false) ? 0 : 3;
}
#define CHECK(x) do { if (!(x)) return __LINE__; } while (0)
__declspec(dllexport) int contracts(void)
{
    raw_run_capture_t s;
    raw_run_t runs[4];
    uint8_t data[8] = {0,220,255,0,255,0,0,230};
    CHECK(!raw_run_capture_begin(NULL, 7, runs, 4, 4, 2, 220));
    CHECK(!raw_run_capture_feed(NULL, 7, 0, 0, data, 4));
    CHECK(!raw_run_capture_finish(NULL, 7, 8, false));
    for (int failure = 0; failure < 9; ++failure) {
        CHECK(raw_run_capture_begin(&s, 7, runs, 4, 4, 2, 220));
        uint64_t frame = failure == 0 ? 8 : 7;
        size_t index = failure == 1 ? 1 : 0;
        size_t offset = failure == 2 ? 4 : 0;
        const uint8_t *ptr = failure == 3 ? NULL : data;
        size_t bytes = failure == 4 ? 0 : failure == 5 ? 3 :
                       failure == 6 ? 12 : failure == 7 ? SIZE_MAX : 4;
        if (failure == 8) {
            CHECK(raw_run_capture_feed(&s, 7, 0, 0, data, 4));
        }
        CHECK(!raw_run_capture_feed(&s, frame, index, offset, ptr, bytes));
        CHECK(s.encoder.invalid);
        CHECK(!raw_run_capture_finish(&s, 7, 8, false));
    }
    for (int failure = 0; failure < 4; ++failure) {
        CHECK(raw_run_capture_begin(&s, 7, runs, 4, 4, 2, 220));
        CHECK(raw_run_capture_feed(&s, 7, 0, 0, data, failure == 0 ? 4 : 8));
        CHECK(!raw_run_capture_finish(&s, failure == 1 ? 8 : 7,
                                     failure == 2 ? 7 : 8, failure == 3));
        CHECK(!raw_run_capture_feed(&s, 7, 1, 4, data, 4));
    }
    CHECK(raw_run_capture_begin(&s, 7, runs, 4, 4, 2, 220));
    CHECK(raw_run_capture_feed(&s, 7, 0, 0, data, 4));
    CHECK(raw_run_capture_feed(&s, 7, 1, 4, data+4, 4));
    memset(data, 0, sizeof(data)); /* Caller may reuse input immediately. */
    CHECK(raw_run_capture_finish(&s, 7, 8, false));
    CHECK(s.encoder.count == 3 && runs[0].peak == 255 && runs[2].peak == 230);
    CHECK(!raw_run_capture_finish(&s, 7, 8, false));
    CHECK(!raw_run_capture_feed(&s, 7, 2, 8, data, 4));
    CHECK(raw_run_capture_begin(&s, 8, NULL, 0, 4, 2, 220));
    CHECK(raw_run_capture_feed(&s, 8, 0, 0, data, 8));
    CHECK(raw_run_capture_finish(&s, 8, 8, false));
    data[0] = 255;
    CHECK(raw_run_capture_begin(&s, 9, NULL, 0, 4, 2, 220));
    CHECK(!raw_run_capture_feed(&s, 9, 0, 0, data, 8));
    CHECK(s.encoder.overflow && !raw_run_capture_finish(&s, 9, 8, false));
    return 0;
}
'''


def oracle(pixels, width, height, threshold):
    runs = []
    for y in range(height):
        x = 0
        while x < width:
            if pixels[y*width+x] < threshold:
                x += 1
                continue
            start = x
            peak = pixels[y*width+x]
            while x < width and pixels[y*width+x] >= threshold:
                peak = max(peak, pixels[y*width+x])
                x += 1
            runs.append((y, start, x-1, peak, 0))
    return runs


def main():
    if not __debug__:
        raise RuntimeError('Run without Python -O/PYTHONOPTIMIZE: assertions are test gates')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--vcvars', default=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat')
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    source = Path(__file__).resolve().parent
    (out/'wrapper.c').write_text(WRAPPER, encoding='utf8')
    build = out/'build.cmd'
    build.write_text(f'@echo off\ncall "{args.vcvars}" >nul\nif errorlevel 1 exit /b 1\n'
        f'cl /nologo /O2 /DNDEBUG /LD /std:c17 /I"{source}" "{out / "wrapper.c"}" '
        f'/Fo"{out / "wrapper.obj"}" /Fe"{out / "capture.dll"}"\n', encoding='utf8')
    result = subprocess.run(['cmd', '/c', str(build)], cwd=out, capture_output=True, text=True)
    (out/'build.log').write_text(result.stdout+result.stderr, encoding='utf8')
    if result.returncode:
        raise RuntimeError('Native build failed; inspect build.log')
    lib = C.CDLL(str(out/'capture.dll'))
    assert lib.contracts() == 0, 'Native contract check failed'
    lib.capture.argtypes = [C.POINTER(C.c_uint8), C.c_uint16, C.c_uint16,
        C.c_uint8, C.c_size_t, C.POINTER(Run), C.c_size_t, C.POINTER(C.c_size_t)]
    lib.capture.restype = C.c_int
    rng = random.Random(564041)
    cases = 0

    def check(pixels, width, height, threshold, chunk_rows, capacity=8192):
        nonlocal cases
        expected = oracle(pixels, width, height, threshold)
        raw = (C.c_uint8*len(pixels)).from_buffer_copy(bytes(pixels))
        guarded = (Run*(capacity+2))()
        C.memset(C.addressof(guarded), 0xa5, C.sizeof(guarded))
        count = C.c_size_t()
        result = lib.capture(raw, width, height, threshold, chunk_rows,
            C.cast(C.addressof(guarded)+8, C.POINTER(Run)), capacity, C.byref(count))
        assert C.string_at(C.addressof(guarded), 8) == b'\xa5'*8
        assert C.string_at(C.addressof(guarded)+(capacity+1)*8, 8) == b'\xa5'*8
        assert count.value <= capacity
        actual = [(v.y, v.x0, v.x1, v.peak, v.reserved) for v in guarded[1:count.value+1]]
        assert actual == expected[:capacity]
        assert result == (1 if len(expected) > capacity else 0)
        cases += 1

    for threshold in range(256):
        width, height = rng.randrange(1, 43), rng.randrange(1, 35)
        pixels = [rng.choice([0, 255, threshold, rng.randrange(256)]) for _ in range(width*height)]
        for chunk_rows in (1, 3, 8, height+1):
            check(pixels, width, height, threshold, chunk_rows)
    for width, height, chunk_rows in ((320,240,48), (640,480,24),
                                     (1280,720,12), (1280,1024,8), (1920,1080,8)):
        for value in (0, 255):
            check([value]*(width*height), width, height, 220, chunk_rows)
    check([255,0]*9000, 200, 90, 220, 8)  # Explicit bounded overflow.
    report = {'passed': True, 'scalar_oracle_comparisons': cases,
        'contract_checks': 'frame/chunk/offset mismatch, null/zero/partial/oversized input, incomplete frame, independent byte count, event loss, double publication, input reuse, capacity overflow',
        'source_sha256': {name: hashlib.sha256((source/name).read_bytes()).hexdigest()
                          for name in ('raw_runs.h','raw_run_capture.h','test_capture.py')},
        'scope': 'Host only; no DMA ownership, sensor correctness, integration or FPS qualification'}
    (out/'result.json').write_text(json.dumps(report, indent=2), encoding='utf8')
    print(json.dumps(report))


if __name__ == '__main__':
    main()
