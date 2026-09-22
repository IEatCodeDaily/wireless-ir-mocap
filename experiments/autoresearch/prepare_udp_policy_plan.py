"""Prepare a mixed-firmware, node-zero-only UDP policy experiment; no hardware I/O."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id', required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
source = json.loads(Path('experiments/autoresearch/tx64-canary-plan.json').read_text())
plan = []
for trial in source[:2]:
    trial[trial.index('--expected-build-id')+1] = a.build_id
    trial += ['--udp-pacer', '0', '--udp-retries', '4', '--udp-policy-nodes', '0']
    plan.append(trial)
for pacer, retries in [(0,4), (1,4), (0,4), (0,6), (1,6), (0,8), (1,8), (0,4)]:
    trial = source[2].copy()
    trial[trial.index('--seconds')+1] = '30'
    trial[trial.index('--expected-build-map')+1] = json.dumps({'0': a.build_id, '1': '442f804bd19eb0fb', '2': '442f804bd19eb0fb'})
    trial += ['--udp-pacer', str(pacer), '--udp-retries', str(retries), '--udp-policy-nodes', '0']
    plan.append(trial)
a.output.write_text(json.dumps(plan, indent=2)+'\n')
