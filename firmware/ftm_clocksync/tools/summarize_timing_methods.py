"""Rebuild the experiment inventory from all completed and failed method tests."""
import json
from pathlib import Path

root=Path(__file__).resolve().parents[3]
lines=['# Timing method results — 8 September 2026','',
       'Generated from retained result JSON. SD and worst offsets include all observed rising edges; width qualification is reported separately in each diagnostic JSON. Offsets are follower minus node 2. These are relative GPIO measurements, not calibrated absolute accuracy.','',
       '| Run / method | Build | Capture | SD node 0 / 1 / 3 (us) | Worst absolute offset (us) | Evidence |',
       '|---|---|---|---|---:|---|']
for path in sorted((root/'test-output/timing-methods').glob('*/*/result.json')):
    r=json.loads(path.read_text()); settings=json.loads((path.parent.parent/'settings.json').read_text())
    label=path.parent.parent.name+'/'+path.parent.name
    evidence=path.parent.relative_to(root).as_posix()
    if r.get('error'):
        lines.append(f'| {label} | {settings["build"]} | ERROR: {r["error"].replace("|","/")} | — | — | [{evidence}](../{evidence}/result.json) |');continue
    values=[r.get('phase_vs_2_us',{}).get(str(c)) for c in [0,1,3]]
    qualified=[r['diagnostic']['channels'][str(c)]['qualified_pulses'] for c in range(4)]
    if min(qualified)<2 and settings.get('only_node') is None:
        lines.append(f'| {label} | {settings["build"]} | INCONCLUSIVE: complete pulses {qualified} | — | — | [raw + telemetry](../{evidence}/result.json) |');continue
    sd=' / '.join(f'{v["std"]:.3f}' if v else '—' for v in values)
    worst=max((max(abs(v['minimum']),abs(v['maximum'])) for v in values if v),default=0)
    counts='/'.join(str(r['raw_counts'][str(c)]) for c in range(4))
    note='; INCONCLUSIVE: user reconnected D3 during this capture' if label=='20260908-172251/02-mcpwm-ftm' else ''
    lines.append(f'| {label} | {settings["build"]} | {r["duration"]:g}s, 16 MS/s; edges {counts}{note} | {sd} | {worst:.3f} | [raw + telemetry](../{evidence}/result.json) |')
(root/'docs/TIMESYNC_METHOD_RESULTS_2026-09-08.md').write_text('\n'.join(lines)+'\n',encoding='utf-8')
print('\n'.join(lines[-8:]))
