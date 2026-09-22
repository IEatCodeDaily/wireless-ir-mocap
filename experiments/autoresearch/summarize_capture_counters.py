"""Summarize stage counters and audit disabled-counter controls offline."""
import argparse,json,sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/'firmware/ftm_clocksync/tools'))
from pipeline_capture_metrics import COUNTERS,parse_counters,counter_rates
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('index',type=Path)
a=p.parse_args()
lines=['# Capture-stage diagnostic experiment','',
       'VSYNC means controller events and can include software-generated matrix pulses. It is not physical sensor FPS. '
       'Rates use local-clock snapshots; their interval differs slightly from the delivered-FPS window. '
       'A gate pass does not imply loss-free capture or optical/timing qualification.','',
       '| Trial | Mode / size | Diagnostics | Delivered FPS | VSYNC events/s | Starts/s | Returned/s | EOF/s | Raw rejects | Queue replacements | No buffer | Event overflow | Gate |',
       '|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|']
audits=[]
for number,t in enumerate(json.loads(a.index.read_text())):
    if not t.get('run'):continue
    r=json.loads((Path(t['run'])/'result.json').read_text())
    s=r['settings']; errors=[]
    for node in s.get('diagnostic_nodes') or s['nodes']:
        key=str(node); metrics={}
        try:
            before=r.get('capture_counters_before',{}).get(key,'')
            after=r.get('camera_stats',{}).get(key,'')
            b,e=parse_counters(before),parse_counters(after)
            want=int(s['capture_diagnostics']=='on')
            if b['enabled']!=want or e['enabled']!=want: raise ValueError('Unexpected enable state')
            if want: metrics=counter_rates(before,after)
            elif any(b[k]!=e[k] for k in COUNTERS): raise ValueError('Counters changed while disabled')
        except ValueError as error: errors.append(f'Node {node}: {error}')
        passed=not(t.get('exit_code') or t.get('error') or t.get('validation_errors') or errors)
        fps=(t.get('tracking',{}).get(key,{}).get('window_fps') if s['mode']=='tracking' else (t.get('preview',{}).get(key) or {}).get('unique_fps'))
        rates=metrics.get('rates_per_second',{}); counts=metrics.get('counts',{})
        def fmt(v):return '—' if v is None else f'{v:.2f}'
        values=[fmt(rates.get(k)) for k in ['vsync_events','started','returned','eof']]
        values += [str(counts.get(k,'—')) for k in ['raw_size_reject','queue_replace','no_buffer','event_overflow']]
        lines.append(f'| {number} | {s["mode"]}/{s["resolution"]} node{node} | {s["capture_diagnostics"]} | {fmt(fps) if passed else "rejected"} | '+' | '.join(values)+f' | {"pass" if passed else "FAIL"} |')
    audits.append(dict(trial=number,evidence=t['run'],errors=errors))
a.index.with_name('capture-counter-summary.md').write_text('\n'.join(lines)+'\n',encoding='utf-8')
a.index.with_name('capture-counter-audit.json').write_text(json.dumps(audits,indent=2))
print('\n'.join(lines))
if any(row['errors'] for row in audits):raise SystemExit(1)
