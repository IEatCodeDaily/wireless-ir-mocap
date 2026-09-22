"""Compact policy, health and delivery accounting from immutable trial artifacts."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
a = p.parse_args()
rows = []
for number, trial in enumerate(json.loads(a.index.read_text())):
    if not trial.get('run'): continue
    report = json.loads((Path(trial['run'])/'result.json').read_text())
    settings = report['settings']
    for node in settings['nodes']:
        key = str(node)
        preview = settings['mode'] == 'preview'
        values = (report.get('preview',{}).get(key,{}).get('measurement',{}) if preview else
                  report.get('centroids',{}).get(key,{}))
        samples = [s['nodes'][key] for s in report.get('health_polls',[]) if key in s.get('nodes',{})]
        def minimum(field):
            found = [s[field] for s in samples if field in s]
            return min(found) if found else None
        rows.append(dict(trial=number,node=node,mode=settings['mode'],resolution=settings['resolution'],
            pacer=settings.get('udp_pacer') if node in (settings.get('udp_policy_nodes') or settings['nodes']) else 0,
            retry_limit=settings.get('udp_retries') if node in (settings.get('udp_policy_nodes') or settings['nodes']) else 4,
            backoff_cap_ms=settings.get('udp_backoff',128) if node in (settings.get('udp_policy_nodes') or settings['nodes']) else 128,
            gate_pass=not(trial.get('exit_code') or trial.get('error') or trial.get('validation_errors')),
            fps=values.get('unique_fps' if preview else 'window_fps'),
            udp=(report.get('udp_receiver_measurement') or {}).get(key),
            transmitter_session=(report.get('preview_transmitter_session') or {}).get(key),
            health=report.get('health_poll_summary',{}).get(key),
            sampled_min_free_internal=minimum('free_internal'),retained_min_internal=minimum('min_internal'),
            sampled_min_largest_dma=minimum('largest_dma'),evidence=trial['run']))
out = a.index.with_name('policy-summary.json')
out.write_text(json.dumps(rows,indent=2)+'\n')
print(out)
for row in rows:
    print(json.dumps({k:row[k] for k in ['trial','node','mode','pacer','retry_limit','gate_pass','fps','transmitter_session','health','retained_min_internal']}))
