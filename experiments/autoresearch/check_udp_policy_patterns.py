"""Check node0 HD sensor bars for the UDP policy factorial, stopping on failure."""
import argparse
import json
from datetime import datetime
from pathlib import Path
import subprocess
import sys
from urllib.request import Request, urlopen

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id',default='63eebdb131d864f4')
p.add_argument('--backoff',action='store_true',help='Check capped-backoff policies on a supporting build')
a=p.parse_args()
BUILD = a.build_id
root = Path(__file__).resolve().parents[2]
out = root/'test-output/fps-max'/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-udp-policy-patterns')
out.mkdir(parents=True)
index = []
print('PATTERNS', out, flush=True)

def cmd(text):
    request = Request('http://127.0.0.1:3001/api/nodes/net%40192.168.137.143/command',
                      data=json.dumps({'cmd': text}).encode(), headers={'Content-Type':'application/json'})
    with urlopen(request, timeout=35) as response:
        raw = response.read().decode()
        try: return json.loads(raw)
        except ValueError: return raw

try:
    policies = [(0,4,128),(0,8,128),(0,8,4),(0,8,8),(0,8,16)] if a.backoff else [(p,r,None) for p,r in [(0,4),(1,4),(0,6),(1,6),(0,8),(1,8)]]
    for pacer, retries, backoff in policies:
        row = {'pacer':pacer, 'retries':retries, 'backoff':backoff, 'commands':{}}
        index.append(row)
        commands = ['mode off --nomesh',f'cam txpacer {pacer}',f'cam txretry {retries}']
        if backoff is not None: commands.append(f'cam txbackoff {backoff}')
        for text in commands:
            answer = cmd(text)
            row['commands'][text] = answer
            if text.startswith('cam ') and ': OK' not in answer:
                raise RuntimeError(answer)
        run = subprocess.run([sys.executable, str(root/'firmware/ftm_clocksync/tools/check_udp_sensor_pattern.py'),
            '--node','0','--resolution','hd','--jpeg-quality','20','--expected-build-id',BUILD,'--radio-power','52'],
            cwd=root,capture_output=True,text=True,encoding='utf-8')
        label=f'p{pacer}-r{retries}-b{backoff}'
        (out/f'{label}.stdout.txt').write_text(run.stdout,encoding='utf-8')
        (out/f'{label}.stderr.txt').write_text(run.stderr,encoding='utf-8')
        row['exit_code'] = run.returncode
        paths = [line[7:] for line in run.stdout.splitlines() if line.startswith('RESULT ')]
        if paths:
            row['run'] = paths[-1]
            report = json.loads((Path(paths[-1])/'result.json').read_text())
            row['policy_verified'] = f'udp policy: pacer={pacer} retry_limit={retries}' in report.get('camera_stats','')
            if backoff is not None:
                row['policy_verified'] &= f'backoff_cap_ms={backoff}' in report.get('camera_stats','')
        (out/'index.json').write_text(json.dumps(index,indent=2))
        print('DONE',pacer,retries,run.returncode,run.stdout[-500:],flush=True)
        if run.returncode or not row.get('policy_verified'):
            raise RuntimeError('Sensor pattern check failed')
except Exception as error:
    index[-1]['error'] = str(error)
    raise
finally:
    cleanup = {}
    for text in ['mode off --nomesh','cam txpacer 0','cam txretry 4']+(['cam txbackoff 128'] if a.backoff else []):
        try: cleanup[text] = cmd(text)
        except Exception as error: cleanup[text] = {'error':str(error)}
    (out/'cleanup.json').write_text(json.dumps(cleanup,indent=2))
    (out/'index.json').write_text(json.dumps(index,indent=2))
