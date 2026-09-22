"""Summarize raw-capture tuning without modifying immutable trial results."""
import argparse
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
a = p.parse_args()
rows = []
for number, trial in enumerate(json.loads(a.index.read_text())):
    if not trial.get('run'):
        rows.append(dict(trial=number, passed=False, error='No result artifact'))
        continue
    r = json.loads((Path(trial['run']) / 'result.json').read_text())
    s = r['settings']
    for node in s['nodes']:
        key = str(node)
        d = r.get('capture_driver_measurement', {}).get(key, {})
        samples = [poll['nodes'][key] for poll in r.get('health_polls', []) if key in poll.get('nodes', {})]
        def minimum(field):
            values = [v[field] for v in samples if field in v]
            return min(values) if values else None
        rows.append(dict(trial=number, node=node, resolution=s['resolution'],
            raw_ring=s.get('raw_ring'), raw_vco=s.get('raw_vco'),
            passed=not(trial.get('exit_code') or trial.get('error') or trial.get('validation_errors')),
            tracking=r.get('centroids', {}).get(key), driver=d,
            min_free_internal=minimum('free_internal'), min_largest_dma=minimum('largest_dma'),
            health=r.get('health_poll_summary', {}).get(key), evidence=trial['run']))
a.index.with_name('raw-summary.json').write_text(json.dumps(rows, indent=2) + '\n')
lines = ['# Raw pipeline comparison', '',
    'Single-node software capture metrics; no optical accuracy or external timing claim. '
    'VCO0 means per-resolution automatic selection. Counts use the driver snapshot interval.', '',
    '| Trial | Size | Ring KiB | VCO MHz | Valid FPS | Returns/s | Overflow/s | Rejects/s | Min internal KiB | Gate |',
    '|---|---|---:|---:|---:|---:|---:|---:|---:|---|']
for row in rows:
    if 'resolution' not in row:
        lines.append(f'| {row["trial"]} | missing | | | | | | | | FAIL |')
        continue
    rates = row['driver'].get('rates_per_second', {})
    def fmt(value):
        return '-' if value is None else f'{value:.2f}'
    fps = (row['tracking'] or {}).get('window_fps') if row['passed'] else None
    fields = [row['trial'], row['resolution'], row['raw_ring'], row['raw_vco'], fmt(fps),
        fmt(rates.get('returned')), fmt(rates.get('event_overflow')), fmt(rates.get('raw_size_reject')),
        fmt(row['min_free_internal'] / 1024 if row['min_free_internal'] is not None else None),
        'pass' if row['passed'] else 'FAIL']
    lines.append('| ' + ' | '.join(map(str, fields)) + ' |')
a.index.with_name('raw-summary.md').write_text('\n'.join(lines) + '\n')
print('\n'.join(lines))
