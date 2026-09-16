"""Execute an explicit sequential hardware trial plan; stop at any failed gate.

Plan JSON is a list of argument arrays for test_live_pipeline.py. Each trial
retains stdout, stderr, raw evidence path and a compact machine-readable index.
No firmware is uploaded and no failed workload is automatically retried.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
from datetime import datetime


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('plan', type=Path)
    args = parser.parse_args()
    plan = json.loads(args.plan.read_text())
    if not isinstance(plan, list) or not all(isinstance(row, list) and all(isinstance(v, str) for v in row) for row in plan):
        parser.error('Plan must be a list of string argument arrays')
    repo = Path(__file__).resolve().parents[3]
    output = repo/'test-output/fps-max'/datetime.now().strftime('%Y%m%d-%H%M%S')
    output.mkdir(parents=True)
    (output/'plan.json').write_text(json.dumps(plan, indent=2))
    index = []
    print('PLAN', output, flush=True)
    for number, arguments in enumerate(plan):
        print('START', number, arguments, flush=True)
        run = subprocess.run([sys.executable, str(Path(__file__).with_name('test_live_pipeline.py')), *arguments], cwd=repo, capture_output=True, text=True, encoding='utf-8')
        (output/f'{number:02d}.stdout.txt').write_text(run.stdout, encoding='utf-8')
        (output/f'{number:02d}.stderr.txt').write_text(run.stderr, encoding='utf-8')
        item = {'arguments': arguments, 'exit_code': run.returncode}
        paths = [line[7:] for line in run.stdout.splitlines() if line.startswith('RESULT ')]
        if paths:
            item['run'] = paths[-1]
            report = json.loads((Path(paths[-1])/'result.json').read_text())
            item['validation_errors'] = report.get('validation_errors', [])
            item['error'] = report.get('error')
            item['tracking'] = {n: {k:v for k,v in values.items() if k not in ('first','last')} for n,values in report.get('centroids', {}).items() if values['packets']}
            item['preview'] = {n: values.get('measurement') for n,values in report.get('preview', {}).items()}
            item['udp'] = report.get('udp_receiver_measurement')
            item['preview_transmitter_session'] = report.get('preview_transmitter_session')
        index.append(item)
        (output/'index.json').write_text(json.dumps(index, indent=2))
        print('DONE', json.dumps(item), flush=True)
        if run.returncode or not paths:
            return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
