"""Supplement saved tracking trials; do not alter their original measurements."""
import argparse
import hashlib
import json
import math
import re
from pathlib import Path


def quantile(values, q):
    if not values:
        return None
    values = sorted(values)
    pos = (len(values) - 1) * q
    lo = int(pos)
    return values[lo] + (values[min(lo + 1, len(values) - 1)] - values[lo]) * (pos - lo)


def summarize(events, node, start, end, width, height):
    def finite_number(value):
        return type(value) in (int, float) and math.isfinite(value)

    if not finite_number(start) or not finite_number(end) or end <= start:
        return {'errors': ['Invalid measurement interval']}
    selected = []
    for event in events:
        if not isinstance(event, dict):
            return {'errors': ['Malformed saved event']}
        if event.get('event') != 'centroids':
            continue
        payload = event.get('payload')
        if not isinstance(payload, dict) or type(payload.get('camera_id')) is not int:
            return {'errors': ['Malformed tracking payload or camera identity']}
        if payload['camera_id'] != node:
            continue
        observed = event.get('observed_monotonic')
        if not finite_number(observed):
            return {'errors': ['Missing or non-finite host observation timestamp']}
        if start <= observed < end:
            selected.append(event)
    errors = []
    if len(selected) < 2 or end <= start:
        return {'errors': ['Insufficient samples or invalid measurement interval']}
    payloads = [e['payload'] for e in selected]
    required = ('capture_us', 'sequence', 'boot_nonce', 'host_stream_generation', 'width', 'height')
    if any(any(type(p.get(k)) is not int for k in required) for p in payloads):
        return {'errors': ['Missing or non-integer tracking identity/geometry']}
    if any(not 0 < p['capture_us'] <= 0xffffffffffffffff
           or not 0 <= p['sequence'] <= 0xffffffff
           or not 0 <= p['boot_nonce'] <= 0xffffffff
           or not 0 <= p['host_stream_generation'] <= 0xffffffffffffffff for p in payloads):
        errors.append('Invalid fixed-width tracking identity')
    if any(p['width'] != width or p['height'] != height for p in payloads):
        errors.append('Unexpected tracking geometry')
    if len({p['boot_nonce'] for p in payloads}) != 1:
        errors.append('Sender boot identity changed')
    if len({p['host_stream_generation'] for p in payloads}) != 1:
        errors.append('Host stream generation changed')
    duplicate_captures = len(payloads) - len({p['capture_us'] for p in payloads})
    duplicate_sequences = len(payloads) - len({p['sequence'] for p in payloads})
    capture_reorders = sum(b['capture_us'] < a['capture_us'] for a, b in zip(payloads, payloads[1:]))
    deltas = [(b['sequence'] - a['sequence']) & 0xffffffff for a, b in zip(payloads, payloads[1:])]
    sequence_reorders = sum(d >= 0x80000000 for d in deltas)
    if duplicate_captures or duplicate_sequences or capture_reorders or sequence_reorders:
        errors.append('Repeated or reordered tracking identity')
    first = selected[0]
    residual = [1000 * (e['observed_monotonic'] - first['observed_monotonic'])
                - (e['payload']['capture_us'] - first['payload']['capture_us']) / 1000
                for e in selected]
    arrivals = [1000 * (b['observed_monotonic'] - a['observed_monotonic'])
                for a, b in zip(selected, selected[1:])]
    if any(delta < 0 for delta in arrivals):
        errors.append('Host observation timestamps reordered')
    return dict(errors=errors, received=len(selected),
                distinct_capture_fps=len({p['capture_us'] for p in payloads}) / (end - start),
                duplicate_captures=duplicate_captures, duplicate_sequences=duplicate_sequences,
                capture_reorders=capture_reorders, sequence_reorders=sequence_reorders,
                sequence_gaps=sum(d - 1 for d in deltas if 1 < d < 0x80000000),
                delivery_residual_p95_minus_median_ms=quantile(residual, .95) - quantile(residual, .5),
                delivery_residual_p99_minus_median_ms=quantile(residual, .99) - quantile(residual, .5),
                interarrival_p99_ms=quantile(arrivals, .99), interarrival_max_ms=max(arrivals))


def audit_session(report, node):
    """Require unambiguous saved command readbacks; never accept numeric prefixes."""
    errors = []
    modes = re.findall(r'^mode: ([^\r\n]+)', report.get('final_modes', {}).get(str(node), ''), re.M)
    if len(modes) != 1 or not re.fullmatch(r'OFF(?: \([^\r\n]*\))?', modes[0]):
        errors.append('Final OFF state not confirmed')
    stats = re.findall(r'^track: ([^\r\n]+)', report.get('camera_stats', {}).get(str(node), ''), re.M)
    counters = {}
    if len(stats) != 1:
        errors.append('Missing unique tracking statistics')
    else:
        pairs = [token.split('=', 1) for token in stats[0].split() if '=' in token]
        fields = dict(pairs)
        required = ('running', 'frames', 'acquired', 'capture_fail', 'detector_overflow', 'tx_drop')
        if len(fields) != len(pairs) or any(
                not re.fullmatch(r'[0-9]+', fields.get(k, '')) for k in required):
            errors.append('Malformed or ambiguous tracking statistics')
        else:
            counters = {k: int(fields[k]) for k in required if k != 'running'}
            if any(value > 0xffffffff for value in counters.values()):
                errors.append('Out-of-range tracking counters')
            if fields['running'] != '1' or counters['detector_overflow'] != 0:
                errors.append('Inactive detector or detector overflow')
    return errors, counters


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('index', type=Path)
    args = parser.parse_args()
    index_bytes = args.index.read_bytes()
    rows = []
    sizes = {'qvga': (320, 240), 'vga': (640, 480), 'hd': (1280, 720),
             'sxga': (1280, 1024), 'fhd': (1920, 1080)}
    for number, trial in enumerate(json.loads(index_bytes)):
        if not trial.get('run'):
            rows.append(dict(trial=number, errors=['Trial has no evidence directory']))
            continue
        root = Path(trial['run'])
        report = json.loads((root / 'result.json').read_text())
        if report['settings']['mode'] != 'tracking':
            continue
        if (trial.get('exit_code') != 0 or trial.get('error') or trial.get('validation_errors')
                or report.get('error') or report.get('validation_errors')):
            rows.append(dict(trial=number, errors=['Rejected by original evaluator'], evidence=str(root)))
            continue
        nodes = report['settings'].get('nodes')
        if (not isinstance(nodes, list) or not nodes
                or any(type(node) is not int for node in nodes) or len(set(nodes)) != len(nodes)):
            rows.append(dict(trial=number, errors=['Missing or ambiguous node scope'], evidence=str(root)))
            continue
        events = [json.loads(line) for line in (root / 'events.jsonl').read_text().splitlines() if line]
        for node in nodes:
            result = summarize(events, node, report['measurement_start_monotonic'],
                               report['measurement_end_monotonic'], *sizes[report['settings']['resolution']])
            original = report['centroids'][str(node)]
            if result.get('received') != original['packets']:
                result['errors'].append('Saved event count differs from original report')
            session_errors, counters = audit_session(report, node)
            result['errors'].extend(session_errors)
            result['session_counters'] = counters
            rows.append(dict(trial=number, node=node, resolution=report['settings']['resolution'],
                             raw_vco=report['settings']['raw_vco'], evidence=str(root), **result))
    out = dict(audit_source_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
               index_sha256=hashlib.sha256(index_bytes).hexdigest(),
               audited_rows=len(rows), passed=bool(rows) and all(not r['errors'] for r in rows),
               interpretation='Supplementary audit of immutable saved events, applied identically to controls and candidates. '
               'Delivery residual subtracts source elapsed time from host elapsed time; offset cancels but drift, '
               'capture/transport/host variation and delivered-frame survivor bias remain. Not absolute latency, '
               'exposure skew or independent clock jitter. Sequence gaps report missing received observations; '
               'session counters cover the whole camera session, not just the FPS window.', rows=rows)
    args.index.with_name('tracking-event-audit.json').write_text(json.dumps(out, indent=2) + '\n')
    print(json.dumps({k: v for k, v in out.items() if k != 'rows'}))
    for row in rows:
        print(json.dumps({k: row[k] for k in ('trial', 'node', 'errors', 'distinct_capture_fps', 'sequence_gaps') if k in row}))
    return 0 if out['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
