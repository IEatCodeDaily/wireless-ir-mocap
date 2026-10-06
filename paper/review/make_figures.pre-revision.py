"""Regenerate every paper figure + stats from retained logic-analyzer offsets.
Input: Thesis v2/experiments/reports/timesync-2026-09-09/analysis/offsets.csv
Run:   paperenv/.venv/bin/python make_figures.py
"""
import csv, json, math, statistics as st, sys
from pathlib import Path
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

SRC = Path("/mnt/e/OneDrive/College/Thesis v2/experiments/reports/timesync-2026-09-09/analysis/offsets.csv")
OUT = Path(__file__).parent / "figures"
OUT.mkdir(exist_ok=True)
rows = list(csv.DictReader(SRC.open()))

CAMPAIGN = "20260909-065110-campaign"           # common-firmware, counterbalanced block
CLEAN_FTM = ("20260908-173016/00-mcpwm-ftm", "20260908-173016/01-mcpwm-ftm", "20260908-174159/00-mcpwm-ftm")
BACKEND_RUN = "20260908-170156"                  # same build, backend swap


def sel(pred):
    return [r for r in rows if pred(r)]


def summ(v):
    a = sorted(abs(x) for x in v); n = len(v)
    q = lambda p: a[min(n - 1, round(p * (n - 1)))]   # nearest-rank, same rule as report
    return dict(n=n, mean=st.mean(v), sd=st.pstdev(v), rms=math.sqrt(sum(x * x for x in v) / n),
                p95=q(.95), p99=q(.99), max=a[-1])


src = {"No sync (local MAC)": "mcpwm:mac", "NTP-style UDP": "mcpwm:ntp", "AP TSF": "mcpwm:tsf",
       "FTM holdover": "mcpwm:frozen", "Live FTM": "mcpwm:ftm"}
stats = {}
data = []
for label, m in src.items():
    v = [float(r["offset_us"]) for r in sel(lambda r: CAMPAIGN in r["run"] and r["method"] == m)]
    stats[label] = summ(v); data.append([abs(x) for x in v])
hist = [r for r in rows if r["run"].endswith(CLEAN_FTM)]
stats["Live FTM, 3 repaired records"] = summ([float(r["offset_us"]) for r in hist])
load = [float(r["offset_us"]) for r in rows if r["method"] == "mcpwm:ftm-camera-load"]
stats["Live FTM, camera tracking load (provisional)"] = summ(load)
back = {"esp_timer callback": "esp:ftm", "FreeRTOS task": "task:ftm", "GPTimer (HW)": "gpt:ftm"}
for label, m in back.items():
    stats["Backend " + label] = summ([float(r["offset_us"]) for r in rows if BACKEND_RUN in r["run"] and r["method"] == m])

# self-check: headline numbers must match the published report (Table 4 / Table 1)
assert abs(stats["Live FTM"]["max"] - 1.688) < 1e-3, stats["Live FTM"]
assert abs(stats["NTP-style UDP"]["max"] - 55503.062) < 1e-2
assert abs(stats["Live FTM, 3 repaired records"]["max"] - 1.937) < 1e-3
assert stats["Live FTM"]["n"] == 180 and stats["Live FTM, 3 repaired records"]["n"] == 540

# Per-record table (three followers pooled per record), emitted as LaTeX so no number is hand-copied
def fmt(x): return f"{x:.2f}" if x < 100 else f"{x:,.0f}".replace(",", "\\,")
rec_rows = []
for label, m in src.items():
    for run in sorted({r["run"] for r in rows if CAMPAIGN in r["run"] and r["method"] == m}):
        rec_rows.append((label, f"C{int(run.split('/')[-1][:2]) + 1}", [float(r["offset_us"]) for r in rows if r["run"] == run]))
for i, run in enumerate(CLEAN_FTM):
    rec_rows.append(("Live FTM", f"H{i + 1}", [float(r["offset_us"]) for r in rows if r["run"].endswith(run)]))
rec_rows.append(("Live FTM, camera load", "L", load))
tex = []
for label, rec, v in rec_rows:
    s = summ(v)
    tex.append(f"{label} & {rec} & {s['n']} & {('+' if s['mean'] >= 0 else '$-$') + fmt(abs(s['mean']))} & {fmt(s['sd'])} & {fmt(s['p95'])} & {fmt(s['max'])} \\\\")
out, prev = [], None
for l in tex:                                   # thin gap between sources
    k = l.split(" & ")[0].replace(", camera load", "")
    if prev and k != prev: out.append("\\addlinespace[1pt]")
    out.append(l); prev = k
(OUT / "table_records.tex").write_text("\n".join(out) + "\n")
assert sum(1 for l, *_ in rec_rows if l == "Live FTM") == 4 and len(rec_rows) == 13, len(rec_rows)

plt.rcParams.update({"font.size": 8, "font.family": "serif", "font.serif": ["STIXGeneral", "DejaVu Serif"], "mathtext.fontset": "stix", "pdf.fonttype": 42, "axes.grid": True, "grid.alpha": .3})

# Fig 2: source comparison, |offset| log scale
fig, ax = plt.subplots(figsize=(3.5, 2.4))
ax.boxplot(data, whis=(0, 100), widths=.55, medianprops=dict(color="k"))
ax.set_yscale("log"); ax.set_ylabel(r"|follower $-$ reference| ($\mu$s)")
ax.set_xticks(range(1, 6), ["No\nsync", "NTP-\nstyle", "AP\nTSF", "FTM\nhold", "Live\nFTM"])
ax.axhline(1000, ls="--", lw=.8, color="0.4"); ax.text(5.45, 1150, "1 ms", ha="right", fontsize=7, color="0.3")
fig.tight_layout(); fig.savefig(OUT / "source_comparison.pdf"); plt.close(fig)

# Fig 3: live-FTM offset time series, 3 repaired records + campaign record
fig, ax = plt.subplots(figsize=(3.5, 2.2))
mk = {"0": "o", "1": "s", "3": "^"}
for node in "013":
    pts = [r for r in hist + sel(lambda r: CAMPAIGN in r["run"] and r["method"] == "mcpwm:ftm") if r["node"] == node]
    # concatenate records on one axis: record index * 65 s + t
    runs = sorted({r["run"] for r in pts})
    xs = [runs.index(r["run"]) * 65 + float(r["time_s"]) for r in pts]
    ax.plot(xs, [float(r["offset_us"]) for r in pts], mk[node], ms=2, mfc="none", label=f"node {node}")
for k in range(1, 4): ax.axvline(k * 65 - 2.5, color="0.6", lw=.6)
ax.set_xlabel("time within concatenated 60 s records (s)"); ax.set_ylabel(r"offset ($\mu$s)")
ax.legend(ncol=3, fontsize=7, loc="lower center", bbox_to_anchor=(.5, 1.0), frameon=False); ax.set_ylim(-2.2, 2.2)
fig.tight_layout(); fig.savefig(OUT / "ftm_timeseries.pdf"); plt.close(fig)


# Fig 1: system + measurement schematic (vector, no data); labels kept short, details live in the caption
fig, ax = plt.subplots(figsize=(3.5, 2.1)); ax.set_axis_off(); ax.set_xlim(0, 10); ax.set_ylim(0, 6)
def box(x, y, w, h, t, fc="white"):
    ax.add_patch(plt.Rectangle((x, y), w, h, fc=fc, ec="k", lw=.7))
    ax.text(x + w / 2, y + h / 2, t, ha="center", va="center", fontsize=5.6, linespacing=1.15)
def arrow(a, b, rad=0, **k):
    ax.annotate("", b, a, arrowprops=dict(arrowstyle="->", lw=.7, shrinkA=0, shrinkB=0,
                                          connectionstyle=f"arc3,rad={rad}", **k))
box(3.3, 4.9, 3.4, .9, "host hotspot (AP)\ntriangulation + tracking", "0.93")
xs = [.15, 2.65, 5.15, 7.65]; w = 2.2
for i, x in enumerate(xs):
    ref = i == 2
    box(x, 2.4, w, 1.7, f"node {i}\n" + ("FTM responder\n(reference)" if ref else "FTM\ninitiator") + "\nESP32-S3\n+ OV5640",
        "#dbe9f6" if ref else "white")
    arrow((x + w / 2, 4.1), (3.6 + i * 0.93, 4.9), color="0.5")                 # centroids over UDP
    arrow((x + .3, 2.4), (x + .3, 1.2), color="k")                            # GPIO41 pulse to analyzer
    if not ref:                                                                 # FTM exchange with responder
        ax.annotate("", (xs[2] + {0: .9, 1: 1.4, 3: 1.9}[i], 2.4), (x + (1.9 if x < 5 else .9), 2.4), arrowprops=dict(arrowstyle="<->", lw=.7, ls="--",
                    color="#1f77b4", shrinkA=0, shrinkB=0, connectionstyle=f"arc3,rad={.3 if x < 5 else -.9}"))
ax.text(.2, 4.5, "centroids (UDP)", fontsize=5.6, ha="left", va="center", color="0.35")
box(.15, .2, 9.7, 1.0, "logic analyzer, 16 MS/s\nGPIO41 pulse once per shared second", "0.93")
fig.tight_layout(pad=.1); fig.savefig(OUT / "system.pdf"); plt.close(fig)


sync = list(csv.DictReader(open("/mnt/e/Projects/wireless-ir-mocap/test-output/sync-matrix.csv")))
json.dump({"offset_stats": stats, "sync_matrix_3cam": sync}, (OUT / "stats.json").open("w"), indent=1)
for k, s in stats.items():
    print(f"{k:45s} n={s['n']:4d} mean={s['mean']:+11.3f} sd={s['sd']:10.3f} p95={s['p95']:10.3f} p99={s['p99']:10.3f} max={s['max']:10.3f}")
print("figures ->", OUT)
