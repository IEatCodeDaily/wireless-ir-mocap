"""Prepare the explicitly mixed-firmware canary; does not contact hardware."""
import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--candidate-build-id', default='9d85d4e1f21d6334')
parser.add_argument('--output', type=Path, default=Path('experiments/autoresearch/tx64-canary-plan.json'))
args = parser.parse_args()
source = json.loads(Path('experiments/autoresearch/validated-three-node-quality-plan.json').read_text())
plan = []
candidate, baseline = args.candidate_build_id, '442f804bd19eb0fb'
for mode, res, quality, seconds, mixed in [
    ('tracking', 'qvga', None, 30, False),
    ('tracking', 'vga', None, 30, False),
    ('preview', 'hd', '20', 60, True),
    ('preview', 'sxga', '50', 60, True),
]:
    trial = next(t.copy() for t in source if t[t.index('--mode')+1] == mode
                 and t[t.index('--resolution')+1] == res
                 and (quality is None or t[t.index('--jpeg-quality')+1] == quality)
                 and (mode != 'tracking' or t[t.index('--raw-ring')+1] == '0'))
    trial[trial.index('--seconds')+1] = str(seconds)
    if mixed:
        i = trial.index('--expected-build-id')
        trial[i:i+2] = ['--expected-build-map', json.dumps({'0': candidate, '1': baseline, '2': baseline})]
    else:
        i = trial.index('--nodes')
        trial[i+1:i+4] = ['0']
        trial[trial.index('--expected-build-id')+1] = candidate
    plan.append(trial)
args.output.write_text(json.dumps(plan, indent=2)+'\n')
