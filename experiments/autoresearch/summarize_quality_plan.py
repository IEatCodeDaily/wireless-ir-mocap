"""Summarize immutable hardware results without contacting nodes."""
import argparse
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('index', type=Path)
args = parser.parse_args()
trials = json.loads(args.index.read_text())
lines = ['# Shared-node throughput experiment', '',
         'FPS is per node. Preview FPS counts distinct decoded client frames; UDP completion is reported separately. '
         'Transmitter counters cover the entire session, not only the measurement window. '
         'A gate pass does not imply loss-free preview or optical/timing accuracy.', '',
         '| Trial | Mode/resolution | Profile | Node | Valid FPS | UDP FPS | Mean KiB/frame | Send errors | Oversize | Stale | Receiver expiry | Gate |',
         '|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|']
for i, trial in enumerate(trials):
    argv = trial['arguments']
    def option(name, default='?'):
        return argv[argv.index(name) + 1] if name in argv else default
    mode, resolution = option('--mode'), option('--resolution')
    valid = not (trial.get('exit_code') or trial.get('error') or trial.get('validation_errors'))
    profile = ('JPEG ' + option('--jpeg-quality', '20') + ', pacing=' + option('--udp-pacing') if mode == 'preview' else
               'ring=' + option('--raw-ring') + ', vco=' + option('--raw-vco') + ', div=' + option('--qvga-div'))
    values = trial.get('preview' if mode == 'preview' else 'tracking', {})
    for node, value in values.items():
        node_profile = profile
        if '--udp-pacer' in argv:
            scoped = []
            if '--udp-policy-nodes' in argv:
                for item in argv[argv.index('--udp-policy-nodes')+1:]:
                    if item.startswith('--'): break
                    scoped.append(item)
            if not scoped or node in scoped:
                node_profile += ', policy=' + option('--udp-pacer') + '/' + option('--udp-retries')
                if '--udp-backoff' in argv: node_profile += ', backoff=' + option('--udp-backoff')
        value = value or {}
        fps = value.get('unique_fps' if mode == 'preview' else 'window_fps')
        udp = (trial.get('udp') or {}).get(node, {})
        tx = (trial.get('preview_transmitter_session') or {}).get(node) or {}
        count = value.get('unique_frames', 0)
        mean_kib = value.get('valid_envelope_bytes', 0) / count / 1024 if count else None
        def fmt(v):
            return '—' if v is None else f'{v:.2f}'
        lines.append(f'| {i} | {mode}/{resolution} | {node_profile} | {node} | '
                     f'{fmt(fps) if valid else "rejected"} | {fmt(udp.get("complete_envelope_fps"))} | '
                     f'{fmt(mean_kib)} | {tx.get("send_errors", "—")} | {tx.get("oversize_frames", "—")} | '
                     f'{tx.get("stale_frames", "—")} | {udp.get("expired_assemblies", "—")} | {"pass" if valid else "FAIL"} |')
    if not values:
        lines.append(f'| {i} | {mode}/{resolution} | {profile} | — | rejected | — | — | — | — | — | — | FAIL |')
lines += ['', '## Evidence', '']
lines += [f'- Trial {i}: {trial.get("run", "no result")}' for i, trial in enumerate(trials)]
output = args.index.with_name('throughput-summary.md')
output.write_text('\n'.join(lines) + '\n', encoding='utf-8')
print(output)
