"""Prepare three alternating60s pairs from a passing policy exploration."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
p.add_argument('--candidate-pacer', type=int, choices=[0,1], required=True)
p.add_argument('--candidate-retries', type=int, choices=[4,6,8], required=True)
p.add_argument('--candidate-backoff',type=int,choices=[4,8,16,128])
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
trials = json.loads(a.index.read_text())
def matching(pacer,retries,backoff=None):
    for t in trials:
        v=t['arguments']
        if v[v.index('--mode')+1]!='preview': continue
        if v[v.index('--udp-pacer')+1]!=str(pacer) or v[v.index('--udp-retries')+1]!=str(retries): continue
        if backoff is not None and (v[v.index('--udp-backoff')+1] if '--udp-backoff' in v else '128')!=str(backoff): continue
        if t.get('exit_code') or t.get('error') or t.get('validation_errors'): continue
        return v.copy()
    raise RuntimeError('A passing exploratory trial is required for each paired policy')
baseline=matching(0,4,128)
candidate=matching(a.candidate_pacer,a.candidate_retries,a.candidate_backoff)
plan=[]
for _ in range(3):
    for template in [baseline,candidate]:
        trial=template.copy()
        trial[trial.index('--seconds')+1]='60'
        plan.append(trial)
a.output.write_text(json.dumps(plan,indent=2)+'\n')
