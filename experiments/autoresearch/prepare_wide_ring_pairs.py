"""Prepare paired confirmation from passing, profile-audited wide-ring exploration."""
import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'firmware/ftm_clocksync/tools'))
from audit_fps_profiles import audit

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
p.add_argument('--resolution', choices=['hd', 'sxga', 'fhd'], required=True)
p.add_argument('--ring', choices=['48', '64'], required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
rows = json.loads(a.index.read_text())

def match(ring):
    for row in rows:
        v = row['arguments']
        if v[v.index('--resolution') + 1] != a.resolution or v[v.index('--raw-ring') + 1] != ring:
            continue
        if row.get('exit_code') or row.get('error') or row.get('validation_errors'):
            continue
        report = json.loads((Path(row['run']) / 'result.json').read_text())
        if audit(report):
            continue
        return v.copy()
    raise RuntimeError(f'No passing audited {a.resolution}/{ring} trial')

baseline, candidate = match('32'), match(a.ring)
# Require a single-factor comparison apart from ring size and duration.
def normalized(v):
    v = v.copy()
    for key in ['--raw-ring', '--seconds']:
        v[v.index(key) + 1] = '_'
    return v
if normalized(baseline) != normalized(candidate):
    raise RuntimeError('Controls differ beyond ring size')
plan = []
for repeat in range(3):
    for template in [baseline, candidate]:
        trial = template.copy()
        trial[trial.index('--seconds') + 1] = '60'
        plan.append(trial)
a.output.write_text(json.dumps(plan, indent=2) + '\n')
