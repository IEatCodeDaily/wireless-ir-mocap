"""Summarize saved diagnostic snapshots without changing measurement evidence."""
import argparse
import hashlib
import json
import re
from decimal import Decimal
from pathlib import Path

U32 = (1 << 32) - 1
COUNTERS = ('enabled time_us vsync_events eof event_overflow started no_buffer '
            'raw_size_reject queue_replace returned').split()
REJECTS = 'last_bytes expected_bytes chunk_bytes eof_chunks empty short_one_chunk other'.split()
AGE_SUFFIX = (' (last/max/mean; software capture-start to task milestones, '
              'not exposure or delivery)')


def uint(value, maximum=U32):
    if not re.fullmatch(r'[0-9]+', value) or int(value) > maximum:
        raise ValueError('Invalid unsigned integer: ' + value)
    return int(value)


def fields(text, names):
    tokens = text.split()
    pairs = [token.split('=', 1) for token in tokens]
    if any(len(pair) != 2 for pair in pairs):
        raise ValueError('Malformed diagnostic field')
    result = dict(pairs)
    if len(result) != len(pairs) or set(result) != set(names):
        raise ValueError('Missing, duplicate, or unexpected diagnostic fields')
    return result


def unique_line(lines, prefix):
    if any(line.startswith(prefix.rstrip()) and not line.startswith(prefix) for line in lines):
        raise ValueError('Malformed ' + prefix.strip())
    matches = [(i, line[len(prefix):]) for i, line in enumerate(lines) if line.startswith(prefix)]
    if len(matches) > 1:
        raise ValueError('Duplicate ' + prefix.strip())
    return matches[0] if matches else None


def parse_rejects(lines):
    reject = unique_line(lines, 'capture rejects: ')
    if reject is None:
        return {'status': 'absent_on_older_build', 'note': 'Line absent; build age is not inferred.'}
    counter = unique_line(lines, 'capture counters: ')
    if counter is None or reject[0] != counter[0] + 1:
        raise ValueError('Reject categories require adjacent counters from the same printed snapshot')
    raw = fields(counter[1], COUNTERS)
    counts = {key: uint(value, (1 << 63) - 1 if key == 'time_us' else U32)
              for key, value in raw.items()}
    if counts['enabled'] not in (0, 1):
        raise ValueError('Invalid diagnostic enable state')
    detail = {key: uint(value) for key, value in fields(reject[1], REJECTS).items()}
    if sum(detail[key] for key in ('empty', 'short_one_chunk', 'other')) & U32 != counts['raw_size_reject']:
        raise ValueError('Reject categories differ from same-snapshot total modulo 32 bits')
    size, expected, chunk = (detail[key] for key in ('last_bytes', 'expected_bytes', 'chunk_bytes'))
    if expected == 0:
        if any(detail.values()):
            raise ValueError('Uninitialized reject geometry has nonzero diagnostic values')
        classification = 'no_recorded_rejection'
    else:
        if chunk == 0 or size == expected:
            raise ValueError('Invalid rejected-frame geometry')
        classification = ('empty' if size == 0 else 'short_one_chunk'
                          if size < expected and expected - size == chunk else 'other')
    return {'status': 'present', 'counters': counts, 'rejects': detail,
            'last_classification': classification,
            'scope': 'Boot-cumulative enabled counters; last rejection can predate this session.'}


def parse_ages(lines):
    line = unique_line(lines, 'track age us: ')
    if line is None:
        return {'status': 'absent_on_older_build', 'note': 'Line absent; may also be a non-tracking readback.'}
    if not line[1].endswith(AGE_SUFFIX):
        raise ValueError('Missing or malformed age-unit description')
    raw = fields(line[1][:-len(AGE_SUFFIX)], ('ready', 'send_start', 'samples', 'invalid'))
    result = {key: uint(raw[key]) for key in ('samples', 'invalid')}
    triples = {}
    for key in ('ready', 'send_start'):
        parts = raw[key].split('/')
        if len(parts) != 3 or not re.fullmatch(r'[0-9]+\.[0-9]{2}', parts[2]):
            raise ValueError('Malformed age last/max/mean')
        last, maximum, mean = uint(parts[0]), uint(parts[1]), Decimal(parts[2])
        if last > maximum or mean > maximum:
            raise ValueError('Age last or mean exceeds maximum')
        if result['samples'] == 0 and (last or maximum or mean):
            raise ValueError('Nonzero age with no valid samples (or wrapped sample counter)')
        triples[key] = (last, maximum, mean)
        result[key + '_us'] = {'last': last, 'max': maximum, 'mean': float(mean)}
    if any(a > b for a, b in zip(triples['ready'], triples['send_start'])):
        raise ValueError('Capture-to-ready age exceeds capture-to-send-start age')
    track = unique_line(lines, 'track: ')
    if (track is None or track[0] + 3 != line[0]
            or not lines[track[0] + 1].startswith('track source: ')
            or not lines[track[0] + 2].startswith('track timing us: ')):
        raise ValueError('Age counts require the contiguous tracking snapshot')
    pairs = [token.split('=', 1) for token in track[1].split()]
    if any(len(pair) != 2 for pair in pairs) or len(dict(pairs)) != len(pairs):
        raise ValueError('Malformed or duplicate tracking fields')
    track_fields = dict(pairs)
    frames = uint(track_fields.get('frames', ''))
    running = uint(track_fields.get('running', ''), 1)
    if (result['samples'] + result['invalid']) & U32 != frames:
        raise ValueError('Age sample counts differ from tracking frames modulo 32 bits')
    result.update(status='present', frames=frames, running=bool(running),
                  scope='Last published tracking-session task milestones, including failed sends. '
                  'When not running these are retained historical values, not preview latency. '
                  'Not exposure or network delivery latency.')
    return result


def parse_snapshot(text):
    result = {'errors': []}
    if not isinstance(text, str):
        return {'errors': ['Diagnostic readback is not text']}
    if not text.strip():
        return {'errors': ['Diagnostic readback missing'], 'status': 'unavailable'}
    lines = text.splitlines()
    for key, parser in (('capture', parse_rejects), ('tracking_age', parse_ages)):
        try:
            result[key] = parser(lines)
        except ValueError as error:
            result[key] = {'status': 'invalid'}
            result['errors'].append(str(error))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('index', type=Path)
    args = parser.parse_args()
    index_bytes = args.index.read_bytes()
    rows = []
    for number, trial in enumerate(json.loads(index_bytes)):
        try:
            path = Path(trial['run']) / 'result.json'
            report_bytes = path.read_bytes()
            report = json.loads(report_bytes)
            if trial.get('exit_code') is None:
                raise ValueError('Trial is not completed')
            nodes = report['settings']['nodes']
            if not nodes:
                raise ValueError('Empty node scope')
            for node in nodes:
                rows.append(dict(trial=number, node=node, evidence=str(path),
                                 mode=report['settings']['mode'], resolution=report['settings']['resolution'],
                                 result_sha256=hashlib.sha256(report_bytes).hexdigest(),
                                 original_evaluator_passed=trial['exit_code'] == 0 and not any(
                                     source.get(key) for source in (trial, report)
                                     for key in ('error', 'validation_errors')),
                                 **parse_snapshot(report.get('camera_stats', {}).get(str(node), ''))))
        except (OSError, ValueError, KeyError, TypeError) as error:
            rows.append(dict(trial=number, errors=[str(error)]))
    out = dict(source_sha256=hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
               index_sha256=hashlib.sha256(index_bytes).hexdigest(), rows=rows,
               diagnostics_valid=bool(rows) and all(not row['errors'] for row in rows),
               interpretation='Supplementary saved-readback diagnostics, not an FPS or regression gate. '
               'Absent fields are unavailable, not zero. Same-text snapshots only; no cross-snapshot category comparisons. '
               'Ages are local software capture-start to task milestones, not exposure or delivery latency. '
               'Means are rounded to 0.01 us; uint32 sample rollover cannot yield a trustworthy mean.')
    args.index.with_name('extended-diagnostics.json').write_text(json.dumps(out, indent=2) + '\n', encoding='utf-8')
    print(json.dumps({key: value for key, value in out.items() if key != 'rows'}))
    return 0 if out['diagnostics_valid'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
