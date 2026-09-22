"""Supplementary delivery-variation analysis; not absolute latency or clock accuracy."""
import argparse
import json
from pathlib import Path

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('index',type=Path)
a=p.parse_args()
def quantile(values,q):
    v=sorted(values)
    if not v: return None
    pos=(len(v)-1)*q
    lo=int(pos)
    return v[lo]+(v[min(lo+1,len(v)-1)]-v[lo])*(pos-lo)
rows=[]
for number,trial in enumerate(json.loads(a.index.read_text())):
    if not trial.get('run'): continue
    r=json.loads((Path(trial['run'])/'result.json').read_text())
    if r['settings']['mode']!='preview': continue
    if trial.get('exit_code') or trial.get('error') or trial.get('validation_errors'):
        rows.append({'trial':number,'rejected':True}); continue
    for node,v in r['preview'].items():
        samples=[s for s in v['samples'] if r['measurement_start_monotonic']<=s['observed_monotonic']<r['measurement_end_monotonic']]
        if len(samples)<2: raise RuntimeError('Too few delivery samples')
        first=samples[0]
        residual=[1000*(s['observed_monotonic']-first['observed_monotonic'])-(s['capture_us']-first['capture_us'])/1000 for s in samples]
        gaps=[1000*(right['observed_monotonic']-left['observed_monotonic']) for left,right in zip(samples,samples[1:])]
        rows.append(dict(trial=number,node=node,retry_limit=r['settings'].get('udp_retries') if int(node) in (r['settings'].get('udp_policy_nodes') or r['settings']['nodes']) else 4,
            backoff_cap_ms=r['settings'].get('udp_backoff',128) if int(node) in (r['settings'].get('udp_policy_nodes') or r['settings']['nodes']) else 128,
            frames=len(samples),delivery_residual_p95_minus_median_ms=quantile(residual,.95)-quantile(residual,.5),
            delivery_residual_p99_minus_median_ms=quantile(residual,.99)-quantile(residual,.5),
            delivery_residual_range_ms=max(residual)-min(residual),
            client_interarrival_p99_ms=quantile(gaps,.99),client_interarrival_max_ms=max(gaps),evidence=trial['run']))
out={'interpretation':'Arrival elapsed time minus local driver capture-start elapsed time, among delivered frames only. Constant clock offset cancels; clock-rate drift, camera/transport/host delay variation and survivor bias remain. This is not absolute latency, exposure skew, FTM jitter or an independent timing measurement. No detrending or new FPS gate applied.','rows':rows}
path=a.index.with_name('delivery-variation.json')
path.write_text(json.dumps(out,indent=2)+'\n')
print(path)
for row in rows: print(json.dumps(row))
