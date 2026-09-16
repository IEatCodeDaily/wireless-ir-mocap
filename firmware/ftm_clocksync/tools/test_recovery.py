"""On-device cancellation and deliberate stall test; expects automatic reboot to OFF."""
import argparse,json,time,socket
from datetime import datetime
from pathlib import Path
from urllib.request import urlopen
from urllib.parse import quote
from run_timing_methods import api
p=argparse.ArgumentParser();p.add_argument('--node',type=int,default=0);a=p.parse_args()
root=(Path('test-output/recovery')/datetime.now().strftime('%Y%m%d-%H%M%S')).resolve();root.mkdir(parents=True)
nodes=api('nodes/refresh',{});n=next(n for n in nodes if n.get('node_id')==a.node and n.get('online'))
route='nodes/'+quote(n['port'],safe='')+'/command'
def command(cmd):
    attempts=1 if cmd=='recovery test stall' else 3
    for attempt in range(attempts):
        try:
            with socket.create_connection((n['ip_address'],8081),timeout=5) as sock:
                sock.settimeout(5);raw=b''
                while b'ftmcs> ' not in raw:
                    chunk=sock.recv(4096)
                    if not chunk:raise RuntimeError('Connection closed before prompt')
                    raw+=chunk
                sock.sendall(cmd.encode()+b'\n');raw=b''
                while b'ftmcs> ' not in raw:
                    chunk=sock.recv(4096)
                    if not chunk:raise RuntimeError('Connection closed during command')
                    raw+=chunk
                return raw.decode(errors='replace')
        except Exception:
            if attempt+1==attempts:raise
            time.sleep(1)
def health():
    for attempt in range(3):
        try:
            with urlopen(f'http://{n["ip_address"]}:8082/health',timeout=3) as response:return json.load(response)
        except Exception:
            if attempt==2:raise
            time.sleep(.3)
r={'node':a.node};ok=False
try:
    r['stop']=command('mode off --nomesh');r['before']=health()
    r['cancel']=command('recovery test cancel');time.sleep(3);r['after_cancel']=health()
    if r['after_cancel']['recovery_count']!=r['before']['recovery_count']:raise RuntimeError('Cancelled lease fired')
    # Existing command path is deliberately stalled. The client timing out is
    # expected; health and mode readback, not that timeout, establish recovery.
    start=time.monotonic()
    try:r['stall_response']=command('recovery test stall')
    except Exception as e:r['stall_response_error']=str(e)
    while time.monotonic()-start<60:
        try:
            h=health()
            if h['recovery_count']==r['before']['recovery_count']+1 and h['last_fault']==4 and h['safe_boot']:
                r['after']=h;r['recovery_elapsed_s']=time.monotonic()-start;break
        except Exception:pass
        time.sleep(1)
    else:raise RuntimeError('No verified automatic recovery within 60 seconds')
    r['mode']=command('mode');r['status']=command('recovery status')
    if 'mode: OFF' not in r['mode']:raise RuntimeError('Recovery did not leave camera OFF')
    if r['after']['build_id']!=r['before']['build_id']:raise RuntimeError('Unexpected firmware change')
    ok=True
except Exception as e:r['error']=str(e)
finally:
    r['passed']=ok;(root/'result.json').write_text(json.dumps(r,indent=2));print(json.dumps(r,indent=2));print(root,flush=True)
raise SystemExit(0 if ok else 1)
