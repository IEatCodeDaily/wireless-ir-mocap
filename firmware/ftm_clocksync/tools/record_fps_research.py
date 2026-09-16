"""Append completed hardware trials to the autoresearch ledger, without hardware access.

A passing exploratory run is a candidate, never automatically a kept optimization.
Raw result paths are the deduplication key; incomplete plans may be recorded again.
"""
import argparse
import csv
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('index', type=Path)
    parser.add_argument('--description', required=True)
    parser.add_argument('--ledger', type=Path, default=Path('experiments/autoresearch/results.tsv'))
    args = parser.parse_args()
    fields = ['timestamp', 'build_id', 'nodes', 'mode', 'resolution', 'status', 'evidence', 'description']
    existing = set()
    if args.ledger.exists():
        with args.ledger.open(newline='', encoding='utf-8') as f:
            existing = {row['evidence'] for row in csv.DictReader(f, delimiter='\t')}
    args.ledger.parent.mkdir(parents=True, exist_ok=True)
    new_file = not args.ledger.exists()
    with args.ledger.open('a', newline='', encoding='utf-8') as f:
        writer = csv.DictWriter(f, fieldnames=fields, delimiter='\t')
        if new_file:
            writer.writeheader()
        for number, trial in enumerate(json.loads(args.index.read_text(encoding='utf-8'))):
            evidence = trial.get('run', str(args.index.resolve()) + f'#trial-{number}')
            if evidence in existing:
                continue
            report_path = Path(evidence) / 'result.json'
            report = json.loads(report_path.read_text()) if report_path.is_file() else {}
            settings = report.get('settings', {})
            failed = bool(trial.get('exit_code') or trial.get('error') or trial.get('validation_errors') or not report)
            builds = sorted({str(h.get('build_id', 'unknown')) for h in report.get('health_before', {}).values()})
            metrics = {str(n): v.get('window_fps') for n, v in report.get('centroids', {}).items() if v.get('packets')}
            if settings.get('mode') == 'preview':
                metrics = {str(n): v.get('measurement', {}).get('unique_fps') for n, v in report.get('preview', {}).items()}
            writer.writerow(dict(timestamp=Path(evidence).name, build_id=','.join(builds),
                                 nodes=','.join(map(str, settings.get('nodes', []))),
                                 mode=settings.get('mode', 'unknown'), resolution=settings.get('resolution', 'unknown'),
                                 status='discard' if failed else 'candidate', evidence=evidence,
                                 description=args.description + '; FPS=' + json.dumps(metrics, sort_keys=True)
                                 + ('; transmitter_session=' + json.dumps(report['preview_transmitter_session'], sort_keys=True)
                                    if report.get('preview_transmitter_session') else '')))
            existing.add(evidence)


if __name__ == '__main__':
    main()
