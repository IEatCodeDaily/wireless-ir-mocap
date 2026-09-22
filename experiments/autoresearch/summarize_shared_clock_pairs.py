"""Report paired tracking differences per node; never average away a regression."""
import argparse
import json
import statistics
import re
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'firmware/ftm_clocksync/tools'))
from audit_fps_profiles import audit

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('index', type=Path)
a = p.parse_args()
trials = json.loads(a.index.read_text())
results = []
all_errors = []
for resolution in ['hd', 'sxga', 'fhd']:
    group = [t for t in trials if t['arguments'][t['arguments'].index('--resolution')+1] == resolution]
    if len(group) != 6:
        continue
    reports = []
    reference_settings = None
    for number, trial in enumerate(group):
        r = json.loads((Path(trial['run']) / 'result.json').read_text())
        errors = audit(r)
        if trial.get('exit_code') or trial.get('error') or trial.get('validation_errors'):
            errors.append('Trial rejected by primary evaluator')
        if r['settings']['raw_vco'] != (560 if number % 2 == 0 else 360):
            errors.append('Unexpected pair order or clock')
        normalized = {k:v for k,v in r['settings'].items() if k != 'raw_vco'}
        if reference_settings is None:
            reference_settings = normalized
        if normalized != reference_settings or r['settings']['seconds'] != 60:
            errors.append('Pair settings changed beyond clock, or duration is not60s')
        if errors:
            all_errors.append(dict(evidence=trial['run'], errors=errors))
        reports.append(r)
    for node in ['0', '1', '2']:
        pairs = []
        for number in range(0, 6, 2):
            before, after = [r['centroids'][node]['window_fps'] for r in reports[number:number+2]]
            pairs.append(dict(baseline_fps=before, candidate_fps=after, delta_fps=after-before,
                              relative_percent=100*(after/before-1)))
        b = statistics.mean(v['baseline_fps'] for v in pairs)
        c = statistics.mean(v['candidate_fps'] for v in pairs)
        results.append(dict(resolution=resolution, node=int(node), pairs=pairs,
                            baseline_mean_fps=b, candidate_mean_fps=c,
                            relative_percent=100*(c/b-1), every_pair_improved=all(v['delta_fps']>0 for v in pairs),
                            reported_clock_valid=[bool(re.search(r'model: valid=1\b', r.get('clock_status',{}).get(node,''))) for r in reports],
                            health=[r.get('health_poll_summary',{}).get(node) for r in reports]))
complete = len(trials) == 18 and len(results) == 9 and not all_errors
out = dict(complete_and_audited=complete, completed_trials=len(trials), errors=all_errors, rows=results)
a.index.with_name('paired-clock-summary.json').write_text(json.dumps(out, indent=2)+'\n')
lines = ['# Shared raw-clock confirmation', '',
         f'Completed {len(trials)}/18 trials; complete and audited: {complete}.', '',
         '| Resolution | Node | Baseline FPS | Candidate FPS | Change | All three pairs improve |',
         '|---|---:|---:|---:|---:|---|']
for r in results:
    lines.append(f'| {r["resolution"]} | {r["node"]} | {r["baseline_mean_fps"]:.3f} | '
                 f'{r["candidate_mean_fps"]:.3f} | {r["relative_percent"]:+.1f}% | {r["every_pair_improved"]} |')
lines += ['', 'Baseline VCO560 versus candidate360, same32KiB ring and exact8-bit detector. '
          'Three60s pairs per node/resolution. No spatial accuracy or external timing qualification. '
          'A passing comparison still requires sustained-load and transition checks. '
          'Saved clock-valid flags are model telemetry; responder node2 has no fitted client model.']
a.index.with_name('paired-clock-summary.md').write_text('\n'.join(lines)+'\n')
print('\n'.join(lines))
if all_errors:
    raise SystemExit(1)
