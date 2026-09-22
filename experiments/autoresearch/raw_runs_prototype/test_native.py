"""Host-only sparse-run encoder contracts; no device or network access."""
import argparse
import ctypes as C
import hashlib
import json
import random
import subprocess
import sys
from pathlib import Path

class Run(C.Structure):
    _fields_ = [('y', C.c_uint16), ('x0', C.c_uint16), ('x1', C.c_uint16),
                ('peak', C.c_uint8), ('reserved', C.c_uint8)]

def main():
    if not __debug__:
        raise RuntimeError('Run without Python -O/PYTHONOPTIMIZE: assertions are test gates')
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--output', type=Path, required=True)
    p.add_argument('--vcvars', default=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat')
    a = p.parse_args()
    out = a.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    header = Path(__file__).with_name('raw_runs.h').resolve()
    (out/'wrapper.c').write_text(r'''
#include "raw_runs.h"
__declspec(dllexport) int encode(const uint8_t *pixels, uint16_t width,
    uint16_t height, uint8_t threshold, raw_run_t *runs, size_t capacity,
    size_t *count)
{
    if (!count) return 2;
    *count = 0;
    if (!pixels) return 2;
    raw_run_encoder_t state;
    if (!raw_run_begin(&state, runs, capacity, width, height, threshold)) return 2;
    for (uint16_t y=0; y<height; ++y) {
        if (!raw_run_row(&state, y, pixels+(size_t)y*width)) {
            *count = state.count;
            return state.overflow ? 1 : 2;
        }
    }
    *count = state.count;
    return raw_run_finish(&state) ? 0 : 3;
}
__declspec(dllexport) int invalid_contracts(void)
{
    uint8_t pixels[4] = {0,220,255,1};
    raw_run_t runs[4]; raw_run_encoder_t s;
    if (raw_run_begin(NULL,runs,4,4,2,220)) return 1;
    if (raw_run_begin(&s,NULL,4,4,2,220)) return 2;
    if (raw_run_begin(&s,runs,8193,4,2,220)) return 3;
    if (raw_run_begin(&s,runs,4,0,2,220)) return 4;
    if (raw_run_begin(&s,runs,4,4,0,220)) return 5;
    if (raw_run_begin(&s,runs,4,4096,2,220)) return 6;
    raw_run_begin(&s,runs,4,4,2,220);
    if (raw_run_finish(&s)) return 7;
    if (raw_run_row(&s,1,pixels) || raw_run_finish(&s)) return 8;
    raw_run_begin(&s,runs,4,4,2,220);
    if (!raw_run_row(&s,0,pixels) || raw_run_finish(&s)) return 9;
    if (raw_run_row(&s,0,pixels) || raw_run_finish(&s)) return 10;
    raw_run_begin(&s,runs,4,4,2,220);
    if (raw_run_row(&s,0,NULL) || raw_run_finish(&s)) return 11;
    raw_run_begin(&s,runs,0,4,2,220);
    if (raw_run_row(&s,0,pixels) || !s.overflow || raw_run_finish(&s)) return 12;
    s = (raw_run_encoder_t){0};
    if (raw_run_finish(&s) || raw_run_row(&s,0,pixels)) return 13;
    return 0;
}
''')
    build = out/'build.cmd'
    build.write_text(f'@echo off\ncall "{a.vcvars}" >nul\nif errorlevel 1 exit /b 1\n'
        f'cl /nologo /O2 /LD /std:c17 /I"{header.parent}" "{out / "wrapper.c"}" '
        f'/Fo"{out / "wrapper.obj"}" /Fe"{out / "raw_runs.dll"}"\n')
    result = subprocess.run(['cmd','/c',str(build)],cwd=out,capture_output=True,text=True)
    (out/'build.log').write_text(result.stdout+result.stderr)
    if result.returncode:
        raise RuntimeError('Native build failed; inspect build.log')
    lib = C.CDLL(str(out/'raw_runs.dll'))
    lib.encode.argtypes = [C.POINTER(C.c_uint8),C.c_uint16,C.c_uint16,C.c_uint8,
                           C.POINTER(Run),C.c_size_t,C.POINTER(C.c_size_t)]
    lib.encode.restype = C.c_int
    assert C.sizeof(Run)==8 and lib.invalid_contracts()==0
    sys.path.insert(0,str(Path(__file__).resolve().parents[3]/'firmware/ftm_clocksync/tools'))
    from test_centroid_native import oracle
    tests = 0
    def encode(pixels,w,h,t,capacity=8192,offset=0):
        nonlocal tests
        storage = (C.c_uint8*(len(pixels)+offset))()
        C.memmove(C.addressof(storage)+offset,bytes(pixels),len(pixels))
        guarded = (Run*(capacity+2))()
        C.memset(C.addressof(guarded),0xa5,C.sizeof(guarded))
        count = C.c_size_t()
        status = lib.encode(C.cast(C.addressof(storage)+offset,C.POINTER(C.c_uint8)),w,h,t,
                            C.cast(C.addressof(guarded)+8,C.POINTER(Run)),capacity,C.byref(count))
        assert C.string_at(C.addressof(guarded),8)==b'\xa5'*8
        assert C.string_at(C.addressof(guarded)+(capacity+1)*8,8)==b'\xa5'*8
        assert count.value<=capacity
        records=[(v.y,v.x0,v.x1,v.peak,v.reserved) for v in guarded[1:count.value+1]]
        tests += 1
        return status,records
    rng=random.Random(5640)
    comparisons=0
    for threshold in range(256):
        for offset in range(4):
            w,h=23+offset,17
            near=[max(0,min(255,threshold+d)) for d in [-2,-1,0,1,2]]
            pixels=[rng.choice(near+[0,255,rng.randrange(256)]) for _ in range(w*h)]
            status,records=encode(pixels,w,h,threshold,offset=offset)
            assert status==0
            reconstructed=[0]*(w*h)
            covered=[False]*(w*h)
            previous=(-1,-2)
            for y,x0,x1,peak,reserved in records:
                assert 0<=y<h and 0<=x0<=x1<w and peak>=threshold and reserved==0
                assert y>previous[0] or (y==previous[0] and x0>previous[1]+1)
                assert all(pixels[y*w+x]>=threshold for x in range(x0,x1+1))
                assert peak==max(pixels[y*w+x] for x in range(x0,x1+1))
                reconstructed[y*w+x0:y*w+x1+1]=[peak]*(x1-x0+1)
                covered[y*w+x0:y*w+x1+1]=[True]*(x1-x0+1)
                previous=(y,x1)
            assert [v>=threshold for v in pixels]==covered
            for eccentric in [False,True]:
                assert oracle(pixels,w,h,threshold,1,4096,16,eccentric)==oracle(reconstructed,w,h,threshold,1,4096,16,eccentric)
                comparisons+=1
            if records:
                status,_=encode(pixels,w,h,threshold,capacity=len(records)-1,offset=offset)
                assert status==1
    status,records=encode([0]*35,7,5,220,capacity=0)
    assert status==0 and not records
    status,records=encode([255 if (x+y)%2 else 0 for y in range(192) for x in range(192)],192,192,220)
    assert status==1 and len(records)==8192
    sizes=[]
    for w,h in [(320,240),(640,480),(1280,720),(1280,1024),(1920,1080)]:
        for value,label in [(0,'dark'),(255,'bright')]:
            status,records=encode(bytes([value])*(w*h),w,h,220)
            assert status==0 and len(records)==(0 if value==0 else h)
            sizes.append(dict(width=w,height=h,scene=label,raw_bytes=w*h,record_bytes=len(records)*8))
    report=dict(status='pass',encoder_calls=tests,independent_flood_fill_comparisons=comparisons,
                invalid_contracts=13,synthetic_sizes=sizes,header_sha256=hashlib.sha256(header.read_bytes()).hexdigest(),
                limitations='Host MSVC contracts only. Not deployed; no device timing, optical accuracy or DMA-ownership qualification.')
    (out/'result.json').write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps(report))

if __name__=='__main__':
    main()
