"""Firmware-only timing comparison with immutable raw captures and post-stop telemetry."""
import argparse, csv, json, statistics, time, subprocess, os, threading
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from urllib.parse import quote
from urllib.request import Request,urlopen
from saleae import automation
from analyze_strobe_capture import analyze, stats

def screenshot(folder,label):
    folder=Path(folder).resolve()
    driver=Path(os.environ['LOCALAPPDATA'])/'Programs/Cua/cua-driver/bin/cua-driver.exe'
    try:
        def call(tool,args):
            return json.loads(subprocess.check_output([str(driver),'call',tool,json.dumps(args)],timeout=15,text=True,encoding='utf-8'))
        windows=call('list_windows',{}).get('windows',[])
        windows=[w for w in windows if w.get('app_name','').lower()=='logic.exe' and w.get('title','').startswith('Logic 2')]
        if len(windows)!=1:raise RuntimeError(f'Expected one Logic window; found {len(windows)}')
        w=windows[0]
        result=call('get_window_state',dict(pid=w['pid'],window_id=w['window_id'],include_accessibility_tree=False,
            screenshot_out_file=str(folder/f'{label}.png')))
        (folder/f'{label}.json').write_text(json.dumps(result,indent=2))
        path=folder/f'{label}.png'
        if result.get('isError') or not path.is_file() or path.read_bytes()[:8]!=b'\x89PNG\r\n\x1a\n':
            raise RuntimeError('Cua did not produce a verified PNG screenshot')
        return True
    except Exception as e:
        (folder/f'{label}-error.txt').write_text(str(e))
        print(f'SCREENSHOT WARNING {label}: {e}',flush=True)
        return False

def api(route,body=None):
    req=Request('http://127.0.0.1:3001/api/'+route,data=None if body is None else json.dumps(body).encode(),headers={'Content-Type':'application/json'})
    with urlopen(req,timeout=30) as r:
        raw=r.read().decode()
        try:return json.loads(raw)
        except ValueError:return raw

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--methods',nargs='+',default=['task:ftm','high:ftm','esp:ftm','gpt:ftm','gpt:frozen','gpt:tsf'])
    p.add_argument('--seconds',type=float,default=25)
    p.add_argument('--repeats',type=int,default=1)
    p.add_argument('--build',required=True)
    p.add_argument('--only-node',type=int)
    p.add_argument('--network-load',action='store_true',help='Poll each node health at up to 5 Hz during acquisition')
    args=p.parse_args()
    root=(Path('test-output/timing-methods')/datetime.now().strftime('%Y%m%d-%H%M%S')).resolve();root.mkdir(parents=True)
    nodes=api('nodes/refresh',{})
    nodes=sorted([n for n in nodes if n.get('node_id') in [0,1,2,3]],key=lambda n:n['node_id'])
    if [n['node_id'] for n in nodes]!=[0,1,2,3] or not all(n['online'] for n in nodes):raise RuntimeError('Need four unique online nodes')
    for n in nodes:
        with urlopen(f"http://{n['ip_address']}:8082/health",timeout=10) as r: h=json.load(r)
        if h['build_id']!=args.build:raise RuntimeError('Mixed or unexpected firmware')
    (root/'settings.json').write_text(json.dumps(vars(args),indent=2))
    def command(n,cmd):return api('nodes/'+quote(n['port'],safe='')+'/command',{'cmd':cmd})
    def fleet(cmd):
        with ThreadPoolExecutor(max_workers=4) as pool:
            values=list(pool.map(lambda n:command(n,cmd),nodes))
        return {str(n['node_id']):v for n,v in zip(nodes,values)}
    results=[]
    with automation.Manager.connect(address='127.0.0.1',port=10430,connect_timeout_seconds=5) as manager:
        devices=manager.get_devices(include_simulation_devices=False)
        if len(devices)!=1:raise RuntimeError('Expected one physical analyzer')
        for repeat in range(args.repeats):
            for method in args.methods:
                folder=root/f'{repeat:02d}-{method.replace(":","-")}';folder.mkdir()
                result={'method':method,'repeat':repeat,'sample_rate':16000000,'duration':args.seconds}
                load_stop=threading.Event(); load_threads=[]; load_counts={str(n['node_id']):0 for n in nodes}
                def poll_health(n):
                    while not load_stop.is_set():
                        try:
                            with urlopen(f"http://{n['ip_address']}:8082/health",timeout=2) as response:response.read()
                            load_counts[str(n['node_id'])]+=1
                        except Exception:pass
                        load_stop.wait(.2)
                try:
                    fleet('mode off --nomesh')
                    b,s=method.split(':')
                    configured=fleet(f'timing config {b} {s}')
                    if any(f'backend={b} source={s}' not in str(v) or 'ERROR' in str(v) for v in configured.values()):raise RuntimeError(str(configured))
                    (folder/'configured.json').write_text(json.dumps(configured,indent=2))
                    if args.only_node is None: armed=fleet('mode 1hz --nomesh')
                    else: armed={str(args.only_node):command(nodes[args.only_node],'mode 1hz --nomesh')}
                    (folder/'armed.json').write_text(json.dumps(armed,indent=2))
                    time.sleep(2)
                    print(f'CAPTURE {folder}',flush=True)
                    if args.network_load:
                        load_threads=[threading.Thread(target=poll_health,args=(n,),daemon=True) for n in nodes]
                        for thread in load_threads:thread.start()
                    with manager.start_capture(device_id=devices[0].device_id,
                        device_configuration=automation.LogicDeviceConfiguration(enabled_digital_channels=[0,1,2,3],digital_sample_rate=16000000),
                        capture_configuration=automation.CaptureConfiguration(capture_mode=automation.TimedCaptureMode(duration_seconds=args.seconds))) as cap:
                        screenshot(folder,'logic-during-capture')
                        cap.wait();cap.save_capture(filepath=str(folder/'capture.sal'))
                        cap.export_raw_data_csv(directory=str(folder),digital_channels=[0,1,2,3])
                        screenshot(folder,'logic-completed')
                except Exception as e: result['error']=str(e)
                finally:
                    load_stop.set()
                    for thread in load_threads:thread.join(timeout=3)
                    result['network_load_successful_requests']=load_counts
                    result['stopped']=fleet('mode off --nomesh')
                    telemetry=fleet('timing dump')
                    (folder/'telemetry.json').write_text(json.dumps(telemetry,indent=2))
                if (folder/'digital.csv').exists():
                    d=analyze(folder/'digital.csv',[2,0,1,3]);result['diagnostic']=d
                    edges={c:[] for c in range(4)};prev={}
                    with (folder/'digital.csv').open() as f:
                        for row in csv.DictReader(f):
                            for c in edges:
                                v=int(row[f'Channel {c}'])
                                if prev.get(c)==0 and v==1:edges[c].append(float(row['Time [s]']))
                                prev[c]=v
                    result['raw_counts']={c:len(v) for c,v in edges.items()}
                    # Explicit nearest-phase diagnostic, NOT proof of integer-second correspondence.
                    result['phase_vs_2_us']={}
                    for c in [0,1,3]:
                        phase=[]
                        for t in edges[c]:
                            if edges[2]:
                                ref=min(edges[2],key=lambda r:abs(t-r)); delta=t-ref
                                if abs(delta)<.5:phase.append(delta*1e6)
                        result['phase_vs_2_us'][c]=stats(phase)
                    result['lateness_us']={}
                    for n,raw in telemetry.items():
                        rows=[line.split(',') for line in raw.splitlines() if line.startswith('P,')]
                        result['lateness_us'][n]=stats([int(r[7]) for r in rows])
                (folder/'result.json').write_text(json.dumps(result,indent=2))
                results.append(result)
                print(json.dumps({k:result.get(k) for k in ['method','repeat','error','raw_counts','phase_vs_2_us','lateness_us']}),flush=True)
    (root/'results.json').write_text(json.dumps(results,indent=2));print('RESULTS',root,flush=True)

if __name__=='__main__':main()
