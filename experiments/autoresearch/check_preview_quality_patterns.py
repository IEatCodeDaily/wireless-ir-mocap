"""Gate shared-node preview profiles on distinct-frame sensor-bar checks."""
import argparse
import json
import subprocess
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, 'firmware/ftm_clocksync/tools')
from pipeline_frame_metrics import health_regressions

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--nodes', type=int, nargs='+', default=[0, 1, 2])
parser.add_argument('--build-id', default='d5fe7b5a897cae2e')
parser.add_argument('--radio-power', type=int, choices=[44, 52, 60, 72, 80])
parser.add_argument('--output-plan', type=Path, default=Path('experiments/autoresearch/validated-three-node-quality-plan.json'))
parser.add_argument('--resume-index', type=Path, help='Reuse passing checks after independently verifying recovery; failed evidence remains in the original index')
args = parser.parse_args()

root = Path('test-output/fps-max') / (datetime.now().strftime('%Y%m%d-%H%M%S') + '-quality-patterns')
root.mkdir(parents=True)
print(root, flush=True)
profiles = [(res, quality) for res in ['qvga', 'vga', 'hd', 'sxga', 'fhd']
            for quality in ([20] if res in ['qvga', 'vga'] else [20, 35, 50])]
rows = []
if args.resume_index:
    prior = json.loads(args.resume_index.read_text())
    for row in prior:
        if not (row.get('passed') and row.get('healthy')):
            continue
        report = json.loads((Path(row['evidence'][-1]) / 'result.json').read_text())
        if report.get('health_after', {}).get('build_id') != args.build_id:
            raise SystemExit('Resume build mismatch')
        if args.radio_power is not None and ('txpower_quarter_dbm=' + str(args.radio_power) + ' ') not in report.get('camera_stats', ''):
            raise SystemExit('Resume radio profile mismatch')
        if row['node'] in args.nodes:
            rows.append(row)
    (root / 'resume-source.json').write_text(json.dumps({'index': str(args.resume_index.resolve()), 'reused_passes': len(rows)}, indent=2))
for resolution, quality in profiles:
    for node in args.nodes:
        if any(row['node'] == node and row['resolution'] == resolution and row['quality'] == quality for row in rows):
            continue
        run = subprocess.run([sys.executable, 'firmware/ftm_clocksync/tools/check_udp_sensor_pattern.py',
                              '--node', str(node), '--resolution', resolution,
                              '--jpeg-quality', str(quality), '--expected-build-id', args.build_id,
                              *(['--radio-power', str(args.radio_power)] if args.radio_power is not None else [])],
                             capture_output=True, text=True, encoding='utf-8')
        stem = f'{resolution}-q{quality}-node{node}'
        (root / (stem + '.stdout.txt')).write_text(run.stdout, encoding='utf-8')
        (root / (stem + '.stderr.txt')).write_text(run.stderr, encoding='utf-8')
        paths = [line[7:] for line in run.stdout.splitlines() if line.startswith('RESULT ')]
        report = json.loads((Path(paths[-1]) / 'result.json').read_text()) if paths else {}
        healthy = (bool(report) and not report.get('pattern_off_error') and not report.get('stop_error')
                   and report.get('health_after', {}).get('build_id') == args.build_id
                   and not health_regressions(report.get('health_before', {}), report.get('health_after', {})))
        row = {'node': node, 'resolution': resolution, 'quality': quality,
               'passed': run.returncode == 0, 'healthy': bool(healthy), 'evidence': paths,
               'error': report.get('error'), 'validation_errors': report.get('validation_errors')}
        rows.append(row)
        (root / 'index.json').write_text(json.dumps(rows, indent=2))
        print(row, flush=True)
        if not healthy:
            raise SystemExit('Health or cleanup failure: stop quality search')

original = json.loads(Path('experiments/autoresearch/automatic-three-node-plan.json').read_text())
plan = original[:7]
for resolution in ['qvga', 'vga', 'hd', 'sxga', 'fhd']:
    qualities = [quality for res, quality in profiles if res == resolution
                 and all(any(row['node'] == node and row['resolution'] == res
                             and row['quality'] == quality and row['passed'] for row in rows)
                         for node in args.nodes)]
    if len(qualities) > 1 and 20 in qualities:
        qualities.append(20)  # Return to the validated control.
    for quality in qualities:
        trial = original[-1].copy()
        trial[trial.index('--resolution') + 1] = resolution
        trial += ['--jpeg-quality', str(quality)]
        plan.append(trial)
for trial in plan:
    start = trial.index('--nodes') + 1
    end = start
    while end < len(trial) and not trial[end].startswith('--'):
        end += 1
    trial[start:end] = list(map(str, args.nodes))
    trial[trial.index('--expected-build-id') + 1] = args.build_id
    if args.radio_power is not None:
        trial += ['--radio-power', str(args.radio_power)]
args.output_plan.write_text(json.dumps(plan, indent=2) + '\n')
print('Prepared', len(plan), 'validated shared-node trials', flush=True)
