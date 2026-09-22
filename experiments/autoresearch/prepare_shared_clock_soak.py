"""Require successful paired evidence before preparing shared300s loads and transitions."""
import argparse
import hashlib
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
summary = json.loads(a.index.with_name('paired-clock-summary.json').read_text())
if not summary['complete_and_audited'] or len(summary['rows']) != 9 or not all(r['every_pair_improved'] for r in summary['rows']):
    raise RuntimeError('Require all three paired improvements on every node/resolution')
trials = json.loads(a.index.read_text())
event_audit = json.loads(a.index.with_name('tracking-event-audit.json').read_text())
expected = {(i, node, str(Path(trial['run'])))
            for i, trial in enumerate(trials) for node in (0, 1, 2)}
actual = {(row.get('trial'), row.get('node'), row.get('evidence'))
          for row in event_audit['rows']}
if (not event_audit['passed'] or len(event_audit['rows']) != 54 or actual != expected
        or event_audit.get('index_sha256') != hashlib.sha256(a.index.read_bytes()).hexdigest()
        or any(row['errors'] for row in event_audit['rows'])):
    raise RuntimeError('Require a passing distinct-event/cleanup audit for all54 matching node trials')
plan = []
for resolution in ['hd', 'sxga', 'fhd']:
    row = next(t['arguments'].copy() for t in trials
               if t['arguments'][t['arguments'].index('--resolution')+1] == resolution
               and t['arguments'][t['arguments'].index('--raw-vco')+1] == '360')
    row[row.index('--seconds')+1] = '300'
    plan.append(row)
build_map = plan[0][plan[0].index('--expected-build-map')+1]
templates = json.loads(Path('experiments/autoresearch/capture-counter-plan.json').read_text())
for mode, resolution in [('tracking','qvga'), ('tracking','vga'), ('preview','qvga'), ('preview','vga'), ('preview','hd')]:
    row = next(t.copy() for t in templates if t[t.index('--mode')+1] == mode
               and t[t.index('--resolution')+1] == resolution and t[t.index('--capture-diagnostics')+1] == 'on')
    node_index = row.index('--nodes')
    row[node_index+1:node_index+2] = ['0','1','2']
    build_index = row.index('--expected-build-id')
    row[build_index:build_index+2] = ['--expected-build-map', build_map]
    for name, value in [('seconds','60'), ('raw-vco','0'), ('raw-ring','0')]:
        row[row.index('--'+name)+1] = value
    row += ['--udp-policy-nodes','0']
    plan.append(row)
a.output.write_text(json.dumps(plan, indent=2)+'\n')
