"""Exercise real Studio tracking or image preview, retaining raw evidence."""
import argparse, csv, json, time, threading, statistics, re
from http.client import HTTPConnection
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path
from urllib.request import Request, urlopen
from urllib.parse import quote
from urllib.error import HTTPError
import websocket
from saleae import automation
from run_timing_methods import screenshot
from audit_fps_profiles import audit as audit_profiles
from pipeline_frame_metrics import validate_frame, summarize_frames, health_regressions
from pipeline_capture_metrics import parse_counters,counter_rates

p=argparse.ArgumentParser()
p.add_argument('--mode', choices=['tracking','preview'], required=True)
p.add_argument('--seconds',type=float,default=60)
p.add_argument('--transport',choices=['udp'],default='udp')
p.add_argument('--perf',choices=['on','off'])
p.add_argument('--algorithm',type=int,choices=range(5))
p.add_argument('--jpeg-vco',type=int)
p.add_argument('--jpeg-hts',type=int,choices=[0,1556],help='Explicit experimental VGA line timing; zero restores stock')
p.add_argument('--expected-jpeg-dma-chunk',type=int,choices=[1024,2048],default=1024,help='Readback gate for the installed candidate; does not change firmware settings')
p.add_argument('--raw-vco',type=int)
p.add_argument('--raw-dma',choices=['on','off'],help='Explicit raw-only direct PSRAM DMA experiment')
p.add_argument('--radio-power',type=int,choices=[44,52,60,72,80],help='Volatile maximum Wi-Fi TX power in quarter-dBm, applied while OFF')
p.add_argument('--raw-chunk',type=int,choices=[0,3840,7680],help='Explicit QVGA raw copy-DMA EOF chunk override; zero restores default')
p.add_argument('--raw-ring',type=int,choices=[0,32,48,64],help='Internal raw bounce-ring KiB; preserves chunk size')
p.add_argument('--expected-raw-chunk',type=int,help='Gate unchanged raw EOF chunk bytes in a ring-capacity comparison')
p.add_argument('--raw-buffers',type=int,choices=[2,3,4])
p.add_argument('--qvga-div',type=int,choices=[0,5,6,7,8])
p.add_argument('--jpeg-buffers',type=int,choices=[0,2,3,4])
p.add_argument('--jpegmode',type=int,choices=[0,2,3],help='Volatile JPEG 4713 startup mode; zero inherits resolution defaults')
p.add_argument('--health-poll',type=float,default=0,help='Optional seconds between in-load fleet health checks')
p.add_argument('--expected-build-id',help='Reject a missing or different health build ID before starting workloads')
p.add_argument('--expected-build-map',type=json.loads,help='Explicit JSON node-ID to build-ID map for every requested node in a mixed-firmware canary')
p.add_argument('--camera-task-core',type=int,choices=[0,1],help='Override expected driver copy core for a candidate affinity trial')
p.add_argument('--udp-pacing',help='kilobytes/sec,datagrams/burst; volatile firmware setting')
p.add_argument('--udp-pacer',type=int,choices=[0,1],help='Stock frame-relative pacing or persistent bounded byte bucket')
p.add_argument('--udp-retries',type=int,choices=[0,4,6,8],help='Bounded local retries before datagram acceptance')
p.add_argument('--udp-backoff',type=int,choices=[4,8,16,128],help='Maximum individual retry pause in milliseconds')
p.add_argument('--udp-policy-nodes',type=int,nargs='+',help='Apply/check new pacer and retry settings only on these canary nodes')
p.add_argument('--capture-diagnostics',choices=['on','off'],help='Optional driver counters; includes matched boundary snapshots')
p.add_argument('--diagnostic-nodes',type=int,nargs='+',help='Apply/read counters only on these canary nodes')
p.add_argument('--capture-fps',type=int,default=0)
p.add_argument('--jpeg-quality',type=int,default=20)
p.add_argument('--preview-gray',action='store_true',help='Exact QVGA Y8 over UDP instead of JPEG')
p.add_argument('--resolution',choices=['qvga','vga','hd','sxga','fhd'],default='qvga')
p.add_argument('--monitor',action='store_true')
p.add_argument('--no-analyzer',action='store_true',help='Throughput-only run; no external timing measurement')
p.add_argument('--sample-rate',type=int,default=16000000,choices=[24000000,16000000,12000000,8000000,4000000])
p.add_argument('--analyzer-seconds',type=float,default=5,help='Short timing window inside the longer throughput run')
p.add_argument('--nodes',type=int,nargs='+',default=[0,1,2,3])
a=p.parse_args()
raw_chunk_workload = a.mode=='tracking' or (a.mode=='preview' and a.preview_gray and a.transport=='udp')
if a.raw_chunk and (not raw_chunk_workload or a.resolution!='qvga' or a.raw_dma!='off'):
    p.error('Nonzero raw chunk requires QVGA tracking or gray UDP preview and explicit --raw-dma off')
if a.raw_chunk is not None and raw_chunk_workload and a.resolution=='qvga' and a.expected_raw_chunk is not None and a.expected_raw_chunk!=(a.raw_chunk or 15360):
    p.error('Expected raw chunk disagrees with requested QVGA chunk')
if a.monitor and a.no_analyzer:p.error('--monitor requires the analyzer')
if a.preview_gray and a.resolution!='qvga':p.error('Raw UDP preview requires QVGA')
if a.seconds<=0 or a.analyzer_seconds<=0:p.error('Durations must be positive')
if a.diagnostic_nodes is not None:
    if a.capture_diagnostics is None or not set(a.diagnostic_nodes)<=set(a.nodes):p.error('Diagnostic nodes require a setting and must be workload nodes')
if a.udp_policy_nodes is not None:
    if not set(a.udp_policy_nodes)<=set(a.nodes):p.error('UDP policy nodes must be requested workload nodes')
    if a.udp_pacer is None and a.udp_retries is None and a.udp_backoff is None:p.error('UDP policy nodes require a policy setting')
if a.expected_build_map is not None:
    if a.expected_build_id:p.error('Choose one expected build or an explicit per-node map')
    if not isinstance(a.expected_build_map,dict) or set(a.expected_build_map)!={str(n) for n in a.nodes}:
        p.error('Expected build map must cover exactly the requested nodes')
    if any(not isinstance(v,str) or re.fullmatch(r'[0-9a-f]{16}',v) is None for v in a.expected_build_map.values()):
        p.error('Expected build IDs must be16 lowercase hexadecimal characters')
root=(Path('test-output/pipeline')/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-'+a.mode)).resolve();root.mkdir(parents=True)
def api(route,body=None):
    req=Request('http://127.0.0.1:3001/'+route,data=None if body is None else json.dumps(body).encode(),headers={'Content-Type':'application/json','x-mocap-studio':'1'})
    try: response=urlopen(req,timeout=150)
    except HTTPError as e: raise RuntimeError(f'{route}: HTTP {e.code}: {e.read().decode()}') from e
    with response as r:
        raw=r.read()
        try:return json.loads(raw)
        except ValueError:return raw.decode()
nodes=sorted(api('api/nodes/refresh',{}),key=lambda n:n.get('node_id',-1))
nodes=[n for n in nodes if n.get('node_id') in a.nodes and n.get('online')]
if [n['node_id'] for n in nodes]!=sorted(a.nodes):raise RuntimeError('Need every requested node uniquely online')
def command(n,cmd):return api('api/nodes/'+quote(n['port'],safe='')+'/command',{'cmd':cmd})
def fleet(cmd,only_nodes=None):
    selected=nodes if only_nodes is None else [n for n in nodes if n['node_id'] in only_nodes]
    with ThreadPoolExecutor(max_workers=4) as pool: vals=list(pool.map(lambda n:command(n,cmd),selected))
    return {str(n['node_id']):v for n,v in zip(selected,vals)}
measurement_clock=time.get_clock_info('perf_counter')
report={'settings':vars(a),'nodes':nodes,'measurement_clock':{'name':'perf_counter','implementation':measurement_clock.implementation,'resolution_seconds':measurement_clock.resolution,'monotonic':measurement_clock.monotonic,'adjustable':measurement_clock.adjustable}};done=threading.Event();events=[];threads=[]
preview_ready={n['node_id']:threading.Event() for n in nodes}
def health_snapshot():
    out={}
    for n in nodes:
        try:
            request_start=time.perf_counter()
            with urlopen(f'http://{n["ip_address"]}:8082/health',timeout=3) as response:out[str(n['node_id'])]=json.load(response)
            out[str(n['node_id'])].update(request_start_monotonic=request_start,request_end_monotonic=time.perf_counter())
        except Exception as e:out[str(n['node_id'])]={'error':str(e)}
    return out
def poll_health():
    while not done.is_set():
        started=time.perf_counter()
        snapshots=health_snapshot()
        report.setdefault('health_polls',[]).append({'started_monotonic':started,'nodes':snapshots})
        for node_id,snapshot in snapshots.items():
            reasons=health_regressions(report['health_before'].get(node_id,{}),snapshot)
            if reasons:
                report.setdefault('health_abort',f'Node {node_id}: in-load health regression: {reasons}')
                done.set()
        done.wait(a.health_poll)
def receive():
    ws=websocket.create_connection('ws://127.0.0.1:3001/ws',timeout=1)
    with (root/'events.jsonl').open('w',encoding='utf-8') as f:
        while not done.is_set():
            try:
                raw=ws.recv()
                if not raw:break
                obj=json.loads(raw);obj['observed_monotonic']=time.perf_counter();events.append(obj)
                f.write(json.dumps(obj)+'\n')
            except websocket.WebSocketTimeoutException:continue
            except Exception as e:report['ws_error']=str(e);break
    ws.close()
def capture():
    if a.no_analyzer:
        report['analyzer_skipped']='Throughput-only run requested'
        screenshot(root,'logic-throughput-only')
        return
    try:
        with automation.Manager.connect(address='127.0.0.1',port=10430) as manager:
            devices=manager.get_devices(include_simulation_devices=False)
            if len(devices)!=1:raise RuntimeError('Need one physical analyzer')
            with manager.start_capture(device_id=devices[0].device_id,device_configuration=automation.LogicDeviceConfiguration(enabled_digital_channels=[0,1,2,3],digital_sample_rate=a.sample_rate),capture_configuration=automation.CaptureConfiguration(capture_mode=automation.TimedCaptureMode(duration_seconds=min(a.seconds,a.analyzer_seconds)))) as cap:
                screenshot(root,'logic-during-capture');cap.wait()
                cap.save_capture(filepath=str(root/'capture.sal'));cap.export_raw_data_csv(directory=str(root),digital_channels=[0,1,2,3])
    except Exception as e:report['analyzer_error']=str(e)
def preview(n,session):
    output={'frames':0,'bytes':0,'errors':[],'sequences':[],'latency_ms':[], 'samples':[]}
    last_frame=None
    cursor=''
    connection=HTTPConnection('127.0.0.1',3001,timeout=25)
    while not done.is_set():
        t=time.perf_counter()
        raw=None
        try:
            connection.request('GET','/api/nodes/'+quote(n['port'],safe='')+'/frame?session='+str(session)+cursor)
            r=connection.getresponse()
            raw=r.read();headers=dict(r.headers)
            if r.status!=200:raise ValueError(f'HTTP {r.status}: {raw.decode(errors="replace")}')
            observed=time.perf_counter()
            # Validate both the requested geometry and every decoded payload.
            validate_frame(raw,a.resolution,a.preview_gray)
            normalized={k.lower():v for k,v in headers.items()}
            if 'x-ftmcs-source-generation' in normalized:
                cursor='&after_source_generation='+normalized['x-ftmcs-source-generation']+'&after_sequence='+normalized['x-ftmcs-source-sequence']
            preview_ready[n['node_id']].set()
            last_frame=raw
            output['latency_ms'].append((time.perf_counter()-t)*1000)
            output['frames']+=1;output['bytes']+=len(raw)
            output['sequences'].append(headers)
            output['samples'].append({'headers':headers,'observed_monotonic':observed,'bytes':len(raw),
                                      'capture_us':int.from_bytes(raw[17:25],'little')})
            if output['frames']==1:
                (root/f'node{n["node_id"]}-frame.bin').write_bytes(raw)
        except HTTPError as e:output['errors'].append(f'HTTP {e.code}: {e.read().decode(errors="replace")}');done.wait(.2)
        except Exception as e:
            output['errors'].append(str(e));connection.close()
            if raw is not None:(root/f'node{n["node_id"]}-failed-response.bin').write_bytes(raw)
            report.setdefault('preview_abort',f'Node {n["node_id"]}: {e}')
            done.set()
    connection.close()
    if last_frame is not None:(root/f'node{n["node_id"]}-last-frame.bin').write_bytes(last_frame)
    report.setdefault('preview',{})[str(n['node_id'])]=output
try:
    report['health_before']=health_snapshot()
    expected_builds=a.expected_build_map or ({str(n):a.expected_build_id for n in a.nodes} if a.expected_build_id else {})
    if expected_builds:
        mismatches={node:snapshot.get('build_id',snapshot.get('error','missing build ID'))
                    for node,snapshot in report['health_before'].items()
                    if snapshot.get('build_id')!=expected_builds[node]}
        if mismatches:raise RuntimeError(f'Firmware qualification preflight failed: {mismatches}')
    report['before_metrics']=api('metrics');report['stop_before']=fleet('mode off --nomesh')
    report['experiment_commands']={}
    if a.capture_diagnostics is not None:
        replies=fleet('cam diag '+a.capture_diagnostics,a.diagnostic_nodes)
        report['experiment_commands']['capture_diagnostics']=replies
        if any(': OK' not in str(v) for v in replies.values()):raise RuntimeError(f'Diagnostics rejected: {replies}')
    for label,value,cmd in [('udp_pacer',a.udp_pacer,'cam txpacer'),('udp_retries',a.udp_retries,'cam txretry'),('udp_backoff',a.udp_backoff,'cam txbackoff')]:
        if value is not None:
            replies=fleet(f'{cmd} {value}',a.udp_policy_nodes)
            report['experiment_commands'][label]=replies
            if any(': OK' not in str(v) for v in replies.values()):raise RuntimeError(f'UDP policy rejected: {replies}')
    for label,value,command_text in [('radio_power',a.radio_power,'cam radiopower'),('perf',a.perf,'cam perf'),('algorithm',a.algorithm,'cam algo'),('udp_pacing',a.udp_pacing,'cam tx'),('jpeg_vco',a.jpeg_vco,'cam jpegclock'),('jpeg_hts',a.jpeg_hts,'cam jpeghts'),('raw_vco',a.raw_vco,'cam rawclock'),('raw_dma',a.raw_dma,'cam rawdma'),('raw_ring',a.raw_ring,'cam rawring'),('raw_chunk',a.raw_chunk,'cam rawchunk'),('raw_buffers',a.raw_buffers,'cam rawbuffers'),('qvga_div',a.qvga_div,'cam qdiv'),('jpeg_buffers',a.jpeg_buffers,'cam jpegbuffers'),('jpegmode',a.jpegmode,'cam jpegmode')]:
        if value is not None:
            replies=fleet(f'{command_text} {value}')
            report['experiment_commands'][label]=replies
            if any(': OK' not in str(v) for v in replies.values()):raise RuntimeError(f'Experiment setting rejected: {replies}')
    report['selftests']=fleet('cam selftest') if a.mode=='tracking' else None
    if report['selftests'] and any('PASS' not in str(v) for v in report['selftests'].values()):raise RuntimeError('Detector selftest failed')
    threads=[threading.Thread(target=receive)];threads[0].start()
    if a.mode=='tracking':report['start']=api('api/tracking/start',{'target_node_ids':a.nodes,'resolution':a.resolution})
    else:
        report['start']=api('api/camera/configure',dict(target_node_ids=a.nodes,prefer_jpeg=not a.preview_gray,resolution=a.resolution,transport=a.transport,synchronized=False,capture_fps=a.capture_fps,jpeg_quality=a.jpeg_quality))
        for n in nodes:
            thread=threading.Thread(target=preview,args=(n,report['start']['session']));threads.append(thread);thread.start()
    print('RUNNING',root,flush=True)
    if a.monitor:
        report['monitor']=fleet('timing monitor on')
        if any('monitor=1' not in str(v) for v in report['monitor'].values()):raise RuntimeError(str(report['monitor']))
    if a.mode=='preview':
        warmup_start=time.perf_counter()
        warmup_deadline=warmup_start+35
        for n in nodes:
            while not preview_ready[n['node_id']].is_set() and not done.is_set() and time.perf_counter()<warmup_deadline:
                done.wait(.1)
            if not preview_ready[n['node_id']].is_set():
                raise RuntimeError(report.get('preview_abort') or f'Node {n["node_id"]}: no validated preview frame during warmup')
        report['preview_warmup_seconds']=time.perf_counter()-warmup_start
    if a.capture_diagnostics is not None:
        if a.mode=='tracking':
            done.wait(2)
            report['capture_diagnostic_warmup_seconds']=2
        report['capture_counters_before']=fleet('cam stats',a.diagnostic_nodes)
        for node,text in report['capture_counters_before'].items():
            if parse_counters(text)['enabled']!=int(a.capture_diagnostics=='on'):
                raise RuntimeError(f'Node {node}: diagnostics did not become active')
    report['measurement_start_monotonic']=time.perf_counter()
    if a.health_poll>0:
        health_thread=threading.Thread(target=poll_health);threads.append(health_thread);health_thread.start()
    if a.mode=='preview':
        report['udp_receiver_before']=api('api/camera/udp-metrics')
        report['udp_receiver_start_monotonic']=time.perf_counter()
    timer=threading.Thread(target=capture);timer.start()
    deadline=time.perf_counter()+a.seconds
    while not done.is_set() and time.perf_counter()<deadline:done.wait(min(10,max(0,deadline-time.perf_counter())))
    report['measurement_end_monotonic']=time.perf_counter()
    done.set()
    if report.get('health_abort'):raise RuntimeError(report['health_abort'])
    if report.get('preview_abort'):raise RuntimeError(report['preview_abort'])
    if a.mode=='preview':
        report['udp_receiver_after']=api('api/camera/udp-metrics')
        report['udp_receiver_end_monotonic']=time.perf_counter()
    report['camera_stats']=fleet('cam stats');report['clock_status']=fleet('status');report['modes']=fleet('mode')
    report['after_metrics']=api('metrics');timer.join();screenshot(root,'logic-completed')
except Exception as e:report['error']=str(e);print('ERROR',e,flush=True)
finally:
    done.set()
    for thread in threads:thread.join(timeout=30)
    if a.monitor:
        try:report['monitor_stop']=fleet('timing monitor off')
        except Exception as e:report['monitor_stop_error']=str(e)
    try:report['stop']=api('api/tracking/stop' if a.mode=='tracking' else 'api/camera/stop',{})
    except Exception as e:report['stop_error']=str(e)
    try:report['final_modes']=fleet('mode');report['tracking_status']=api('api/tracking/status')
    except Exception as e:report['final_error']=str(e)
    report['health_after']=health_snapshot()
    report['event_counts']={name:sum(e.get('event')==name for e in events) for name in set(e.get('event') for e in events)}
    report['centroids']={}
    for n in range(4):
        es=[e for e in events if e.get('event')=='centroids' and e.get('payload',{}).get('camera_id')==n
            and report.get('measurement_start_monotonic',0)<=e['observed_monotonic']<report.get('measurement_end_monotonic',float('inf'))]
        ps=[e['payload'] for e in es]
        report['centroids'][n]={'packets':len(ps),'marker_frames':sum(bool(x['markers']) for x in ps),'markers':sum(len(x['markers']) for x in ps)}
        elapsed=report.get('measurement_end_monotonic',0)-report.get('measurement_start_monotonic',0)
        if elapsed>0:report['centroids'][n]['window_fps']=len(ps)/elapsed
        report['centroids'][n]['saturated_detection_samples']=sum(x['detection_us']==65535 for x in ps)
        report['centroids'][n]['detection_mean_is_lower_bound']=any(x['detection_us']==65535 for x in ps)
        if len(ps)>1:
            report['centroids'][n].update(observed_fps=(len(ps)-1)/(es[-1]['observed_monotonic']-es[0]['observed_monotonic']),first=ps[0],last=ps[-1],detection_mean_us=statistics.mean(x['detection_us'] for x in ps),detection_max_us=max(x['detection_us'] for x in ps))
    failures=[]
    if 'measurement_end_monotonic' in report:
        for n,preview_report in report.get('preview',{}).items():
            measured=summarize_frames(preview_report['samples'],report['measurement_start_monotonic'],report['measurement_end_monotonic'])
            preview_report['measurement']=measured
            if measured['missing_identity'] or measured['unique_frames']<2:
                failures.append(f'Node {n}: distinct preview throughput not validated')
            if measured['missing_capture_timestamp'] or measured['duplicate_capture_timestamps'] or measured['reordered_capture_timestamps']:
                failures.append(f'Node {n}: camera capture timestamps are missing, repeated or reordered')
    if 'udp_receiver_after' in report:
        before_streams={(s['node_id'],s['source']):s for s in report['udp_receiver_before']['streams']}
        after_streams={(s['node_id'],s['source']):s for s in report['udp_receiver_after']['streams']}
        elapsed=report['udp_receiver_end_monotonic']-report['udp_receiver_start_monotonic']
        report['udp_receiver_measurement']={}
        for n in nodes:
            key=(n['node_id'],n['ip_address'])
            before,after=before_streams.get(key),after_streams.get(key)
            if not before or not after or before['generation']!=after['generation'] or after['complete']<before['complete']:
                failures.append(f'Node {n["node_id"]}: receiver generation/counter continuity unavailable')
                continue
            count=after['complete']-before['complete']
            report['udp_receiver_measurement'][str(n['node_id'])]={'complete_envelopes':count,'complete_envelope_fps':count/elapsed,'expired_assemblies':after['expired']-before['expired'],'seconds':elapsed}
    for n in a.nodes:
        if a.mode=='tracking' and report['centroids'][n]['packets']<2:
            failures.append(f'Node {n}: fewer than two tracking packets')
        profile=re.search(r'camera profile: (.+)',str(report.get('camera_stats',{}).get(str(n),'')))
        if not profile:
            failures.append(f'Node {n}: active camera profile readback unavailable')
        if profile:
            fields=dict(re.findall(r'(\w+)=(\d+)',profile[1]))
            if fields.get('pending')!='0' or fields.get('initialized')!='1':
                failures.append(f'Node {n}: camera configuration did not become active')
            if 'task_core=' in profile[1]:
                expected_core=str(a.camera_task_core) if a.camera_task_core is not None else ('1' if (a.mode=='preview' and not a.preview_gray) or a.resolution=='qvga' else '0')
                if fields.get('task_core')!=expected_core:
                    failures.append(f'Node {n}: camera task placement differs from the selected workload')
            expected_dma='1' if a.raw_dma=='on' and (a.mode=='tracking' or a.preview_gray) else '0'
            if 'direct_dma' in fields and fields['direct_dma']!=expected_dma:
                failures.append(f'Node {n}: unqualified direct PSRAM DMA is active')
            if a.mode=='preview' and not a.preview_gray and 'dma_buffer' in fields:
                if fields['dma_buffer']!='32768' or fields.get('dma_chunk')!=str(a.expected_jpeg_dma_chunk):
                    failures.append(f'Node {n}: JPEG DMA batching profile did not become active')
            if a.mode=='preview' and a.jpeg_hts==1556 and fields.get('preview_hts')!='1556':
                failures.append(f'Node {n}: requested experimental JPEG HTS did not become active')
            if a.raw_ring is not None and (a.mode=='tracking' or a.preview_gray):
                chunk=int(fields.get('dma_chunk','0'))
                if a.expected_raw_chunk is not None and chunk!=a.expected_raw_chunk:
                    failures.append(f'Node {n}: raw EOF chunk changed during ring comparison')
                ring_kib=a.raw_ring or (64 if a.resolution=='vga' else 32)
                expected=(ring_kib*1024//chunk)*chunk if chunk else 0
                if fields.get('raw_ring_kib')!=str(a.raw_ring) or not expected or int(fields.get('dma_buffer','0'))!=expected:
                    failures.append(f'Node {n}: requested internal raw DMA ring did not become active')
            if a.mode=='tracking' and a.raw_buffers is not None and fields.get('buffers')!=str(a.raw_buffers):
                failures.append(f'Node {n}: actual framebuffer allocation differs from requested depth')
            if a.mode=='preview' and not a.preview_gray and a.jpeg_buffers and fields.get('buffers')!=str(a.jpeg_buffers):
                failures.append(f'Node {n}: actual JPEG framebuffer allocation differs from requested depth')
        if a.mode=='preview' and report.get('preview',{}).get(str(n),{}).get('frames',0)<2:
            failures.append(f'Node {n}: fewer than two preview frames')
        if a.mode=='preview' and report.get('preview',{}).get(str(n),{}).get('errors'):
            failures.append(f'Node {n}: preview request errors')
        before=report.get('health_before',{}).get(str(n),{})
        after=report['health_after'].get(str(n),{})
        failures.extend(f'Node {n}: {reason}' for reason in health_regressions(before,after))
    if a.mode=='preview':
        report['preview_transmitter_session']={}
        for n in a.nodes:
            match=re.search(r'udp budget: ([^\r\n]+)',str(report.get('camera_stats',{}).get(str(n),'')))
            report['preview_transmitter_session'][str(n)]=(
                {key:int(value) for key,value in re.findall(r'(\w+)=(-?\d+)',match[1])}
                if match else None)
    if a.capture_diagnostics is not None:
        report['capture_driver_measurement']={}
        for node in a.diagnostic_nodes or a.nodes:
            try:
                before=report.get('capture_counters_before',{}).get(str(node),'')
                after=report.get('camera_stats',{}).get(str(node),'')
                if parse_counters(before)['enabled']!=int(a.capture_diagnostics=='on') or parse_counters(after)['enabled']!=int(a.capture_diagnostics=='on'):
                    raise ValueError('Unexpected diagnostic state')
                if a.capture_diagnostics=='on':
                    report['capture_driver_measurement'][str(node)]=counter_rates(before,after)
            except ValueError as error:failures.append(f'Node {node}: {error}')
    failures.extend(audit_profiles(report))
    report['validation_errors']=failures
    report['health_poll_summary']={}
    for n in a.nodes:
        snapshots=[poll['nodes'][str(n)] for poll in report.get('health_polls',[])
                   if report.get('measurement_start_monotonic',0)<=poll['started_monotonic']<report.get('measurement_end_monotonic',0)]
        latencies=[]
        for snapshot in snapshots:
            reasons=health_regressions(report.get('health_before',{}).get(str(n),{}),snapshot)
            if reasons:failures.append(f'Node {n}: in-load health check: {reasons}')
            if 'request_end_monotonic' in snapshot:
                latencies.append(1000*(snapshot['request_end_monotonic']-snapshot['request_start_monotonic']))
        if snapshots:
            report['health_poll_summary'][str(n)]={'checks':len(snapshots),'successful':len(latencies),
                'max_ms':max(latencies) if latencies else None,
                'median_ms':statistics.median(latencies) if latencies else None}
    (root/'result.json').write_text(json.dumps(report,indent=2))
    print('RESULT',root,flush=True)
    print(json.dumps({'error':report.get('error'),'counts':report['event_counts'],'centroids':{n:{k:v for k,v in x.items() if k not in ['first','last']} for n,x in report['centroids'].items()}}),flush=True)
raise SystemExit(1 if report.get('error') or report.get('validation_errors') or report.get('analyzer_error') or report.get('stop_error') or report.get('final_error') else 0)
