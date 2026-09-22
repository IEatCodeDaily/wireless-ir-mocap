"""Plot verified repeated FPS per node without hiding cross-node differences."""
import argparse
import json
from pathlib import Path
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('summary', type=Path)
a = p.parse_args()
summary = json.loads(a.summary.read_text())
if not summary['complete_and_audited']:
    raise RuntimeError('Require all18 passing and audited trials')
fig, axes = plt.subplots(1, 3, figsize=(13, 5))
for ax, resolution in zip(axes, ['hd','sxga','fhd']):
    rows = [r for r in summary['rows'] if r['resolution'] == resolution]
    for r in rows:
        node = r['node']
        for policy, color in [(0, '#477b9e'), (1, '#008b77')]:
            key = 'baseline' if policy == 0 else 'candidate'
            position = node + (policy-.5)*.34
            values = [v[key+'_fps'] for v in r['pairs']]
            mean = r[key+'_mean_fps']
            ax.bar(position, mean, width=.31, color=color,
                   label=('560 MHz baseline' if policy == 0 else '360 MHz candidate') if node==0 else None)
            ax.scatter([position-.05,position,position+.05], values, color='black', s=12, zorder=3)
            ax.text(position, max(values)+.15, f'{mean:.2f}', ha='center', fontsize=8)
        ax.text(node, r['candidate_mean_fps']*1.12, f'{r["relative_percent"]:+.1f}%', ha='center', fontsize=9, color='#233142')
    ax.set_title(resolution.upper())
    ax.set_xticks([0,1,2], ['Node 0','Node 1','Node 2'])
    ax.set_ylim(0, max(r['candidate_mean_fps'] for r in rows)*1.3)
    ax.spines[['top','right']].set_visible(False)
    ax.grid(axis='y', alpha=.2)
    ax.set_axisbelow(True)
axes[0].set_ylabel('Valid tracking observations / second')
fig.legend(*axes[0].get_legend_handles_labels(), loc='lower center', bbox_to_anchor=(.5,.12), ncol=2, fontsize=9)
fig.suptitle('Three-node tracking: lower raw input clock', fontsize=15)
fig.text(.5,.025,'Three matched 60s pairs per node/resolution • dots are individual trials • native 8-bit detector unchanged\nSame 32 KiB DMA ring and shared Wi-Fi; no optical accuracy or independent timing claim.',ha='center',fontsize=9)
fig.tight_layout(rect=[0,.20,1,.93])
out = a.summary.with_name('shared-clock-pairs.png')
fig.savefig(out,dpi=160)
print(out.resolve())
