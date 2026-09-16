"""Pure validation/accounting helpers; importing this module never contacts nodes."""
from io import BytesIO
import struct
from PIL import Image

RESOLUTIONS = {'qvga': (320, 240), 'vga': (640, 480), 'hd': (1280, 720),
               'sxga': (1280, 1024), 'fhd': (1920, 1080)}


def health_regressions(before, after):
    required = ('uptime_us', 'recovery_count', 'build_id',
                'request_start_monotonic', 'request_end_monotonic')
    if any(k not in snapshot for snapshot in (before, after) for k in required):
        return ['health/restart validation unavailable']
    reasons = []
    if before['build_id'] != after['build_id']:
        reasons.append('firmware identity changed')
    if before['recovery_count'] != after['recovery_count']:
        reasons.append('recovery counter changed')
    # A restart can be hidden by uptime_after > uptime_before in a long run.
    # Bound the boot epoch using each request's host-monotonic interval.
    boot = [(s['request_start_monotonic']-s['uptime_us']/1e6,
             s['request_end_monotonic']-s['uptime_us']/1e6) for s in (before,after)]
    # Allow 10ms plus 200ppm elapsed-time drift between independent clocks.
    tolerance = .01 + max(0, after['request_end_monotonic']-before['request_start_monotonic'])*.0002
    if max(x[0] for x in boot) > min(x[1] for x in boot)+tolerance:
        reasons.append('boot epoch changed (reset or invalid uptime)')
    return reasons


def validate_frame(raw, resolution, gray=False):
    if len(raw) < 25:
        raise ValueError('Short image envelope')
    width, height = struct.unpack_from('<II', raw, 1)
    if (width, height) != RESOLUTIONS[resolution]:
        raise ValueError(f'Requested {resolution}, received {width}x{height}')
    expected_marker = ord('V') if gray else ord('U')
    if raw[0] != expected_marker:
        raise ValueError('Unexpected frame format/transport')
    if gray:
        if len(raw) - 25 != width * height:
            raise ValueError('Invalid UDP Y8 payload length')
    else:
        payload = raw[25:]
        if not payload.startswith(b'\xff\xd8') or not payload.endswith(b'\xff\xd9'):
            raise ValueError('Incomplete JPEG payload')
        with Image.open(BytesIO(payload)) as decoded:
            decoded.load()
            if decoded.size != (width, height):
                raise ValueError('JPEG geometry mismatch')
    return width, height


def summarize_frames(samples, start, end):
    """Receiver-observed throughput in a fixed host-monotonic window.

    Sequence gaps include source-side deliberate drops; they are NOT a network
    packet-loss metric. Generation changes keep restarted sequences distinct.
    """
    if end <= start:
        raise ValueError('Measurement window must have positive duration')
    seen, unique = set(), []
    missing_identity = 0
    selected = [s for s in samples if start <= s['observed_monotonic'] < end]
    for sample in selected:
        headers = {k.lower(): v for k, v in sample['headers'].items()}
        generation, sequence = (headers.get('x-ftmcs-source-generation',headers.get('x-ftmcs-stream-generation')),
                                headers.get('x-ftmcs-source-sequence'))
        if generation is None or sequence is None:
            missing_identity += 1
            continue
        key = str(generation), int(sequence)
        if key not in seen:
            unique.append((key, sample))
            seen.add(key)
    gaps, reorders = 0, 0
    capture_seen, capture_last = set(), {}
    capture_missing = capture_duplicates = capture_reorders = 0
    for (generation, _), sample in unique:
        stamp = sample.get('capture_us')
        if not isinstance(stamp, int) or stamp <= 0:
            capture_missing += 1
            continue
        if (generation, stamp) in capture_seen:
            capture_duplicates += 1
        elif generation in capture_last and stamp < capture_last[generation]:
            capture_reorders += 1
        capture_seen.add((generation, stamp))
        capture_last[generation] = max(stamp, capture_last.get(generation, stamp))
    last_by_generation = {}
    for (generation, sequence), _ in unique:
        if generation in last_by_generation:
            delta = (sequence - last_by_generation[generation]) & 0xffffffff
            if 0 < delta < 0x80000000:
                gaps += delta - 1
            else:
                reorders += 1
                continue
        last_by_generation[generation] = sequence
    return {'responses_in_window': len(selected), 'unique_frames': len(unique),
            'unique_fps': len(unique) / (end-start),
            'duplicate_responses': len(selected)-missing_identity-len(unique),
            'missing_identity': missing_identity, 'sequence_gaps': gaps,
            'missing_capture_timestamp': capture_missing,
            'duplicate_capture_timestamps': capture_duplicates,
            'reordered_capture_timestamps': capture_reorders,
            'reordered_frames': reorders, 'generations': len(last_by_generation),
            'valid_envelope_bytes': sum(s['bytes'] for _, s in unique),
            'measurement_seconds': end-start}
