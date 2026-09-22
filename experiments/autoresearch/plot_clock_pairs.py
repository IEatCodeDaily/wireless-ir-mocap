"""Render the measured paired clock trials; no hardware access."""
import json
from pathlib import Path

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

source = Path('test-output/fps-max/20260909-211851/index.json')
rows = json.loads(source.read_text())
assert len(rows) == 12 and all(row['exit_code'] == 0 for row in rows)
fig, axes = plt.subplots(1, 2, figsize=(9, 4.5), constrained_layout=True)
for ax, start, title, labels in [
    (axes[0], 0, 'VGA · 64 KiB ring', ['640 MHz VCO', '400 MHz VCO']),
    (axes[1], 6, 'QVGA · 32 KiB ring', ['87.5/35 MHz', '100/25 MHz']),
]:
    for pair in range(3):
        sample = rows[start + pair * 2:start + pair * 2 + 2]
        fps = [row['tracking']['0']['window_fps'] for row in sample]
        ax.plot([0, 1], fps, marker='o', label=f'Pair {pair + 1}', linewidth=1.8)
    ax.set_xticks([0, 1], labels)
    ax.set_xlim(-0.2, 1.2)
    ax.set_ylim(0, 36)
    ax.set_title(title)
    ax.set_ylabel('Distinct tracking observations / second')
    ax.grid(axis='y', alpha=0.25)
    ax.spines[['top', 'right']].set_visible(False)
axes[0].legend(frameon=False, loc='upper left')
fig.suptitle('Node 0: three paired 60-second trials', fontsize=14)
fig.supxlabel('No optical target · firmware ad72ac138ab0af37 · all software gates passed', fontsize=9)
out = source.parent / 'paired-clock-results.png'
fig.savefig(out, dpi=180)
print(out.resolve())
