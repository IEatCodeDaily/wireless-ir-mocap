"""Portable Studio preflight/arming. Python 3.10+, standard library only."""
import argparse
import datetime
import json
from pathlib import Path
import re
import sys
import urllib.request


def api(base, route, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(base.rstrip('/') + '/api/' + route,
                                     data=data, headers={'Content-Type': 'application/json',
                                                        'x-mocap-studio': '1'})
    with urllib.request.urlopen(request, timeout=60) as response:
        raw = response.read().decode()
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            return raw


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', default='http://127.0.0.1:3001')
    parser.add_argument('--expect', nargs='+', type=int, required=True, help='All expected node IDs')
    parser.add_argument('--measure', nargs='+', type=int, required=True, help='GPIO channels to measure; at least two')
    parser.add_argument('--action', choices=['check', 'arm', 'stop'], default='check')
    parser.add_argument('--out', type=Path, default=Path('runs'))
    parser.add_argument('--expected-build', help='Reject nodes whose OTA health build ID differs')
    args = parser.parse_args()
    identity_file = Path(__file__).resolve().parent.parent / 'firmware' / 'identity.json'
    if not args.expected_build and identity_file.exists():
        args.expected_build = json.loads(identity_file.read_text(encoding='utf-8'))['build_id']
    if len(set(args.measure)) < 2 or not set(args.measure) <= set(args.expect):
        parser.error('--measure needs at least two distinct IDs contained in --expect')
    folder = args.out / datetime.datetime.now().strftime('%Y%m%d-%H%M%S-%f')
    folder.mkdir(parents=True)
    report = {'time_utc': datetime.datetime.now(datetime.timezone.utc).isoformat(),
              'action': args.action, 'expected': args.expect, 'measured': args.measure, 'nodes': [], 'errors': []}
    try:
        api(args.url, 'health')
        nodes = api(args.url, 'nodes/refresh', {})
        if not isinstance(nodes, list):
            raise ValueError('Unexpected discovery response')
        ids = [n.get('node_id') for n in nodes]
        if len(ids) != len(set(ids)):
            raise ValueError('Duplicate node IDs; resolve before capture')
        missing = set(args.expect) - set(ids)
        if missing:
            report['errors'].append('Missing nodes: ' + str(sorted(missing)))
        responders = 0
        selected = []
        for node in nodes:
            node_id = node.get('node_id')
            if node_id not in args.expect:
                continue
            from urllib.parse import quote
            key = node.get('port') or node.get('key')
            if not key:
                report['errors'].append(f'Node {node_id}: missing command address')
                continue
            route = 'nodes/' + quote(key, safe='') + '/command'
            try:
                status = str(api(args.url, route, {'cmd': 'status'}))
                mode = str(api(args.url, route, {'cmd': 'mode'}))
                (folder / f'node{node_id}.txt').write_text(status + '\n' + mode, encoding='utf-8')
                identity = re.search(r'node_id=(\d+)', status)
                if not identity or int(identity[1]) != node_id:
                    raise ValueError('Status identity does not match discovered node')
                is_responder = bool(re.search(r'role=RESPONDER\b', status))
                responders += is_responder
                valid = bool(re.search(r'model:\s*valid=1\b', status))
                reference_ready = is_responder and bool(re.search(r'clock_ready=1 reference=1\b', mode))
                pulse_ready = valid or reference_ready
                if 'clock_source=' in mode and 'clock_ready=1' not in mode:
                    pulse_ready = False
                report['nodes'].append({'id': node_id, 'key': key, 'ip': node.get('ip_address') or node.get('ip'), 'model_valid': valid, 'pulse_ready': pulse_ready, 'status': status, 'mode': mode})
                if args.expected_build and args.action != 'stop':
                    ip = node.get('ip_address') or node.get('ip')
                    if not ip:
                        raise ValueError('No network address for firmware identity verification')
                    with urllib.request.urlopen(f'http://{ip}:8082/health', timeout=5) as response:
                        health = json.load(response)
                    report['nodes'][-1]['build_id'] = health.get('build_id')
                    if health.get('node_id') != node_id or health.get('build_id') != args.expected_build:
                        raise ValueError(f'Firmware mismatch: need {args.expected_build}, found {health.get("build_id")}')
                if node_id in args.measure:
                    selected.append((node_id, route))
                    if not pulse_ready and args.action != 'stop':
                        report['errors'].append(f'Node {node_id}: pulse clock not ready; pulses will be deferred')
            except Exception as error:
                report['errors'].append(f'Node {node_id}: {error}')
        if responders != 1 and args.action != 'stop':
            report['errors'].append(f'Expected exactly one responder; found {responders}')
        if args.action == 'stop' or (args.action == 'arm' and not report['errors']):
            for node_id, route in selected:
                try:
                    cmd = 'mode off --nomesh' if args.action == 'stop' else 'mode 1hz --nomesh'
                    reply = api(args.url, route, {'cmd': cmd})
                    mode = str(api(args.url, route, {'cmd': 'mode'}))
                    with (folder / f'node{node_id}.txt').open('a', encoding='utf-8') as log:
                        log.write('\n' + str(reply) + '\n' + mode)
                    expected = 'OFF' if args.action == 'stop' else '1HZ'
                    if not re.search(r'mode:\s*' + expected + r'\b', mode):
                        raise ValueError('Mode was not confirmed: ' + mode)
                except Exception as error:
                    report['errors'].append(f'Node {node_id}: {error}')
            # A partial arm is not a ready test. Best-effort rollback all targets.
            if args.action == 'arm' and report['errors']:
                for node_id, route in selected:
                    try:
                        api(args.url, route, {'cmd': 'mode off --nomesh'})
                    except Exception as error:
                        report['errors'].append(f'Rollback node {node_id}: {error}')
    except Exception as error:
        report['errors'].append(str(error))
    report['software_ready'] = not report['errors']
    (folder / 'preflight.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
    print(json.dumps(report, indent=2))
    print('Evidence:', folder.resolve())
    print('GPIO cadence and skew still require the logic analyzer.')
    return 2 if report['errors'] else 0


if __name__ == '__main__':
    sys.exit(main())
