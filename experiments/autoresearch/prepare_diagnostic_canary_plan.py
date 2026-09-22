"""Prepare fixed-setting before/after diagnostic-image checks; no hardware access."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--node', type=int, choices=range(4), default=0)
p.add_argument('--build-id', required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
if len(a.build_id) != 16 or any(c not in '0123456789abcdef' for c in a.build_id):
    p.error('Exact16-hex ELF build identity required')
source = json.loads(Path('experiments/autoresearch/capture-counter-plan.json').read_text())
plan = []
for mode, resolution in [('tracking', r) for r in ('qvga', 'vga', 'hd', 'sxga', 'fhd')] + [
        ('preview', r) for r in ('qvga', 'vga', 'hd')]:
    row = next(t.copy() for t in source if t[t.index('--mode') + 1] == mode
               and t[t.index('--resolution') + 1] == resolution
               and t[t.index('--capture-diagnostics') + 1] == 'on')
    for key, value in [('nodes', str(a.node)), ('diagnostic-nodes', str(a.node)),
                       ('expected-build-id', a.build_id), ('seconds', '30'),
                       ('raw-vco', '0'), ('raw-ring', '0')]:
        row[row.index('--' + key) + 1] = value
    plan.append(row)
a.output.write_text(json.dumps(plan, indent=2) + '\n')
print(a.output)
