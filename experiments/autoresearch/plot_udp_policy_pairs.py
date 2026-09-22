"""Plot all paired UDP trials, preserving node differences and loss accounting."""
import argparse
import json
from pathlib import Path
import statistics
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('index',type=Path)
a=p.parse_args()
trials=json.loads(a.index.read_text())
if len(trials)!=6 or any(t.get('exit_code') or t.get('error') or t.get('validation_errors') for t in trials):
    raise RuntimeError('Plot requires all six passing paired trials')
fig,axes=plt.subplots(1,2,figsize=(12,5))
colors=['#476c9b','#00876c']
for policy,kind in [(0,'baseline'),(1,'candidate')]:
    group=trials[policy::2]
    argv=group[0]['arguments']
    retries=argv[argv.index('--udp-retries')+1]
    cap=argv[argv.index('--udp-backoff')+1] if '--udp-backoff' in argv else '128'
    label=f'{retries} retries, cap {cap} ms: {kind}'
    for node in range(3):
        vals=[t['preview'][str(node)]['unique_fps'] for t in group]
        pos=node+(policy-.5)*.34
        axes[0].bar(pos,statistics.mean(vals),width=.31,color=colors[policy],label=label if node==0 else None)
        axes[0].scatter([pos-.05,pos,pos+.05],vals,color='black',s=13,zorder=3)
        errors=sum(t['preview_transmitter_session'][str(node)]['send_errors'] for t in group)
        axes[1].bar(pos,errors,width=.31,color=colors[policy])
        axes[1].text(pos,errors+max(3,errors*.025),str(errors),ha='center',fontsize=9)
for ax in axes:
    ax.set_xticks(range(3),['Node 0','Node 1','Node 2'])
    ax.spines[['top','right']].set_visible(False)
    ax.grid(axis='y',alpha=.2)
    ax.set_axisbelow(True)
axes[0].set_ylabel('Distinct decoded frames / second')
axes[0].set_title('Delivered HD preview; dots are individual 60s trials')
axes[0].set_ylim(0,22)
axes[0].legend(loc='upper left',fontsize=9)
axes[1].set_title('Local send failures; sum of three sessions')
axes[1].set_ylabel('Unrecovered send failures')
axes[1].margins(y=.18)
fig.suptitle('UDP retry comparison — only node 0 changes policy',fontsize=15)
fig.text(.5,.025,'HD / JPEG quality 20 • three nodes share Wi-Fi • 1 MB/s, burst 4, radio 52 • session errors include warmup\nPassing image/health gates does not establish optical accuracy or external timing.',ha='center',fontsize=9)
fig.tight_layout(rect=(0,.09,1,.94))
out=a.index.with_name('retry-pairs.png')
fig.savefig(out,dpi=170)
print(out)
