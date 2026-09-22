"""Plot the matched shared-node tracking controls and candidates."""
import argparse
import json
from pathlib import Path
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('index', type=Path)
args = parser.parse_args()
trials = json.loads(args.index.read_text())
for trial in trials[:4]:
    if trial.get('exit_code') or trial.get('error') or trial.get('validation_errors'):
        raise SystemExit('Cannot plot a rejected trial as a valid comparison')
fig, axes = plt.subplots(1, 2, figsize=(11, 4.8), layout='constrained')
for ax, resolution, pair in zip(axes, ['QVGA', 'VGA'], [(0, 1), (2, 3)]):
    for j, (index, label, color) in enumerate(zip(pair, ['Control', 'Optimized'], ['#8a9bae', '#167d8d'])):
        values = [trials[index]['tracking'][str(node)]['window_fps'] for node in range(3)]
        bars = ax.bar([node + (j - .5) * .36 for node in range(3)], values, width=.34, label=label, color=color)
        ax.bar_label(bars, fmt='%.2f', fontsize=10, padding=3)
    ax.set_xticks(range(3), ['Node 0', 'Node 1', 'Node 2'])
    ax.set_title(resolution)
    ax.set_ylabel('Valid tracking observations / second')
    ax.set_ylim(0, 42)
    ax.grid(axis='y', alpha=.2)
    ax.set_axisbelow(True)
    ax.spines[['top', 'right']].set_visible(False)
    ax.legend(frameon=False)
fig.suptitle('Three nodes active: matched 60-second tracking runs', fontsize=15)
fig.supxlabel('Firmware 442f · radio 13 dBm · current scene · no optical or external timing qualification', fontsize=9)
output = args.index.with_name('shared-tracking-comparison.png')
fig.savefig(output, dpi=160)
print(output)
