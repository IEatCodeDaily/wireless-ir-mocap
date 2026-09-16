"""Summarize saved camera pipeline evidence; no hardware interaction."""
import csv,json,statistics,sys,struct
from collections import Counter,defaultdict
from pathlib import Path
from mcap.reader import make_reader
from analyze_strobe_capture import analyze,stats
root=Path(sys.argv[1]).resolve()
r=json.loads((root/'result.json').read_text())
out={'run':str(root),'settings':r['settings'],'error':r.get('error'),'analyzer_error':r.get('analyzer_error'),'analyzer_skipped':r.get('analyzer_skipped')}
out['validation_errors']=r.get('validation_errors',[])
out['review_warnings']=[]
out['udp_receiver_measurement']=r.get('udp_receiver_measurement')
if 'preview' in r:
    out['preview']={}
    for c,v in r['preview'].items():
        hs=v['sequences'];keys=[(h.get('x-ftmcs-stream-generation'),h.get('x-ftmcs-source-sequence')) for h in hs]
        times=[int(h['x-ftmcs-source-arrival-us']) for h in hs if h.get('x-ftmcs-source-arrival-us')]
        out['preview'][c]={'responses':v['frames'],'unique_frames':len(set(keys)),'errors':v['errors'],'observed_fps':(len(set(keys))-1)*1e6/(max(times)-min(times)) if len(times)>1 and max(times)>min(times) else None}
        out['preview'][c]['source_arrival_span_s']=(max(times)-min(times))/1e6 if len(times)>1 else None
        out['preview'][c]['request_latency_ms']=stats(v.get('latency_ms',[]))
        if 'measurement' in v:
            out['preview'][c]['fixed_window']=v['measurement']
        if v['errors']:out['review_warnings'].append(f'Node {c}: preview request errors; partial delivery is not a clean pass')
        sample=root/f'node{c}-last-frame.bin'
        if not sample.exists():sample=root/f'node{c}-frame.bin'
        if sample.exists():
            raw=sample.read_bytes()
            if len(raw)>=25:
                w,h=struct.unpack_from('<II',raw,1)
                sample_info={'sample_file':sample.name,'marker':chr(raw[0]),'width':w,'height':h,'payload_bytes':len(raw)-25}
                if raw[0] in (ord('J'),ord('U')):
                    from PIL import Image
                    from io import BytesIO
                    try:
                        im=Image.open(BytesIO(raw[25:]));im.load()
                        sample_info['jpeg_decoded_geometry_valid']=im.size==(w,h)
                        sample_info['extrema']=im.getextrema()
                        im.save(root/f'node{c}-frame.png')
                    except Exception as e:sample_info['decode_error']=str(e)
                else:
                    sample_info['packed_y8_length_valid']=len(raw)-25==w*h
                    sample_info['extrema']=[min(raw[25:]),max(raw[25:])] if len(raw)>25 else None
                out['preview'][c]['sample_frame']=sample_info
out['health_before']=r.get('health_before');out['health_after']=r.get('health_after')
capture=root/'digital.csv'
if capture.exists():
    edges={i:[] for i in range(4)};prev={}
    with capture.open() as f:
        for row in csv.DictReader(f):
            t=float(row['Time [s]'])
            for c in edges:
                v=int(row[f'Channel {c}'])
                if prev.get(c)==0 and v==1:edges[c].append(t)
                prev[c]=v
    out['gpio']={}
    for c,ts in edges.items():
        intervals=[(b-a)*1e6 for a,b in zip(ts,ts[1:])]
        out['gpio'][c]={'rises':len(ts),'period_us':stats(intervals),'observed_fps':(len(ts)-1)/(ts[-1]-ts[0]) if len(ts)>1 else None}
    if r['settings'].get('monitor'):
        selected=r['settings'].get('nodes',[0,1,2,3])
        if 2 in selected:out['clock_monitor']=analyze(capture,[2]+[n for n in selected if n!=2])
        else:out['clock_monitor_error']='Reference node 2 was not selected; no relative clock result.'
    else:out['gpio_meaning']='Free-running frame-grab pulses; not common scheduled seconds or optical exposure instants.'
rec=r.get('tracking_status',{}).get('recording',{})
if r['settings'].get('mode') == 'tracking' and rec.get('path'):
    path=Path(__file__).resolve().parents[3]/'mocap/studio'/rec['path']
    packets=defaultdict(list)
    with path.open('rb') as f:
        for schema,channel,message in make_reader(f).iter_messages():
            if channel.topic=='/mocap/centroids':
                x=json.loads(message.data);packets[x['camera_id']].append(x)
    out['mcap']={'path':str(path),'messages':sum(map(len,packets.values())),'nodes':{}}
    for c,ps in packets.items():
        gaps=sum(max(0,b['sequence']-a['sequence']-1) for a,b in zip(ps,ps[1:]) if a['boot_nonce']==b['boot_nonce'])
        elapsed=(ps[-1]['host_time_ns']-ps[0]['host_time_ns'])/1e9
        out['mcap']['nodes'][c]={'messages':len(ps),'observed_fps':(len(ps)-1)/elapsed if elapsed else 0,'sequence_gaps':gaps,'missing_fraction':gaps/(len(ps)+gaps),'marker_frames':sum(bool(x['markers']) for x in ps),'detection_us':stats([x['detection_us'] for x in ps]),'flags':dict(Counter(x['flags'] for x in ps))}
        saturated=sum(x['detection_us']==65535 for x in ps)
        out['mcap']['nodes'][c]['saturated_detection_samples']=saturated
        if saturated:out['review_warnings'].append(f'Node {c}: {saturated} detector durations hit the 16-bit wire limit; packet-derived mean is a lower bound, not the true CPU mean. Consult command stats for unclipped maxima.')
        intervals=[b['capture_us']-a['capture_us'] for a,b in zip(ps,ps[1:]) if a['boot_nonce']==b['boot_nonce'] and b['capture_us']>a['capture_us']]
        out['mcap']['nodes'][c]['source_interval_us']=stats(intervals)
        parity=[]
        for bit in [0,1]:
            group=[x for x in ps if x['sequence']%2==bit]
            parity.append({'frames':len(group),'marker_frames':sum(bool(x['markers']) for x in group)})
        out['mcap']['nodes'][c]['sequence_parity']=parity
        if min(x['frames'] for x in parity)>=20 and abs(parity[0]['marker_frames']/parity[0]['frames']-parity[1]['marker_frames']/parity[1]['frames'])>.95:
            out['review_warnings'].append(f'Node {c}: detections depend strongly on sequence parity; investigate image integrity or scene flicker before qualification')
(root/'summary.json').write_text(json.dumps(out,indent=2))
print(json.dumps(out,indent=2))
