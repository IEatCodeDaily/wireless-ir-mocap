"""Audit saved active-profile readbacks without contacting hardware.

Applies the same supplementary gate to controls and candidates. Raw evidence
is immutable; write a separate audit instead of rewriting historical results.
"""
import argparse
import json
import re
from pathlib import Path



def parse_profile_fields(text):
    """Parse one profile payload without accepting partial values or duplicates."""
    fields = {}
    for token in text.split():
        match = re.fullmatch(r'([A-Za-z_][A-Za-z_0-9]*)=(-?[0-9]+)', token)
        if match is None:
            raise ValueError(f'Malformed camera profile token: {token!r}')
        key, value = match.groups()
        if key in fields:
            raise ValueError(f'Duplicate camera profile field: {key}')
        fields[key] = value
    if not fields:
        raise ValueError('Empty camera profile payload')
    return fields


def audit_raw_chunk(settings, fields):
    """Explicit chunk controls must match both requested and realized DMA geometry."""
    requested = settings.get('raw_chunk')
    if requested is None:
        return []  # Historical firmware/plans do not expose this control.
    errors = []
    if requested not in (0, 3840, 7680):
        return ['Unsupported raw chunk request']
    if fields.get('raw_chunk_requested') != str(requested):
        errors.append('Raw chunk requested readback differs')
    chunk_workload = settings.get('mode') == 'tracking' or (
        settings.get('mode') == 'preview' and settings.get('preview_gray') is True
        and settings.get('transport') == 'udp')
    if requested and (not chunk_workload or settings.get('resolution') != 'qvga'
                      or settings.get('raw_dma') != 'off'):
        errors.append('Nonzero raw chunk requires QVGA tracking or gray UDP preview with copy DMA')
    raw = settings.get('mode') == 'tracking' or settings.get('preview_gray')
    if not raw:
        return errors
    actual_expected = requested or (10240 if settings.get('resolution') == 'sxga' else 15360)
    if fields.get('dma_chunk') != str(actual_expected):
        errors.append('Actual raw DMA chunk differs from requested/default chunk')
    if settings.get('expected_raw_chunk') is not None and settings['expected_raw_chunk'] != actual_expected:
        errors.append('Expected raw chunk conflicts with requested/default chunk')
    if fields.get('direct_dma') != '0':
        errors.append('Raw chunk comparison requires copy DMA readback')
    ring = settings.get('raw_ring')
    if ring is None:
        try: ring = int(fields.get('raw_ring_kib', ''))
        except ValueError: ring = -1
    if ring not in (0, 32, 48, 64):
        errors.append('Invalid raw DMA ring readback')
    else:
        if fields.get('raw_ring_kib') != str(ring):
            errors.append('Requested raw DMA ring differs')
        kib = ring or (64 if settings.get('resolution') == 'vga' else 32)
        capacity = (kib * 1024 // actual_expected) * actual_expected
        if fields.get('dma_buffer') != str(capacity):
            errors.append('Raw DMA buffer does not match complete chunks within requested ring')
    return errors


def audit(report):
    errors = []
    settings = report.get('settings', {})
    mapping = {'raw_vco': 'raw_vco', 'qvga_div': 'qvga_div',
               'jpeg_vco': 'jpeg_vco', 'jpeg_hts': 'jpeg_hts_requested',
               'raw_chunk': 'raw_chunk_requested', 'raw_ring': 'raw_ring_kib', 'raw_buffers': 'raw_buffers_requested',
               'jpeg_buffers': 'jpeg_buffers_requested'}
    for node in settings.get('nodes', []):
        matches = re.findall(r'camera profile: ([^\r\n]+)',
                             report.get('camera_stats', {}).get(str(node), ''))
        if len(matches) != 1:
            errors.append(f'Node {node}: expected exactly one active profile')
            continue
        try:
            fields = parse_profile_fields(matches[0])
        except ValueError as error:
            errors.append(f'Node {node}: {error}')
            continue
        errors.extend(f'Node {node}: {error}' for error in audit_raw_chunk(settings, fields))
        expected = {field: str(settings[key]) for key, field in mapping.items()
                    if settings.get(key) is not None}
        expected.update(initialized='1', pending='0')
        if settings.get('perf') is not None:
            expected['perf'] = '1' if settings['perf'] == 'on' else '0'
        for field, value in expected.items():
            if fields.get(field) != value:
                errors.append(f'Node {node}: {field}={fields.get(field)}, expected {value}')
        if settings.get('raw_buffers') is not None and (settings.get('mode') == 'tracking' or
                (settings.get('mode') == 'preview' and settings.get('preview_gray') is True)):
            if fields.get('buffers') != str(settings['raw_buffers']):
                errors.append(f'Node {node}: realized raw framebuffer count differs')
        if settings.get('udp_pacing') is not None:
            requested_budget = re.fullmatch(r'([1-9][0-9]*),([1-9][0-9]*)', str(settings['udp_pacing']))
            budgets = re.findall(r'^udp budget: ([^\r\n]+)$', report.get('camera_stats', {}).get(str(node), ''), re.M)
            try:
                if requested_budget is None or len(budgets) != 1:
                    raise ValueError('Expected one budget and a valid requested byte rate/burst')
                budget = parse_profile_fields(budgets[0])
                if (budget.get('bytes_per_second'), budget.get('burst')) != (
                        str(int(requested_budget[1]) * 1000), str(int(requested_budget[2]))):
                    raise ValueError('Active UDP byte rate/burst differs from requested budget')
            except ValueError as error:
                errors.append(f'Node {node}: {error}')

        if settings.get('radio_power') is not None:
            radio = re.search(r'radio profile: txpower_quarter_dbm=(-?\d+)',
                              report.get('camera_stats', {}).get(str(node), ''))
            if not radio or int(radio[1]) != settings['radio_power']:
                errors.append(f'Node {node}: requested radio power did not become active')
        if node in (settings.get('udp_policy_nodes') or settings.get('nodes', [])):
            requested = {field: str(settings[key]) for key,field in
                         [('udp_pacer','pacer'),('udp_retries','retry_limit'),('udp_backoff','backoff_cap_ms')]
                         if settings.get(key) is not None}
            if requested:
                policies = re.findall(r'udp policy: ([^\r\n]+)', report.get('camera_stats', {}).get(str(node), ''))
                fields = dict(re.findall(r'(\w+)=(\d+)', policies[0])) if len(policies)==1 else {}
                for field,value in requested.items():
                    if fields.get(field)!=value:errors.append(f'Node {node}: UDP {field} did not match {value}')
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('index', type=Path)
    args = parser.parse_args()
    rows = []
    for trial in json.loads(args.index.read_text()):
        path = Path(trial['run']) / 'result.json'
        errors = audit(json.loads(path.read_text()))
        rows.append({'evidence': str(path), 'errors': errors})
    output = args.index.with_name('profile-audit.json')
    output.write_text(json.dumps({'version': 1, 'rows': rows}, indent=2))
    failed = [row for row in rows if row['errors']]
    print(json.dumps({'audited': len(rows), 'failed': failed, 'output': str(output)}))
    return bool(failed)


if __name__ == '__main__':
    raise SystemExit(main())
