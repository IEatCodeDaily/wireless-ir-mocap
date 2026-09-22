"""Plot a completed raw tuning comparison, including losses and memory cost."""
import argparse
import json
from pathlib import Path
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('summary', type=Path)
a = p.parse_args()
rows = json.loads(a.summary.read_text())
if not rows or any(not r['passed'] for r in rows):
    raise RuntimeError('Plot requires passing rows; consult the table for rejected runs')
resolutions = list(dict.fromkeys(r['resolution'] for r in rows))
fig, axes = plt.subplots(3, len(resolutions), figsize=(12, 9), squeeze=False)
for column, resolution in enumerate(resolutions):
    group = [r for r in rows if r['resolution'] == resolution]
    labels = [f'{r["raw_ring"]} KiB\nVCO {r["raw_vco"]}' for r in group]
    values = [
        [r['tracking']['window_fps'] for r in group],
        [r['driver']['rates_per_second']['event_overflow'] for r in group],
        [r['min_free_internal'] / 1024 for r in group],
    ]
    for row, numbers in enumerate(values):
        ax = axes[row, column]
        ax.bar(range(len(group)), numbers, color=['#477b9e'] + ['#008b77'] * (len(group)-2) + ['#477b9e'])
        for i, value in enumerate(numbers):
            ax.text(i, value, f'{value:.2f}', ha='center', va='bottom', fontsize=9)
        ax.set_xticks(range(len(group)), labels, fontsize=8)
        ax.set_ylim(0, max(numbers) * 1.2 if max(numbers) else 1)
        ax.spines[['top', 'right']].set_visible(False)
        ax.grid(axis='y', alpha=.2)
        ax.set_axisbelow(True)
        if column == 0:
            ax.set_ylabel(['Valid tracking FPS', 'Capture event overflows / s', 'Minimum free internal KiB'][row])
    axes[0, column].set_title(resolution.upper())
fig.suptitle('Raw capture tuning: throughput, losses and memory', fontsize=15)
fig.text(.5, .015, 'Node 0 • native Y8 • unchanged exact detector • diagnostics ON • VCO 0 = automatic\nExploration only; no optical accuracy or independent timing qualification.', ha='center', fontsize=9)
fig.tight_layout(rect=[0, .055, 1, .96])
out = a.summary.with_name('raw-comparison.png')
fig.savefig(out, dpi=160)
print(out.resolve())
