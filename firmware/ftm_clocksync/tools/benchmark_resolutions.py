"""Run the exposed resolution matrix sequentially, saving every trial's evidence.

Run from the repository root with the Saleae automation Python environment.
This measures uncapped centroid tracking and JPEG UDP preview separately.
All five exposed sensor resolutions are exercised.
"""
import json
import subprocess
import sys
from datetime import datetime
from pathlib import Path

root = Path('test-output/resolution-benchmark') / datetime.now().strftime('%Y%m%d-%H%M%S')
root.mkdir(parents=True)
tools = Path(__file__).resolve().parent
index = {'trials': [], 'transport': 'udp'}
print('MATRIX', root.resolve(), flush=True)
for mode, resolutions, seconds in [
    ('tracking', ['qvga', 'vga', 'hd', 'sxga', 'fhd'], 45),
    ('preview', ['qvga', 'vga', 'hd', 'sxga', 'fhd'], 30),
]:
    for resolution in resolutions:
        name = f'{mode}-{resolution}'
        cmd = [sys.executable, str(tools/'test_live_pipeline.py'), '--mode', mode,
               '--resolution', resolution, '--transport', 'udp', '--seconds', str(seconds),
               '--no-analyzer', '--nodes', '0', '1', '2', '3']
        print('START', name, flush=True)
        run = subprocess.run(cmd, text=True, encoding='utf-8', capture_output=True)
        (root/f'{name}.stdout.txt').write_text(run.stdout, encoding='utf-8')
        (root/f'{name}.stderr.txt').write_text(run.stderr, encoding='utf-8')
        entry = {'mode': mode, 'resolution': resolution, 'seconds': seconds, 'exit_code': run.returncode}
        paths = [line.removeprefix('RESULT ') for line in run.stdout.splitlines() if line.startswith('RESULT ')]
        if paths:
            entry['run'] = paths[-1]
            summarized = subprocess.run([sys.executable, str(tools/'summarize_live_pipeline.py'), paths[-1]],
                                        text=True, encoding='utf-8', capture_output=True)
            (root/f'{name}.summary.stdout.txt').write_text(summarized.stdout, encoding='utf-8')
            (root/f'{name}.summary.stderr.txt').write_text(summarized.stderr, encoding='utf-8')
            entry['summary_exit_code'] = summarized.returncode
            report = json.loads((Path(paths[-1])/'result.json').read_text())
            entry['error'] = report.get('error')
            entry['validation_errors'] = report.get('validation_errors', [])
            # Do not continue launching workloads if any node failed cleanup or
            # disappeared; preserve the fault for investigation first.
            healthy = all('error' not in h for h in report.get('health_after', {}).values())
            clean = not report.get('stop_error') and not report.get('final_error') and healthy
        else:
            clean = False
        index['trials'].append(entry)
        (root/'index.json').write_text(json.dumps(index, indent=2), encoding='utf-8')
        print('DONE', json.dumps(entry), flush=True)
        if not clean:
            print('PAUSED: cleanup/reachability requires investigation', flush=True)
            sys.exit(1)
print('COMPLETE', root.resolve(), flush=True)
