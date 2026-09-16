"""Diagnose 50 ms strobe pulses without silently treating glitches as clock edges.

Reads Saleae digital.csv; reports raw transitions as well as width-qualified
pulses. Any rejected complete high pulse makes timing results provisional.
All times are relative to the analyzer clock, not an absolute calibration.
"""
import argparse
import csv
import itertools
import json
from pathlib import Path
import statistics as st


def stats(values):
    if not values:
        return None
    values = sorted(values)
    return dict(n=len(values), mean=st.mean(values), median=st.median(values),
                rms=(st.mean(x*x for x in values))**.5, std=st.pstdev(values),
                minimum=values[0], maximum=values[-1], peak_to_peak=values[-1]-values[0],
                p95_abs=sorted(map(abs, values))[round(.95*(len(values)-1))],
                p99_abs=sorted(map(abs, values))[round(.99*(len(values)-1))])


def analyze(path, channels, startup_guard_s=0):
    if startup_guard_s < 0:
        raise ValueError('Startup guard must be nonnegative')
    pulses = {c: [] for c in channels}
    rejected = {c: 0 for c in channels}
    raw_rises = {c: 0 for c in channels}
    startup_excluded = {c: 0 for c in channels}
    high = {}; previous = {}; last_time = None
    with path.open(newline='') as f:
        reader = csv.DictReader(f)
        for row in reader:
            t = float(row['Time [s]'])
            if last_time is not None and t < last_time:
                raise ValueError('Non-monotonic capture timestamps')
            last_time = t
            for c in channels:
                value = int(row[f'Channel {c}'])
                if previous.get(c) == 0 and value == 1:
                    high[c] = t
                    raw_rises[c] += 1
                elif previous.get(c) == 1 and value == 0 and c in high:
                    start = high.pop(c); width = t-start
                    if start < startup_guard_s:
                        startup_excluded[c] += 1
                    elif .040 <= width <= .065:
                        pulses[c].append((start, width))
                    else:
                        rejected[c] += 1
                previous[c] = value
    report = {'status': 'diagnostic_only', 'pulse_width_gate_ms': [40,65],
              'startup_guard_s': startup_guard_s,
              'startup_excluded_complete_high_pulses': startup_excluded,
              'absolute_accuracy': 'Not measured; no independent calibrated reference',
              'channels': {}, 'pairs': {}}
    for c in channels:
        edges = [x[0] for x in pulses[c]]
        periods = [b-a for a,b in zip(edges,edges[1:])]
        report['channels'][str(c)] = dict(raw_rising_edges=raw_rises[c],
            qualified_pulses=len(edges), rejected_high_pulses=rejected[c],
            period_s=stats(periods), period_error_us=stats([(x-1)*1e6 for x in periods]),
            width_ms=stats([x[1]*1e3 for x in pulses[c]]))
    for a,b in itertools.combinations(channels,2):
        left=[x[0] for x in pulses[a]]; right=[x[0] for x in pulses[b]]
        pairs=[]; j=0
        for t in left:
            while j<len(right) and right[j]<t-.25: j+=1
            if j<len(right) and abs(right[j]-t)<.25:
                pairs.append((t,(right[j]-t)*1e6));j+=1
        offsets=[d for _,d in pairs]
        detail={'offset_b_minus_a_us':stats(offsets), 'matched_pulses':len(pairs),
                'unmatched_a':len(left)-len(pairs),'unmatched_b':len(right)-len(pairs)}
        if len(pairs)>1:
            mean_t=st.mean(t for t,_ in pairs); mean_d=st.mean(offsets)
            denom=sum((t-mean_t)**2 for t,_ in pairs)
            slope=sum((t-mean_t)*(d-mean_d) for t,d in pairs)/denom
            detail['relative_drift_ppm']=slope
            detail['detrended_jitter_us']=stats([d-mean_d-slope*(t-mean_t) for t,d in pairs])
        report['pairs'][f'{a}-{b}']=detail
    report['signal_clean'] = not any(rejected.values())
    report['note']='Width-qualified timing is provisional when raw glitches exist; no digital glitch filter was applied.'
    return report


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('csv',type=Path)
    parser.add_argument('--channels',type=int,nargs='+',default=[0,1,3])
    parser.add_argument('--startup-guard-ms',type=float,default=0,
                        help='Explicit acquisition-start exclusion; raw edge counts are retained')
    args=parser.parse_args()
    report=analyze(args.csv,args.channels,args.startup_guard_ms/1000)
    output=args.csv.parent/('guarded-diagnostic.json' if args.startup_guard_ms else 'timing-diagnostic.json')
    output.write_text(json.dumps(report,indent=2))
    print(json.dumps(report,indent=2))
    print('Saved:',output)
