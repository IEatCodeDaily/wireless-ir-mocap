"""Unqualified host prototype: compare native Y8 to an observed 2D reference.

No OV5640 pixel layout, orientation, square period, or luminance is assumed.
The caller must establish a trusted, stationary reference before device use.
"""
import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path


def geometry(data, width, height):
    if (type(width) is not int or type(height) is not int or width < 2 or height < 2
            or not isinstance(data, (bytes, bytearray)) or len(data) != width * height):
        raise ValueError('Expected a complete tightly packed Y8 frame with valid geometry')


def reference_summary(reference, width, height):
    geometry(reference, width, height)
    rows = [bytes(reference[y * width:(y + 1) * width]) for y in range(height)]
    columns = [bytes(reference[x::width]) for x in range(width)]
    row_counts = Counter(rows)
    if len(row_counts) < 2 or len(set(columns)) < 2:
        raise ValueError('Reference lacks distinguishable structure in both image axes')
    return {
        'sha256': hashlib.sha256(reference).hexdigest(),
        'distinct_row_signatures': len(row_counts),
        'distinct_column_signatures': len(set(columns)),
        'adjacent_row_transitions': sum(a != b for a, b in zip(rows, rows[1:])),
        'identical_row_pairs': sum(n * (n - 1) // 2 for n in row_counts.values()),
        'max_row_equivalence_class': max(row_counts.values()),
    }


def compare(reference, candidate, width, height):
    """Exact stationary-reference check; no fitting, rotation, alignment, or averaging."""
    summary = reference_summary(reference, width, height)
    geometry(candidate, width, height)
    changed_rows, mismatch_count, largest_error = [], 0, 0
    for y in range(height):
        start = y * width
        errors = [abs(a - b) for a, b in zip(reference[start:start + width], candidate[start:start + width])]
        count = sum(error != 0 for error in errors)
        mismatch_count += count
        largest_error = max(largest_error, max(errors))
        if count:
            changed_rows.append(y)
    return {'hardware_qualified': False, 'matches_reference': mismatch_count == 0,
            'width': width, 'height': height, 'reference': summary,
            'candidate_sha256': hashlib.sha256(candidate).hexdigest(),
            'mismatching_pixels': mismatch_count, 'mismatching_rows': changed_rows,
            'max_absolute_luminance_error': largest_error,
            'limitations': 'Synthetic-fixture prototype; reference correctness is external. '
            'Cannot detect permutations of identical rows, equal-luminance colors, or whole repeated periods. '
            'Not a freshness, exposure, frame cadence, or FPS qualification.'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('reference', type=Path)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('--width', required=True, type=int)
    parser.add_argument('--height', required=True, type=int)
    args = parser.parse_args()
    result = compare(args.reference.read_bytes(), args.candidate.read_bytes(), args.width, args.height)
    print(json.dumps(result, indent=2))
    return 0 if result['matches_reference'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
