"""Prepare three fixed60s raw-clock pairs from passing profile-audited trials."""
import argparse
import json
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'firmware/ftm_clocksync/tools'))
from audit_fps_profiles import audit

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
p.add_argument('--resolution', choices=['hd', 'sxga', 'fhd'], required=True)
p.add_argument('--vco', choices=['360', '400', '480'], required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
rows = json.loads(a.index.read_text())
def match(vco):
    for row in rows:
        v = row['arguments']
        if v[v.index('--resolution') + 1] != a.resolution or v[v.index('--raw-vco') + 1] != vco:
            continue
        if row.get('exit_code') or row.get('error') or row.get('validation_errors'):
            continue
        if audit(json.loads((Path(row['run']) / 'result.json').read_text())):
            continue
        return v.copy()
    raise RuntimeError(f'No passing audited {a.resolution}/{vco} trial')
baseline, candidate = match('560'), match(a.vco)
def normalized(v):
    v = v.copy()
    for key in ['--raw-vco', '--seconds']:
        v[v.index(key) + 1] = '_'
    return v
if normalized(baseline) != normalized(candidate):
    raise RuntimeError('Controls differ beyond clock')
plan = []
for _ in range(3):
    for template in [baseline, candidate]:
        trial = template.copy()
        trial[trial.index('--seconds') + 1] = '60'
        plan.append(trial)
a.output.write_text(json.dumps(plan, indent=2) + '\n')
