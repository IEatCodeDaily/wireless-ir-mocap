"""Prepare lower input-clock comparisons with a fixed, integrity-tested ring."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id', required=True)
p.add_argument('--ring', choices=['32', '48', '64'], required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
source = json.loads(Path('experiments/autoresearch/capture-counter-plan.json').read_text())
plan = []
for resolution in ['hd', 'sxga', 'fhd']:
    template = next(t for t in source if t[t.index('--mode') + 1] == 'tracking'
                    and t[t.index('--resolution') + 1] == resolution)
    for vco in [560, 480, 400, 360, 560]:
        trial = template.copy()
        for key, value in [('expected-build-id', a.build_id), ('raw-ring', a.ring), ('raw-vco', str(vco))]:
            trial[trial.index('--' + key) + 1] = value
        plan.append(trial)
a.output.write_text(json.dumps(plan, indent=2) + '\n')
