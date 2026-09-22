"""Explicit-run stationary squares evidence. Importing never contacts hardware."""
import argparse
import hashlib
import ipaddress
import json
import re
import sys
import time
from pathlib import Path
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'experiments/autoresearch'))
sys.path.insert(0,str(Path(__file__).resolve().parent))
from cip_experiment import run as run_cip_experiment, restore as restore_cip, validate_ack as cip_ack
sys.path.insert(0, str(ROOT / 'firmware/ftm_clocksync/tools'))
from pipeline_frame_metrics import validate_frame, health_regressions
from audit_fps_profiles import parse_profile_fields
from raw_square_pattern_validator import reference_summary, compare


def uint_token(value, bits, label):
    if not isinstance(value, str) or not re.fullmatch(r'[0-9]+', value):
        raise ValueError(f'Malformed {label}')
    result = int(value)
    if result >= 1 << bits:
        raise ValueError(f'Out-of-range {label}')
    return result


def frame_identity(raw, headers, session, previous=None):
    validate_frame(raw, 'qvga', True)
    h = {k.lower(): v for k, v in headers.items()}
    got_session = uint_token(h.get('x-ftmcs-stream-generation'), 64, 'session')
    generation = uint_token(h.get('x-ftmcs-source-generation'), 64, 'source generation')
    sequence = uint_token(h.get('x-ftmcs-source-sequence'), 32, 'sequence')
    capture = int.from_bytes(raw[17:25], 'little')
    if got_session != session or not capture:
        raise ValueError('Wrong preview session or missing capture identity')
    identity = dict(session=session, generation=generation, sequence=sequence, capture_us=capture)
    if previous is not None:
        delta = (sequence - previous['sequence']) & 0xffffffff
        if generation != previous['generation'] or not 0 < delta < 0x80000000:
            raise ValueError('Source restart, repeated or reordered frame')
        if capture <= previous['capture_us']:
            raise ValueError('Repeated or nonmonotonic capture timestamp')
    return identity


def profile(text, raw_chunk, perf, initialized=1):
    if not isinstance(text, str):
        raise ValueError('Profile command response is not text')
    lines = re.findall(r'^camera profile: ([^\r\n]+)', text, re.M)
    if len(lines) != 1:
        raise ValueError('Expected exactly one camera profile')
    fields = parse_profile_fields(lines[0])
    expected = {'initialized': initialized}
    if initialized:
        expected.update(pending=0, perf=int(perf == 'on'), qvga_div=8,
                        raw_ring_kib=32, raw_chunk_requested=raw_chunk,
                        direct_dma=0, dma_chunk=raw_chunk or 15360, dma_buffer=30720)
    for key, value in expected.items():
        if fields.get(key) != str(value):
            raise ValueError(f'Profile {key}={fields.get(key)!r}, expected {value}')
    return fields


def mode_off(text):
    if not isinstance(text, str) or len(re.findall(r'^mode: OFF \(', text, re.M)) != 1:
        raise ValueError('OFF mode readback unavailable')
    if len(re.findall(r'^mode:', text, re.M)) != 1:
        raise ValueError('Conflicting mode readbacks')


def command_ok(text, command=None):
    if not isinstance(text, str) or re.search(r'\b(?:FAILED|ERROR|Error)\b', text):
        raise ValueError(f'Control failed: {text!r}')
    label = ('sensor test pattern ' + command.split()[-1]) if command and command.startswith('cam pattern ') else command
    ack = (re.escape(label) if label else r'[^\r\n]+') + r': OK(?: \(volatile\))?[ \t\r]*$'
    if len(re.findall('^' + ack, text, re.M)) != 1:
        raise ValueError(f'Control acknowledgment missing: {text!r}')
    return text


def select_node(nodes, node_id):
    matches = [n for n in nodes if n.get('node_id') == node_id]
    if len(matches) != 1 or matches[0].get('online') is not True:
        raise ValueError('Requested node is not uniquely online')
    node = matches[0]
    ip = str(ipaddress.IPv4Address(node.get('ip_address')))
    if sum(n.get('ip_address') == ip for n in nodes) != 1:
        raise ValueError('Duplicate network endpoint')
    if not isinstance(node.get('port'), str) or not node['port']:
        raise ValueError('Missing Studio frame route')
    return node


def validate_health(snapshot, node_id, build_id):
    if snapshot.get('ok') is not True or snapshot.get('node_id') != node_id or snapshot.get('build_id') != build_id:
        raise ValueError('Health node/build identity mismatch')
    for key in ('node_id', 'uptime_us', 'recovery_count'):
        if type(snapshot.get(key)) is not int or snapshot[key] < 0:
            raise ValueError(f'Malformed health {key}')
    if snapshot.get('safe_boot') is not False:
        raise ValueError('Safe boot or missing safe-boot state')


def compare_saved(payload, reference):
    return compare(reference, payload, 320, 240)


def decode_response(raw):
    text = raw.decode('utf-8')
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


class Studio:
    def __init__(self, base):
        self.base = base.rstrip('/') + '/api/'

    def request(self, route, body=None):
        request = Request(self.base + route, data=None if body is None else json.dumps(body).encode(),
                          headers={'Content-Type': 'application/json'})
        with urlopen(request, timeout=35) as response:
            return response.read(), dict(response.headers.items())

    def api(self, route, body=None):
        raw, _ = self.request(route, body)
        return decode_response(raw)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--node', type=int, choices=range(4), required=True)
    parser.add_argument('--expected-build-id', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--reference-y8', type=Path)
    parser.add_argument('--frames', type=int, default=20)
    parser.add_argument('--raw-chunk', type=int, choices=(0, 3840), default=0)
    parser.add_argument('--raw-ring', type=int, choices=(32,), default=32)
    parser.add_argument('--qdiv', type=int, choices=(8,), default=8)
    parser.add_argument('--perf', choices=('on', 'off'), default='on')
    parser.add_argument('--sensor-registers', action='store_true',
                        help='Record read-only, non-atomic OV5640 ISP observations; never an FPS measurement')
    parser.add_argument('--cip-match-experiment', action='store_true', help='Explicit matched-current CIP/restore phases in the same UDP session')
    parser.add_argument('--cip-edge-experiment',action='store_true',help='One fixed matched24/22/6 edge24-to25-to24 experiment with original restoration')
    parser.add_argument('--studio', default='http://127.0.0.1:3001')
    args = parser.parse_args(argv)
    if args.frames < 20 or not re.fullmatch(r'[0-9a-f]{16}', args.expected_build_id):
        parser.error('Require >=20 frames and the full lowercase 16-hex build ID')
    if args.cip_edge_experiment:
        args.cip_match_experiment=True
    if args.cip_match_experiment:
        args.sensor_registers=True
    reference = args.reference_y8.read_bytes() if args.reference_y8 else None
    if reference is not None:
        reference_summary(reference, 320, 240)
    args.output.mkdir(parents=True, exist_ok=False)
    report = {'settings': {k: str(v) if isinstance(v, Path) else v for k, v in vars(args).items()},
              'classification': 'explicit-reference-comparison' if reference is not None else 'reference-candidate-only',
              'hardware_qualified': False, 'trusted_reference': False, 'fps_claim': False,
              'frames': [], 'controls': [], 'validation_errors': [], 'cleanup': {},
              'limitations': 'Exact pixel matching cannot detect equal rows/colors or repeated periods. Reference correctness is external; no autoalignment or promotion.'}
    if reference is not None:
        (args.output / 'explicit-reference.y8').write_bytes(reference)
        report['reference'] = reference_summary(reference, 320, 240)
    studio = Studio(args.studio)
    node = None
    command_route = None
    previous = None
    session = None
    cip_state={"restore_needed":False}

    def cmd(text):
        entry={'command':text,'state':'pending'}
        report['controls'].append(entry)
        try:
            result = studio.api(command_route + '/command', {'cmd': text})
            entry.update(state='response',response=result)
            return result
        except BaseException as error:
            entry.update(state='error',error_type=type(error).__name__,error=str(error))
            if hasattr(error,'code'):entry['http_status']=error.code
            if hasattr(error,'read'):
                try:
                    raw=error.read()
                    entry.update(response_body_hex=raw.hex(),response_body_utf8=raw.decode('utf-8',errors='replace'))
                except Exception as body_error:entry['body_read_error']=str(body_error)
            raise

    def sensor_registers(phase):
        if not args.sensor_registers:
            return
        text = cmd('cam sensorregs')
        (args.output / ('sensorregs-' + phase + '.txt')).write_text(str(text))
        command_ok(text, 'cam sensorregs')
        headers = re.findall(r'^sensorregs pid=0x5640 count=(\d+) before_us=(\d+) after_us=(\d+) nonatomic=1 writes=0[ \t\r]*$', text, re.M)
        pairs = re.findall(r'^sensorreg address=(0x[0-9a-f]{4}) value=(0x[0-9a-f]{2})[ \t\r]*$', text, re.M)
        if len(headers) != 1:
            raise ValueError('Missing or conflicting sensor register snapshot header')
        count, before, after = map(int, headers[0])
        values = {address: int(value, 16) for address, value in pairs}
        if not 0 < count <= 256 or len(pairs) != count or len(values) != count or after < before:
            raise ValueError('Incomplete, duplicate or invalid sensor register snapshot')
        snapshot=dict(phase=phase,before_us=before,after_us=after,nonatomic=True,registers=values)
        report.setdefault('sensor_registers', []).append(snapshot)
        return snapshot

    def health():
        start = time.monotonic()
        with urlopen(f'http://{node["ip_address"]}:8082/health', timeout=5) as response:
            result = json.load(response)
        result.update(request_start_monotonic=start, request_end_monotonic=time.monotonic())
        report.setdefault('health_readbacks', []).append(result)
        validate_health(result, args.node, args.expected_build_id)
        return result

    def frame(phase, index):
        nonlocal previous
        query = {'session': session}
        if previous is not None:
            query.update(after_source_generation=previous['generation'], after_sequence=previous['sequence'])
        raw, headers = studio.request('nodes/' + quote(node['port'], safe='') + '/frame?' + urlencode(query))
        stem = f'{phase}-{index:03d}'
        (args.output / (stem + '.bin')).write_bytes(raw)
        row = {'phase': phase, 'index': index, 'envelope': stem + '.bin', 'headers': headers,
               'observed_monotonic': time.monotonic(), 'envelope_sha256': hashlib.sha256(raw).hexdigest()}
        report['frames'].append(row)
        identity = frame_identity(raw, headers, session, previous)
        previous = identity
        row['identity'] = identity
        payload = raw[25:]
        (args.output / (stem + '.y8')).write_bytes(payload)
        from PIL import Image
        Image.frombytes('L', (320, 240), payload).save(args.output / (stem + '.png'))
        row.update(y8=stem + '.y8', png=stem + '.png')
        return payload, row

    try:
        nodes = studio.api('nodes/refresh', {})
        node = select_node(nodes, args.node)
        report['node_before'] = node
        report['health_before'] = health()
        command_route = 'nodes/' + quote('net@' + node['ip_address'], safe='')
        report['stop_before'] = studio.api('camera/stop', {})
        cmd('mode off --nomesh')
        mode_off(cmd('mode'))
        for text in ('cam perf ' + args.perf, 'cam rawdma off', 'cam rawring 32',
                     'cam rawchunk ' + str(args.raw_chunk), 'cam qdiv 8'):
            command_ok(cmd(text), text)
        configured = studio.api('camera/configure', dict(target_node_ids=[args.node], prefer_jpeg=False,
                                resolution='qvga', transport='udp', synchronized=False, capture_fps=0, jpeg_quality=20))
        report['configure'] = configured
        session = configured['session']
        if type(session) is not int or not 0 <= session < (1 << 64):
            raise ValueError('Invalid preview session')
        frame('initialize', 0)
        report['active_stats_before'] = cmd('cam stats')
        initial_profile = profile(report['active_stats_before'], args.raw_chunk, args.perf)
        sensor_registers('before-pattern')
        command_ok(cmd('cam pattern squares'), 'cam pattern squares')
        sensor_registers('after-pattern')
        for i in range(12):
            frame('drain', i)
        sensor_registers('after-drain')
        stationary_reference = None
        for i in range(args.frames):
            payload, row = frame('sample', i)
            if stationary_reference is None:
                stationary_reference = payload
                report['candidate_reference'] = reference_summary(payload, 320, 240)
            row['stationarity'] = compare_saved(payload, stationary_reference)
            if reference is not None:
                row['reference_comparison'] = compare_saved(payload, reference)
            if not row['stationarity']['matches_reference']:
                report['validation_errors'].append(f'Frame {i}: nonstationary pixels')
            if reference is not None and not row['reference_comparison']['matches_reference']:
                report['validation_errors'].append(f'Frame {i}: explicit reference mismatch')
        sensor_registers('after-samples')
        if args.cip_match_experiment:
            run_cip_experiment(cmd,lambda text,command:cip_ack(text,command,cip_state),sensor_registers,frame,compare_saved,
                               stationary_reference,reference,args.frames,cip_state,report,edge_experiment=args.cip_edge_experiment)
        report['active_stats_after'] = cmd('cam stats')
        if profile(report['active_stats_after'], args.raw_chunk, args.perf) != initial_profile:
            raise ValueError('Active camera profile changed')
        current = select_node(studio.api('nodes/refresh', {}), args.node)
        report['node_after'] = current
        if (current['port'], current['ip_address']) != (node['port'], node['ip_address']):
            raise ValueError('Studio node routing changed')
    except (Exception, KeyboardInterrupt) as error:
        report['validation_errors'].append(type(error).__name__ + ': ' + str(error))
    finally:
        # Each cleanup attempt is independent; no failed control may suppress stop.
        if command_route is not None:
            if cip_state['restore_needed']:
                try:
                    restore_cip(cmd,lambda text,command:cip_ack(text,command,cip_state),cip_state,report,'finally-before-pattern-off',sensor_registers)
                except BaseException as error:
                    report['validation_errors'].append('Cleanup CIP restore: '+type(error).__name__+': '+str(error))
            report['cip_state']=cip_state
            report['cleanup']['cip_restore_pending']=cip_state['restore_needed']
            for label, action in (
                ('pattern_off', lambda: command_ok(cmd('cam pattern off'), 'cam pattern off')),
                ('camera_stop', lambda: studio.api('camera/stop', {})),
                ('mode_off', lambda: cmd('mode off --nomesh')),
                ('final_mode', lambda: cmd('mode')),
                ('final_stats', lambda: cmd('cam stats'))):
                try:
                    report['cleanup'][label] = action()
                except Exception as error:
                    report['validation_errors'].append(f'Cleanup {label}: {error}')
            try:
                mode_off(report['cleanup'].get('final_mode'))
                profile(report['cleanup'].get('final_stats'), args.raw_chunk, args.perf, initialized=0)
            except Exception as error:
                report['validation_errors'].append(f'OFF verification: {error}')
            try:
                report['health_after'] = health()
                report['validation_errors'].extend(health_regressions(report.get('health_before', {}), report['health_after']))
            except Exception as error:
                report['validation_errors'].append(f'Health readback: {error}')
        report['passed_checks'] = not report['validation_errors']
        report['source_sha256'] = {str(Path(p).resolve()): hashlib.sha256(Path(p).read_bytes()).hexdigest()
                                  for p in (__file__, ROOT/'firmware/ftm_clocksync/tools/pipeline_frame_metrics.py',
                                            ROOT/'firmware/ftm_clocksync/tools/audit_fps_profiles.py',
                                            ROOT/'experiments/autoresearch/raw_square_pattern_validator.py',
                                            Path(__file__).with_name('cip_experiment.py'),
                                            Path(__file__).with_name('cip_register_audit.py'))}
        (args.output / 'result.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'output': str(args.output.resolve()), 'passed_checks': report['passed_checks'],
                      'classification': report['classification'], 'hardware_qualified': False}))
    return 0 if report['passed_checks'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
