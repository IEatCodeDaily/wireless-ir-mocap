"""Compare fixed-setting exploratory diagnostic images using saved evidence only."""
import argparse
import hashlib
import json
import math
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'firmware/ftm_clocksync/tools'))
from audit_fps_profiles import audit as audit_profile
import audit_tracking_events as tracking_audit
import summarize_extended_diagnostics as extended

EXPECTED = [('tracking', r) for r in ('qvga', 'vga', 'hd', 'sxga', 'fhd')] + [
    ('preview', r) for r in ('qvga', 'vga', 'hd')]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def normalize_settings(settings):
    return {key: value for key, value in settings.items() if key != 'expected_build_id'}


def options(arguments):
    result = {}
    for token in arguments:
        if token.startswith('--'):
            require(token not in result, 'Duplicate plan option: ' + token)
            current = token
            result[current] = []
        else:
            require(bool(result), 'Plan value without option')
            result[current].append(token)
    return result


def pair_rows(before, after):
    def keyed(rows):
        result = {}
        for row in rows:
            key = row['mode'], row['resolution']
            require(key in EXPECTED and key not in result, 'Unexpected or duplicate mode-resolution row')
            result[key] = row
        require(set(result) == set(EXPECTED), 'Missing mode-resolution rows')
        require(len({row['node'] for row in rows}) == 1, 'Plan must use one node')
        require(len({row['build_id'] for row in rows}) == 1, 'Build identity changed within plan')
        return result
    left, right = keyed(before), keyed(after)
    pairs = []
    for key in EXPECTED:
        a, b = left[key], right[key]
        require(a['node'] == b['node'] and a['device_identity'] == b['device_identity'], 'Node identity mismatch')
        require(normalize_settings(a['settings']) == normalize_settings(b['settings']), 'Settings differ beyond expected build ID')
        require(a['normalized_options'] == b['normalized_options'], 'Plan options differ beyond expected build ID')
        pairs.append((a, b))
    return pairs


def load_side(index, require_new_fields):
    trials = json.loads(index.read_text())
    require(isinstance(trials, list) and len(trials) == 8, 'Expected exactly eight completed trials')
    event_audit_path = index.with_name('tracking-event-audit.json')
    event_audit = json.loads(event_audit_path.read_text())
    require(event_audit.get('passed') is True and event_audit.get('index_sha256') == digest(index)
            and event_audit.get('audit_source_sha256') == digest(tracking_audit.__file__),
            'Tracking event audit is failed, stale, or from a different audit implementation')
    require(event_audit.get('audited_rows') == 5 and len(event_audit.get('rows', [])) == 5,
            'Tracking audit must cover exactly five tracking rows')
    audits = {}
    for row in event_audit['rows']:
        key = row.get('trial'), row.get('node')
        require(key not in audits and row.get('errors') == [], 'Duplicate or failed tracking audit row')
        audits[key] = row
    rows, covered = [], set()
    for number, trial in enumerate(trials):
        require(type(trial.get('exit_code')) is int and trial['exit_code'] == 0, 'Original trial did not pass')
        path = Path(trial['run']) / 'result.json'
        report = json.loads(path.read_text())
        require(not any(source.get(key) for source in (trial, report) for key in ('error', 'validation_errors')),
                'Original evaluator reported errors')
        settings = report['settings']
        require(settings.get('seconds') == 30 and len(settings.get('nodes', [])) == 1,
                'Expected single-node 30-second trial')
        node = settings['nodes'][0]
        require(type(node) is int, 'Invalid node ID')
        mode, resolution, build = settings['mode'], settings['resolution'], settings.get('expected_build_id')
        require(isinstance(build, str) and len(build) == 16 and all(c in '0123456789abcdef' for c in build),
                'Missing exact build identity')
        require(not settings.get('expected_build_map'), 'Unexpected build-map override')
        argv = options(trial['arguments'])
        for flag, expected in [('mode', mode), ('resolution', resolution), ('nodes', str(node)),
                               ('seconds', '30'), ('expected-build-id', build)]:
            require(argv.get('--' + flag) == [expected], 'Plan/report identity or duration mismatch: ' + flag)
        del argv['--expected-build-id']
        profile_errors = audit_profile(report)
        require(not profile_errors, 'Profile audit failed: ' + '; '.join(profile_errors))
        devices = [device for device in report['nodes'] if device.get('node_id') == node]
        require(len(devices) == 1 and devices[0].get('ip_address'), 'Missing unique device identity')
        identity = {key: devices[0].get(key) for key in ('node_id', 'ip_address', 'role')}
        health = [report['health_before'][str(node)]] + [p['nodes'][str(node)] for p in report['health_polls']] + [report['health_after'][str(node)]]
        require(len(health) > 2 and all(h.get('ok') is True and h.get('node_id') == node
                                      and h.get('build_id') == build for h in health), 'Health/build identity mismatch')
        require(all(b['uptime_us'] >= a['uptime_us'] for a, b in zip(health, health[1:])), 'Reboot during trial')
        require(all(h.get('last_fault') == 0 and h.get('recovery_count') == health[0].get('recovery_count')
                    and h.get('reset_reason') == health[0].get('reset_reason') for h in health), 'Recovery or fault during trial')
        health_summary = report.get('health_poll_summary', {}).get(str(node))
        require(isinstance(health_summary, dict) and type(health_summary.get('checks')) is int
                and health_summary['checks'] > 0 and health_summary.get('successful') == health_summary['checks'],
                'Missing or failed measurement health summary')
        diagnostic = extended.parse_snapshot(report['camera_stats'][str(node)])
        require(not diagnostic['errors'], 'Extended diagnostic readback invalid: ' + '; '.join(diagnostic['errors']))
        if require_new_fields:
            require(diagnostic.get('capture', {}).get('status') == 'present', 'New-image capture reject fields missing')
        if mode == 'tracking':
            key = number, node
            saved = audits.get(key)
            require(saved is not None and saved['resolution'] == resolution
                    and Path(saved['evidence']).resolve() == path.parent.resolve(), 'Tracking audit identity/coverage mismatch')
            events = [json.loads(line) for line in (path.parent / 'events.jsonl').read_text().splitlines() if line]
            dimensions = {'qvga': (320, 240), 'vga': (640, 480), 'hd': (1280, 720), 'sxga': (1280, 1024), 'fhd': (1920, 1080)}
            fresh = tracking_audit.summarize(events, node, report['measurement_start_monotonic'],
                                            report['measurement_end_monotonic'], *dimensions[resolution])
            require(not fresh['errors'] and fresh.get('received') == report['centroids'][str(node)]['packets'],
                    'Saved tracking events no longer match valid report')
            require(all(saved.get(k) == v for k, v in fresh.items()), 'Tracking event audit no longer matches saved events')
            session_errors, session_counters = tracking_audit.audit_session(report, node)
            require(not session_errors and saved.get('session_counters') == session_counters,
                    'Tracking session audit no longer matches readbacks')
            fps = saved['distinct_capture_fps']
            covered.add(key)
            drops = saved['session_counters']
            if require_new_fields:
                require(diagnostic.get('tracking_age', {}).get('status') == 'present'
                        and diagnostic['tracking_age'].get('running') is True,
                        'New-image active tracking age fields missing')
        else:
            fps = report['preview'][str(node)]['measurement']['unique_fps']
            require(fps == trial['preview'][str(node)]['unique_fps'], 'Preview index/report FPS mismatch')
            drops = report.get('preview_transmitter_session', {}).get(str(node))
            require(isinstance(drops, dict), 'Preview session drop statistics missing')
            diagnostic.pop('tracking_age', None)
            diagnostic['tracking_age_note'] = 'Inapplicable to preview; stopped-session tracking ages omitted.'
        require(type(fps) in (int, float) and math.isfinite(fps) and fps > 0, 'Invalid distinct FPS')
        rows.append(dict(trial=number, node=node, mode=mode, resolution=resolution, build_id=build,
                         settings=settings, normalized_options=argv, device_identity=identity,
                         evidence=str(path), result_sha256=digest(path), fps=fps,
                         health_summary=health_summary,
                         session_drops=drops, extended_diagnostics=diagnostic))
    require(covered == set(audits), 'Tracking audit does not cover the matching trials and nodes')
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('before_index', type=Path)
    parser.add_argument('after_index', type=Path)
    args = parser.parse_args()
    out = dict(comparison_valid=False, errors=[], rows=[], promotion=False,
               interpretation='Exploratory sequential before/after on one node; not randomized or repeated. '
               'Relative FPS changes include every gain and loss; no pass threshold or automatic promotion. '
               'Session drops cover whole sessions. Task ages are not exposure or network latency.')
    try:
        out['provenance'] = {name: digest(path) for name, path in {
            'before_index': args.before_index, 'after_index': args.after_index,
            'comparison_source': __file__, 'tracking_audit_source': tracking_audit.__file__,
            'extended_parser_source': extended.__file__,
            'profile_audit_source': Path(__file__).resolve().parents[2] / 'firmware/ftm_clocksync/tools/audit_fps_profiles.py'}.items()}
        for before, after in pair_rows(load_side(args.before_index, False), load_side(args.after_index, True)):
            out['rows'].append(dict(mode=before['mode'], resolution=before['resolution'], node=before['node'],
                                    before=before, after=after, relative_change_percent=100 * (after['fps'] / before['fps'] - 1)))
        out['comparison_valid'] = True
    except (OSError, ValueError, KeyError, TypeError) as error:
        out['errors'].append(str(error))
    args.after_index.with_name('diagnostic-image-comparison.json').write_text(json.dumps(out, indent=2) + '\n')
    lines = ['# Exploratory diagnostic image comparison', '', out['interpretation'], '',
             '| Mode / resolution | Node | Before distinct FPS | After distinct FPS | Change |',
             '|---|---:|---:|---:|---:|']
    for row in out['rows']:
        lines.append(f"| {row['mode']} / {row['resolution']} | {row['node']} | {row['before']['fps']:.3f} | {row['after']['fps']:.3f} | {row['relative_change_percent']:+.2f}% |")
    if out['errors']:
        lines += ['', 'Comparison invalid: ' + '; '.join(out['errors'])]
    lines += ['', 'Detailed health, session drops, diagnostic fields, and evidence hashes are in diagnostic-image-comparison.json.']
    args.after_index.with_name('diagnostic-image-comparison.md').write_text('\n'.join(lines) + '\n')
    print(json.dumps({key: value for key, value in out.items() if key != 'rows'}))
    return 0 if out['comparison_valid'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
