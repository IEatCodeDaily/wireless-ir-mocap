#!/usr/bin/env python3
"""Timesync test analyzer: logic-analyzer CSV + firmware telemetry -> skew report.

Phase-1 tool (research_focus.md). Feed it:
  1. One or more logic-analyzer CSV exports of the strobe GPIO, one channel per
     node. Saleae Logic 2 "Time,Channel" CSV and generic "time,value" CSVs are
     auto-detected; passing --channel tags a file with a node name.
  2. Optionally, `mode status` console output (or telemetry S/M rows) per node
     with --telemetry <node=FILE> to correlate measured skew with drift/rtt.

Output: per-node edge-period stats, pairwise inter-node skew
(mean, std, p95, max) over the common capture window, and the correlation of
skew and model telemetry. Exit 0 means the GPIO criterion passed; 1 means
criterion failed; 2 means insufficient or invalid data. This is not an exposure test.

Usage:
  python analyze_timesync.py --channel node1=la_node1.csv --channel node2=la_node2.csv \
      [--channel node0=la_node0.csv] [--telemetry node1=telem_node1.txt] \
      [--window-start s] [--window-end s] [--json out.json]
"""
from __future__ import annotations

import argparse
import csv
import json
import math
import re
import sys
from pathlib import Path


def parse_edges(path: Path, column: int | None) -> list[float]:
    """Extract rising-edge timestamps (seconds) from a LA CSV export.

    Accepts: Saleae "Time [s],Channel" pairs, "index,time,value", or any CSV
    where one column parses as monotonically increasing seconds. If `column`
    is given (0-based), that column is used as the time axis directly.
    """
    edges: list[float] = []
    with open(path, newline="", encoding="utf-8", errors="replace") as fh:
        rows = list(csv.reader(fh))
    if not rows:
        return edges

    # Drop header rows (non-numeric first cell).
    body: list[list[str]] = []
    for row in rows:
        if not row:
            continue
        try:
            float(row[0])
        except ValueError:
            continue
        body.append(row)
    if not body:
        return edges

    n_cols = max(len(r) for r in body)
    if column is None:
        # Saleae digital: "Time [s]", then one column per channel of 0/1.
        # Find a 0/1-valued column (prefer the last) to do edge detection on.
        val_col = None
        for c in range(n_cols - 1, 0, -1):
            vals = {r[c].strip() for r in body if len(r) > c and r[c].strip() != ""}
            if vals and vals <= {"0", "1", "0.0", "1.0"}:
                val_col = c
                break
        if val_col is None:
            # Raw timestamp list (one edge per row).
            col = 1 if n_cols > 1 else 0
            edges = [float(r[col]) for r in body if len(r) > col]
            return edges
        # The first row describes an existing level, not an observed edge.
        # A capture beginning high must not gain an invented rise at time zero.
        prev = None
        for r in body:
            if len(r) <= val_col:
                continue
            cur = "1" if r[val_col].strip() in ("1", "1.0") else "0"
            if cur == "1" and prev == "0":
                edges.append(float(r[0]))
            prev = cur
        return edges

    edges = [float(r[column]) for r in body if len(r) > column]
    return edges


def parse_telemetry(path: Path) -> dict:
    """Pull drift_ppm / resid / rtt from `mode status` or S/M telemetry rows."""
    text = path.read_text(encoding="utf-8", errors="replace")
    out: dict = {}
    m = re.search(
        r"drift_ppm=(-?\d+\.?\d*)\s+resid_ns_std=(\d+\.?\d*)\s+"
        r"resid_ns_max=(\d+\.?\d*)\s+r2=(\d+\.?\d*)\s+rtt_med_ns=(\d+\.?\d*)",
        text,
    )
    if m:
        out.update(
            drift_ppm=float(m.group(1)),
            resid_ns_std=float(m.group(2)),
            resid_ns_max=float(m.group(3)),
            r2=float(m.group(4)),
            rtt_med_ns=float(m.group(5)),
        )
    else:
        # M,<role>,<node>,<rev>,<drift_ppm>,<std>,<max>,<rtt>,<age>
        m = re.search(r"^M,\w+,\d+,\d+,(-?\d+\.?\d*),(\d+\.?\d*),(\d+\.?\d*),(\d+\.?\d*)", text, re.M)
        if m:
            out.update(
                drift_ppm=float(m.group(1)),
                resid_ns_std=float(m.group(2)),
                resid_ns_max=float(m.group(3)),
                rtt_med_ns=float(m.group(4)),
            )
    return out


def period_stats(edges: list[float]) -> dict:
    if len(edges) < 2:
        return {"edges": len(edges)}
    periods = [b - a for a, b in zip(edges, edges[1:])]
    mean = sum(periods) / len(periods)
    std = math.sqrt(sum((p - mean) ** 2 for p in periods) / len(periods))
    return {
        "edges": len(edges),
        "period_mean_s": round(mean, 9),
        "period_std_s": round(std, 9),
        "period_min_s": round(min(periods), 9),
        "period_max_s": round(max(periods), 9),
    }


def pairwise_skew(a: list[float], b: list[float]) -> list[float]:
    """For every edge in `a`, the offset to the nearest edge of `b`, restricted
    to the common window and to matches within ±0.25 s (a quarter of the ~1 s
    period — anything farther is a dropped edge, not skew). Returns seconds."""
    if not a or not b:
        return []
    lo = max(a[0], b[0]) + 0.5
    hi = min(a[-1], b[-1]) - 0.5
    if hi <= lo:
        return []
    skew = []
    j = 0
    for t in a:
        if t < lo or t > hi:
            continue
        while j < len(b) - 1 and b[j] < t:
            j += 1
        cand = [b[j], b[max(0, j - 1)]]
        best = min(abs(c - t) for c in cand)
        if best <= 0.25:
            skew.append(best)
    return skew


def pct(values: list[float], p: float) -> float:
    if not values:
        return float("nan")
    s = sorted(values)
    idx = min(len(s) - 1, int(p * len(s)))
    return s[idx]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--channel", action="append", default=[],
                    metavar="NAME=FILE[:COL]", help="LA CSV export per node")
    ap.add_argument("--telemetry", action="append", default=[],
                    metavar="NAME=FILE", help="status/telemetry text per node")
    ap.add_argument("--window-start", type=float, default=None)
    ap.add_argument("--window-end", type=float, default=None)
    ap.add_argument("--json", type=Path, default=None, help="also write JSON report")
    ap.add_argument("--min-edges", type=int, default=30)
    args = ap.parse_args()

    if len(args.channel) < 2 or args.min_edges < 3:
        ap.error("give at least two --channel node=file; --min-edges must be >=3")

    series: dict[str, list[float]] = {}
    for spec in args.channel:
        name, _, rest = spec.partition("=")
        col = None
        # A Windows drive colon is part of the filename, not a column suffix.
        suffix = re.search(r":(\d+)$", rest)
        if suffix:
            col = int(suffix.group(1))
            rest = rest[:suffix.start()]
        if not name or not rest or name in series:
            ap.error("channel names must be unique and nonempty: NAME=FILE")
        edges = parse_edges(Path(rest), col)
        if args.window_start is not None:
            edges = [t for t in edges if t >= args.window_start]
        if args.window_end is not None:
            edges = [t for t in edges if t <= args.window_end]
        if any(not math.isfinite(t) for t in edges) or any(b <= a for a, b in zip(edges, edges[1:])):
            ap.error(f"{name}: edge times must be finite and strictly increasing")
        series[name] = edges

    names = sorted(series)
    print(f"Loaded {len(names)} channels: {', '.join(names)}\n")
    for name in names:
        e = series[name]
        st = period_stats(e)
        if len(e) >= 2:
            print(f"{name}: edges={st['edges']} period={st['period_mean_s']*1000:.3f} ms "
                  f"(std {st['period_std_s']*1e6:.2f} us, min {st['period_min_s']*1e6:.2f} us, "
                  f"max {st['period_max_s']*1e6:.2f} us)")
        else:
            print(f"{name}: edges={st['edges']} (need >=2 for period stats)")

    print("\nPairwise inter-node skew (nearest-edge, common window):")
    report = {"periods": {n: period_stats(series[n]) for n in names}, "skew": {}}
    for i in range(len(names)):
        for j in range(i + 1, len(names)):
            a, b = names[i], names[j]
            sk = pairwise_skew(series[a], series[b])
            if not sk:
                print(f"  {a} vs {b}: no common window")
                continue
            entry = {
                "n": len(sk),
                "mean_ns": round(sum(sk) * 1e9 / len(sk), 1),
                "std_ns": round(math.sqrt(sum((s - sum(sk)/len(sk))**2 for s in sk) / len(sk)) * 1e9, 1),
                "p95_ns": round(pct(sk, 0.95) * 1e9, 1),
                "max_ns": round(max(sk) * 1e9, 1),
            }
            report["skew"][f"{a}|{b}"] = entry
            print(f"  {a} vs {b}: mean {entry['mean_ns']} ns, std {entry['std_ns']} ns, "
                  f"p95 {entry['p95_ns']} ns, max {entry['max_ns']} ns (n={entry['n']})")

    telem = {}
    for spec in args.telemetry:
        name, _, path = spec.partition("=")
        telem[name] = parse_telemetry(Path(path))
    if telem:
        print("\nTelemetry correlation:")
        report["telemetry"] = telem
        for name, t in telem.items():
            print(f"  {name}: {t}")

    complete = (len(report['skew']) == len(names) * (len(names) - 1) // 2
                and all(len(e) >= args.min_edges for e in series.values())
                and all(v['n'] >= args.min_edges - 2 for v in report['skew'].values()))
    cadence = all(0.9 <= b - a <= 1.1 for e in series.values() for a, b in zip(e, e[1:]))
    sub_ms = complete and all(v['max_ns'] < 1_000_000 for v in report['skew'].values())
    code = 2 if not complete else (0 if cadence and sub_ms else 1)
    verdict = ('INCONCLUSIVE: insufficient comparable edges across all channels' if not complete
               else 'FAIL: GPIO cadence or <1 ms skew criterion failed' if code
               else 'PASS: observed GPIO cadence ~1 Hz and pairwise skew <1 ms; not exposure validation')
    report['criterion_ns'] = 1_000_000
    report['cadence_ok'] = cadence
    report['exit_code'] = code
    print(f"\n{verdict}")
    report["verdict"] = verdict

    if args.json:
        args.json.write_text(json.dumps(report, indent=1))
        print(f"JSON report: {args.json}")
    return code


if __name__ == "__main__":
    sys.exit(main())
