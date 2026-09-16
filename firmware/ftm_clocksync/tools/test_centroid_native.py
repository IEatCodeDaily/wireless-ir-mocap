"""Host-only differential regression of the actual firmware detector (MSVC).

No device/network access. PIE uses a scalar contract emulator: these tests check
the C caller's alignment, tails and output, NOT ESP32 vector instructions/timing.
Run with Python on a VS 2022 Developer Command Prompt, or pass --vcvars.
"""
import argparse
import ctypes as C
import hashlib
import json
import math
from pathlib import Path
import random
import subprocess


class Centroid(C.Structure):
    _fields_ = [(n, t) for n, t in zip(
        ('x', 'y', 'area', 'peak', 'flags', 'min_x', 'min_y', 'max_x', 'max_y'),
        (C.c_uint16, C.c_uint16, C.c_uint16, C.c_uint8, C.c_uint8,
         C.c_uint16, C.c_uint16, C.c_uint16, C.c_uint16))]


def oracle(pixels, w, h, threshold, minimum, maximum, cap, eccentric):
    """Independent pixel flood fill: no run scanner or union-find."""
    seen, components = set(), []
    for start, value in enumerate(pixels):
        if value < threshold or start in seen:
            continue
        todo, group = [start], []
        seen.add(start)
        while todo:
            i = todo.pop()
            group.append(i)
            x, y = i % w, i // w
            for yy in range(max(0, y - 1), min(h, y + 2)):
                for xx in range(max(0, x - 1), min(w, x + 2)):
                    j = yy * w + xx
                    if j not in seen and pixels[j] >= threshold:
                        seen.add(j)
                        todo.append(j)
        area = len(group)
        if not minimum <= area <= maximum:
            continue
        xs, ys = [i % w for i in group], [i // w for i in group]
        if eccentric:
            cx, cy = sum(xs) / area, sum(ys) / area
            xx = sum((x - cx)**2 for x in xs) / area
            yy = sum((y - cy)**2 for y in ys) / area
            xy = sum((x - cx)*(y - cy) for x, y in zip(xs, ys)) / area
            root = math.sqrt((xx - yy)**2 + 4*xy*xy)
            major, minor = (xx + yy + root)/2, (xx + yy - root)/2
            ecc = math.sqrt(max(0, 1 - minor/major)) if major > 1e-12 else 0
            if ecc > 0.9:
                continue
        components.append(((16*sum(xs) + area//2)//area,
                           (16*sum(ys) + area//2)//area, area,
                           max(pixels[i] for i in group), 0,
                           min(xs), min(ys), max(xs), max(ys)))
    return sorted(components, key=lambda c: (c[6], c[5]))[:cap]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--vcvars', default=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat')
    parser.add_argument('--output', type=Path, default=Path('test-output/centroid-native'))
    args = parser.parse_args()
    main_dir = Path(__file__).resolve().parents[1] / 'main'
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    stubs = {
        'esp_attr.h': '#define COREDUMP_DRAM_ATTR\n',
        'esp_heap_caps.h': '#include <stdlib.h>\n#define MALLOC_CAP_INTERNAL 1\n#define MALLOC_CAP_8BIT 2\n#define MALLOC_CAP_SPIRAM 4\n#define heap_caps_malloc(n,c) malloc(n)\n',
        'esp_log.h': '#include <stdio.h>\n#define ESP_LOGE(tag,...) do {fprintf(stderr,__VA_ARGS__);fputc(10,stderr);} while(0)\n',
        'freertos/FreeRTOS.h': '', 'freertos/task.h': '#define taskYIELD() ((void)0)\n',
        'sdkconfig.h': '#define CONFIG_FTMCS_CENTROID_PIE 1\n#define CONFIG_IDF_TARGET_ESP32S3 1\n',
        'soc/soc_caps.h': '#define SOC_SIMD_INSTRUCTION_SUPPORTED 1\n',
    }
    for name, content in stubs.items():
        path = output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
    source = main_dir / 'centroid_detector.c'
    wrapper = r'''
#include <stdint.h>
#include <stddef.h>
#include <assert.h>
#define __attribute__(x)
static unsigned host_ctz(unsigned x) { unsigned n=0; assert(x); while(!(x&1)) {x>>=1;n++;} return n; }
#define __builtin_ctz host_ctz
#include "centroid_detector.c"
#include "preview_cadence.h"
#include "udp_send_retry.h"
#include "udp_byte_pacer.h"
typedef struct { unsigned failures, calls, waits, total_ms; bool fatal, cancel; } retry_fixture;
static bool fixture_send(void *context, bool *retryable) {
    retry_fixture *f=context; ++f->calls;
    if(f->calls>f->failures) return true;
    *retryable=!f->fatal; return false;
}
static bool fixture_pause(void *context, unsigned ms) {
    retry_fixture *f=context; ++f->waits; f->total_ms+=ms; return !f->cancel;
}
__declspec(dllexport) int retry_contract_test(void) {
    for(unsigned failures=0;failures<=6;failures++) {
        retry_fixture f={.failures=failures}; unsigned retries=99;
        bool ok=udp_send_retry(&f,fixture_send,fixture_pause,&retries);
        assert(ok==(failures<=4));
        assert(f.calls==(failures<4?failures+1:5));
        assert(retries==(failures<4?failures:4));
        assert(f.total_ms<=15);
    }
    retry_fixture fatal={.failures=9,.fatal=true}; unsigned retries=99;
    assert(!udp_send_retry(&fatal,fixture_send,fixture_pause,&retries));
    assert(fatal.calls==1 && fatal.waits==0 && retries==0);
    retry_fixture cancel={.failures=9,.cancel=true};
    assert(!udp_send_retry(&cancel,fixture_send,fixture_pause,&retries));
    assert(cancel.calls==1 && cancel.waits==1 && retries==0);
    return 9;
}
__declspec(dllexport) int64_t cadence_test(int64_t now, int64_t deadline, uint32_t period) {
    return preview_next_deadline(now, deadline, period);
}
__declspec(dllexport) int pacer_contract_test(void) {
    unsigned cases=0;
    const uint32_t rates[]={100000,250000,1000000,5000000};
    const uint32_t bursts[]={1,4,16};
    for(unsigned r=0;r<4;r++) for(unsigned b=0;b<3;b++) {
        udp_byte_pacer_t p; int64_t now=1000000000000LL;
        int64_t accepted[300]; uint64_t totals[301]={0};
        assert(udp_byte_pacer_init(&p,rates[r],bursts[b],1200,now));
        for(unsigned i=0;i<300;i++) {
            /* Idle/retry gaps, RTOS tick rounding, tiny frame tails and
             * blocking sends. No fresh credit at frame boundaries. */
            if(i%23==0) now+=200000;
            uint32_t bytes=i%7==0?73:1200;
            uint32_t wait=udp_byte_pacer_wait_us(&p,now,bytes);
            assert(wait!=UINT32_MAX);
            if(wait) now+=((wait+999)/1000)*1000;
            if(i%5==0) now+=500;
            assert(udp_byte_pacer_consume(&p,now,bytes));
            accepted[i]=now; totals[i+1]=totals[i]+bytes;
            for(unsigned j=0;j<=i;j++) {
                uint64_t allowance=(uint64_t)bursts[b]*1200+
                    (uint64_t)(accepted[i]-accepted[j])*rates[r]/1000000;
                assert(totals[i+1]-totals[j]<=allowance);
            }
        }
        ++cases;
    }
    udp_byte_pacer_t p;
    assert(udp_byte_pacer_init(&p,1000000,4,1200,0));
    for(unsigned i=0;i<4;i++) assert(udp_byte_pacer_consume(&p,0,1200));
    assert(udp_byte_pacer_wait_us(&p,0,1200)==1200);
    assert(udp_byte_pacer_wait_us(&p,-1,1200)==1200);
    for(unsigned i=0;i<4;i++) assert(udp_byte_pacer_consume(&p,INT64_MAX,1200));
    assert(udp_byte_pacer_wait_us(&p,INT64_MAX,1200)==1200);
    assert(!udp_byte_pacer_init(&p,0,4,1200,0));
    assert(udp_byte_pacer_wait_us(&p,0,1200)==UINT32_MAX);
    assert(!udp_byte_pacer_init(&p,1000000,UINT32_MAX,1200,0));
    return (int)cases+4;
}
__declspec(dllexport) int retry_limit_contract_test(void) {
    for(unsigned limit=0;limit<=8;limit++) {
        retry_fixture f={.failures=99}; unsigned retries=99;
        assert(!udp_send_retry_limit(&f,fixture_send,fixture_pause,&retries,limit));
        assert(f.calls==limit+1 && retries==limit && f.total_ms==((1U<<limit)-1));
        retry_fixture success={.failures=limit};
        assert(udp_send_retry_limit(&success,fixture_send,fixture_pause,&retries,limit));
        assert(success.calls==limit+1 && retries==limit);
        retry_fixture cancel={.failures=99,.cancel=true};
        assert(!udp_send_retry_limit(&cancel,fixture_send,fixture_pause,&retries,limit));
        assert(cancel.calls==1 && retries==0);
    }
    retry_fixture invalid={.failures=99}; unsigned retries=99;
    assert(!udp_send_retry_limit(&invalid,fixture_send,fixture_pause,&retries,9));
    assert(invalid.calls==0 && retries==0);
    return 28;
}
__declspec(dllexport) int retry_backoff_contract_test(void) {
    unsigned cases=0;
    const unsigned caps[]={4,8,16,128};
    /* Fixed expected complete budgets: avoid deriving the oracle with the
     * production min/exponent expression. Each entry covers 0..8 retries. */
    const unsigned budgets[4][9]={{0,1,3,7,11,15,19,23,27},
        {0,1,3,7,15,23,31,39,47},{0,1,3,7,15,31,47,63,79},
        {0,1,3,7,15,31,63,127,255}};
    for(unsigned c=0;c<4;c++) for(unsigned limit=0;limit<=8;limit++) {
        retry_fixture fail={.failures=99}; unsigned retries=99;
        assert(!udp_send_retry_policy(&fail,fixture_send,fixture_pause,&retries,limit,caps[c]));
        assert(fail.calls==limit+1 && retries==limit && fail.total_ms==budgets[c][limit]);
        retry_fixture success={.failures=limit};
        assert(udp_send_retry_policy(&success,fixture_send,fixture_pause,&retries,limit,caps[c]));
        assert(success.calls==limit+1 && retries==limit && success.total_ms==budgets[c][limit]);
        retry_fixture cancel={.failures=99,.cancel=true};
        assert(!udp_send_retry_policy(&cancel,fixture_send,fixture_pause,&retries,limit,caps[c]));
        assert(retries==0 && cancel.calls==1);
        cases+=3;
    }
    for(unsigned cap=0;cap<=129;cap+=129) {
        retry_fixture invalid={0}; unsigned retries=99;
        assert(!udp_send_retry_policy(&invalid,fixture_send,fixture_pause,&retries,8,cap));
        assert(retries==0 && invalid.calls==0); ++cases;
    }
    return (int)cases;
}
size_t centroid_pie_skip_dark16(const uint8_t *p, size_t bytes, const pie_cmp_ctx_t *ctx) {
    /* Every production call must meet the hardware alignment contract. */
    assert(((uintptr_t)p & 15) == 0);
    uint8_t threshold = ctx->threshold_xor[0] ^ 0x80;
    size_t n=0;
    while(n+16<=bytes) {
        for(size_t i=0;i<16;i++) if(p[n+i]>=threshold) return n;
        n+=16;
    }
    return n;
}
__declspec(dllexport) int run_selftest(void) { return centroid_detector_selftest(); }
__declspec(dllexport) int release_test(void) {
    assert(centroid_detector_release());
    assert(centroid_detector_release());
    uint8_t pixels[16]; memset(pixels,255,sizeof(pixels));
    centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
    centroid_t out[2];
    for(int cycle=0;cycle<3;cycle++) {
        assert(centroid_stream_begin(4,4,&cfg));
        assert(!centroid_detector_release());
        for(int y=0;y<4;y++) assert(centroid_stream_row(y,pixels));
        assert(centroid_stream_end(out,2)==1 && out[0].area==16);
        assert(centroid_detector_release());
    }
    return 1;
}
__declspec(dllexport) int stream_contract_test(int scenario) {
    uint8_t pixels[16]; memset(pixels,255,sizeof(pixels));
    centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
    centroid_t out[2];
    assert(centroid_stream_begin(4,4,&cfg));
    assert(centroid_stream_row(0,pixels));
    if(scenario==1) assert(!centroid_stream_row(0,pixels)); /* duplicate */
    else if(scenario==2) assert(!centroid_stream_row(2,pixels)); /* missing */
    else if(scenario==3) assert(!centroid_stream_row(1,NULL));
    else if(scenario!=4) {
        for(int y=1;y<4;y++) assert(centroid_stream_row(y,pixels));
    }
    int count=centroid_stream_end(out,2);
    if(scenario==0) assert(count==1 && out[0].area==16 && out[0].x_q4==24 && out[0].y_q4==24);
    else assert(count==0);
    /* Abort/end must release configuration ownership. */
    assert(centroid_detector_set_algorithm(2));
    return 1;
}
__declspec(dllexport) int detect_test(const uint8_t *p, int w, int h, int threshold,
    int minimum, int maximum, int cap, int eccentric, int border, int algorithm, centroid_t *out) {
    centroid_cfg_t cfg = { (uint8_t)threshold, (uint16_t)minimum, (uint16_t)maximum, (uint16_t)border, eccentric!=0, 0.9f };
    if(!centroid_detector_set_algorithm(algorithm)) return -1;
    int n=centroid_detect(p,w,h,&cfg,out,cap);
    return centroid_detector_last_overflow() ? -2 : n;
}
/* Truncation reporting: a frame cut off at `cap` must be distinguishable from
 * one that genuinely held `cap` markers. Returns discarded-component count. */
__declspec(dllexport) int discarded_test(const uint8_t *p, int w, int h, int threshold,
    int minimum, int maximum, int cap, int algorithm, centroid_t *out) {
    centroid_cfg_t cfg = { (uint8_t)threshold, (uint16_t)minimum, (uint16_t)maximum, 0, 0, 0.9f };
    if(!centroid_detector_set_algorithm(algorithm)) return -1;
    centroid_detect(p,w,h,&cfg,out,cap);
    return (int)centroid_detector_last_discarded();
}
'''.replace(r'\"', '"')
    (output / 'wrapper.c').write_text(wrapper)
    command = f'@call "{args.vcvars}" >nul\n@cl /nologo /std:c17 /Od /Zi /LD /I"{output}" /I"{main_dir}" wrapper.c /link /OUT:detector.dll\n'
    (output / 'build.cmd').write_text(command)
    result = subprocess.run(['cmd', '/c', str(output / 'build.cmd')], cwd=output, capture_output=True, text=True)
    (output / 'build.log').write_text(result.stdout + result.stderr)
    if result.returncode:
        raise RuntimeError(result.stdout + result.stderr)
    dll = C.CDLL(str(output / 'detector.dll'))
    dll.detect_test.argtypes = [C.POINTER(C.c_uint8)] + [C.c_int]*9 + [C.POINTER(Centroid)]
    assert dll.run_selftest() == 1, 'firmware selftest failed'
    assert dll.release_test() == 1, 'workspace release/restart contract failed'
    for scenario in range(5):
        assert dll.stream_contract_test(scenario) == 1
    rng = random.Random(0xF05)
    comparisons = 0
    for trial in range(768):
        w, h = 1 + trial % 97, 1 + trial % 31
        threshold = trial % 256
        # Include blank fields, full fields, random luminance, boundary values,
        # diagonals and separated markers. Every row alignment/tail is exercised.
        kind = trial % 6
        if kind == 0:
            pixels = [max(0, threshold - 1)]*(w*h)
        elif kind == 1:
            pixels = [threshold]*(w*h)
        elif kind == 2:
            pixels = [rng.randrange(256) for _ in range(w*h)]
        elif kind == 3:
            pixels = [rng.choice([max(0, threshold-1), threshold, min(255, threshold+1)]) for _ in range(w*h)]
        elif kind == 4:
            pixels = [255 if i % w == i // w else 0 for i in range(w*h)]
        else:
            pixels = [255 if (i % w) % 4 == 0 and (i // w) % 3 == 0 else 0 for i in range(w*h)]
        minimum, maximum, cap = 1 + trial % 4, 16 if trial % 7 == 0 else 4096, [1, 2, 16, 128][trial % 4]
        eccentric = trial % 5 == 0
        expected = oracle(pixels, w, h, threshold, minimum, maximum, cap, eccentric)
        # Deliberately vary image base alignment; the emulator asserts every
        # vector call is aligned even after skipping a bright run.
        storage = (C.c_uint8 * (len(pixels) + 32))()
        offset = trial % 16
        pointer = C.cast(C.byref(storage, offset), C.POINTER(C.c_uint8))
        C.memmove(pointer, bytes(pixels), len(pixels))
        for algorithm in range(4):
            out = (Centroid * cap)()
            n = dll.detect_test(pointer, w, h, threshold, minimum, maximum, cap, eccentric, 0, algorithm, out)
            actual = [tuple(getattr(c, name) for name, _ in Centroid._fields_) for c in out[:max(0, n)]]
            assert n >= 0 and actual == expected, (trial, algorithm, n, expected, actual)
            comparisons += 1
    # The old 4096-run cap discarded entire noisy SXGA frames. Verify every
    # component, not only a prefix, beyond that bound against flood fill.
    w,h=320,76
    pixels=[255 if x%2==0 and y%2==0 else 0 for y in range(h) for x in range(w)]
    expected=oracle(pixels,w,h,220,1,1,6080,False)
    assert len(expected)==6080
    storage=(C.c_uint8*len(pixels))(*pixels)
    for algorithm in range(4):
        out=(Centroid*6080)()
        n=dll.detect_test(storage,w,h,220,1,1,6080,False,0,algorithm,out)
        actual=[tuple(getattr(c,name) for name,_ in Centroid._fields_) for c in out[:max(0,n)]]
        assert n==6080 and actual==expected, ('high-run oracle',algorithm,n)
        comparisons+=1
    # Exercise wide rows, maximum width and an odd-width tail.
    # Every output field (including original 8-bit peak) must match flood fill.
    for w in (1920, 4094, 4095):
        h = 3
        pixels = [255 if x in (0, 15, 16, w-2, w-1) else 219
                  for y in range(h) for x in range(w)]
        expected = oracle(pixels, w, h, 220, 1, 100, 20, False)
        storage = (C.c_uint8 * len(pixels))(*pixels)
        out = (Centroid * 20)()
        n = dll.detect_test(storage, w, h, 220, 1, 100, 20, False, 0, 3, out)
        actual = [tuple(getattr(c, name) for name, _ in Centroid._fields_)
                  for c in out[:max(0, n)]]
        assert actual == expected, ('maximum row width', w, n)
        comparisons += 1
    # Border rejection: lens vignetting and readout edge artifacts put fixed
    # bright specks in the corners. Live, node 1 reported detections pinned to
    # exactly the four corners of a 320x240 frame while the real marker moved
    # across the scene, so a component touching the margin must be dropped.
    w, h = 320, 240
    corners = [(1, 1), (w - 2, 1), (1, h - 2), (w - 2, h - 2)]
    centre = (160, 120)
    pixels = [0] * (w * h)
    for x, y in corners + [centre]:
        pixels[y * w + x] = 255
    storage = (C.c_uint8 * len(pixels))(*pixels)
    for algorithm in (0, 1, 2, 3):
        out = (Centroid * 20)()
        n = dll.detect_test(storage, w, h, 220, 1, 100, 20, False, 0, algorithm, out)
        assert n == 5, ('border negative control: all 5 blobs expected', algorithm, n)
        out = (Centroid * 20)()
        n = dll.detect_test(storage, w, h, 220, 1, 100, 20, False, 4, algorithm, out)
        assert n == 1, ('border=4 must keep only the centre blob', algorithm, n)
        assert abs(out[0].x / 16.0 - centre[0]) < 1.0, ('wrong blob kept', algorithm)
        comparisons += 2

    dll.cadence_test.argtypes = [C.c_int64, C.c_int64, C.c_uint32]
    dll.cadence_test.restype = C.c_int64
    cadence_cases = []
    for source_fps in (15, 30, 31, 60, 61, 65, 100, 120, 200):
        for target_fps in (5, 30, 60, 120):
            period, deadline, delivered = (1_000_000 + target_fps//2) // target_fps, 0, 0
            for frame in range(source_fps * 60):
                now = 1_000_000 + frame * 1_000_000 // source_fps
                if now >= deadline:
                    deadline = dll.cadence_test(now, deadline, period)
                    assert now < deadline <= now + period
                    delivered += 1
            # Independent throughput contract; catches old now+period
            # decimation at 31->30, 61->60 and 65->60 FPS.
            expected_count = min(source_fps, target_fps) * 60
            assert abs(delivered - expected_count) <= 1, (source_fps, target_fps, delivered)
            cadence_cases.append({'source_fps': source_fps, 'cap_fps': target_fps, 'delivered': delivered})
    for period in (8333, 16666, 33333, 200000):
        epoch = 10**12
        deadline = epoch + period
        # Early calls don't advance; stalls skip directly to the next grid slot.
        assert dll.cadence_test(epoch, deadline, period) == deadline
        for elapsed in (period, period+1, period*3, period*1000+17):
            now = epoch + elapsed
            deadline = dll.cadence_test(now, deadline, period)
            assert deadline > now and deadline <= now + period
            assert (deadline - epoch) % period == 0
    # Truncation must be reported, not silent: 40 blobs into a 31-slot cap
    # discards 9; the same image with a big enough cap discards none.
    dll.discarded_test.argtypes = [C.POINTER(C.c_uint8)] + [C.c_int]*7 + [C.POINTER(Centroid)]
    grid_w, grid_h = 160, 40
    blobs = bytearray(grid_w * grid_h)
    for i in range(40):
        cx, cy = 2 + (i % 20) * 8, 4 + (i // 20) * 16
        for dy in range(3):
            for dx in range(3):
                blobs[(cy + dy) * grid_w + cx + dx] = 255
    buf = (C.c_uint8 * len(blobs)).from_buffer(blobs)
    wide = (Centroid * 64)()
    truncation_cases = 0
    for algorithm in range(4):
        capped = dll.discarded_test(buf, grid_w, grid_h, 200, 1, 1024, 31, algorithm, wide)
        assert capped == 9, f'algorithm {algorithm}: expected 9 discarded, got {capped}'
        roomy = dll.discarded_test(buf, grid_w, grid_h, 200, 1, 1024, 64, algorithm, wide)
        assert roomy == 0, f'algorithm {algorithm}: expected 0 discarded, got {roomy}'
        truncation_cases += 2

    assert dll.retry_contract_test()==9
    assert dll.pacer_contract_test()==16
    assert dll.retry_limit_contract_test()==28
    assert dll.retry_backoff_contract_test()==110
    report = {'passed': True, 'comparisons': comparisons, 'firmware_selftest': True,
              'workspace_release_restart_contract': True,
              'udp_retry_contract_cases': 9,
              'udp_byte_pacer_contract_cases': 16,
              'udp_retry_limit_contract_cases': 28,
              'udp_retry_backoff_contract_cases': 110,
              'cadence_cases': cadence_cases,
              'stream_contract_cases': 5,
              'marker_truncation_cases': truncation_cases,
              'source_sha256': hashlib.sha256(source.read_bytes()).hexdigest(),
              'limitation': 'Host C control flow with scalar PIE emulator; no device assembly or throughput qualification.'}
    (output / 'result.json').write_text(json.dumps(report, indent=2))
    print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
