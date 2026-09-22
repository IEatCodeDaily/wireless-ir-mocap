"""Bind the reviewed raw-chunk template to a verified archived ELF; no hardware."""
import argparse
import hashlib
import json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id',required=True)
p.add_argument('--build-dir',type=Path,required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args()
if len(a.build_id)!=16 or any(c not in '0123456789abcdef' for c in a.build_id):p.error('Require exact archived16hexbuildID')
if hashlib.sha256((a.build_dir/'ftm_clocksync.elf').read_bytes()).hexdigest()[:16]!=a.build_id:raise RuntimeError('Archive ELF identity mismatch')
if not (a.build_dir/'ftm_clocksync.bin').is_file():raise RuntimeError('Missing archived firmwarebin')
plan=json.loads(Path(__file__).with_name('raw-chunk-node2-plan.template.json').read_text())
for row in plan:
 i=row.index('--expected-build-id')+1
 if row[i]!='PENDING_BUILD_ID':raise RuntimeError('Template identity unexpectedly bound')
 row[i]=a.build_id
assert [int(row[row.index('--raw-chunk')+1]) for row in plan]==[0,7680,0,3840,0]
a.output.write_text(json.dumps(plan,indent=2)+'\n')
print(a.output)
