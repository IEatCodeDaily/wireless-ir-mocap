"""Prepare three shared-network60s pairs per wide resolution after canary exploration."""
import argparse
import json
import subprocess
import sys
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
p.add_argument('--build-map', required=True, help='Exact node0/1/2 build IDs as JSON')
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
builds = json.loads(a.build_map)
if set(builds) != {'0', '1', '2'} or any(len(v) != 16 or any(c not in '0123456789abcdef' for c in v) for v in builds.values()):
    p.error('Need exact16-hex build IDs for nodes0,1,2')
plan = []
for resolution in ['hd', 'sxga', 'fhd']:
    temporary = a.output.with_name(f'{resolution}-clock-pairs-plan.json')
    subprocess.run([sys.executable, str(Path(__file__).with_name('prepare_raw_clock_pairs.py')),
                    str(a.index), '--resolution', resolution, '--vco', '360', '--output', str(temporary)], check=True)
    for row in json.loads(temporary.read_text()):
        node_index = row.index('--nodes')
        if row[node_index + 1:node_index + 3] != ['0', '--resolution']:
            raise RuntimeError('Expected original canary node0 scope')
        row[node_index + 1:node_index + 2] = ['0', '1', '2']
        build_index = row.index('--expected-build-id')
        if row[build_index + 1] != builds['0']:
            raise RuntimeError('Canary firmware differs from qualified exploration')
        row[build_index:build_index + 2] = ['--expected-build-map', json.dumps(builds)]
        # New diagnostic/sender-policy commands only exist on the canary image.
        # Tracking clock/ring commands and defaults are shared by all three images.
        row += ['--udp-policy-nodes', '0']
        plan.append(row)
a.output.write_text(json.dumps(plan, indent=2) + '\n')
