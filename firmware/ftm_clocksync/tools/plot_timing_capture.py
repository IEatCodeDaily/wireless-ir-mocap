"""Standalone scientific figure from observed GPIO edges, with all matched offsets."""
import csv,json,sys
from pathlib import Path
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

p=Path(sys.argv[1]).resolve(); edges={c:[] for c in range(4)}; prev={}
with (p/'digital.csv').open() as f:
    for row in csv.DictReader(f):
        for c in edges:
            v=int(row[f'Channel {c}'])
            if prev.get(c)==0 and v==1:edges[c].append(float(row['Time [s]']))
            prev[c]=v
fig,(ax,hist)=plt.subplots(2,1,figsize=(10,7),gridspec_kw={'height_ratios':[2,1]},layout='constrained')
records=[]
for c,color in zip([0,1,3],['#147d92','#d76b20','#7755aa']):
    ts=[];ds=[]
    for t in edges[c]:
        ref=min(edges[2],key=lambda r:abs(t-r));delta=(t-ref)*1e6
        if abs(delta)<250000:
            ts.append(ref);ds.append(delta);records.append((c,ref,delta))
    ax.plot(ts,ds,'.-',ms=4,lw=.7,color=color,label=f'Node {c} ({len(ds)} edges)')
    hist.hist(ds,bins=18,alpha=.4,color=color,label=f'Node {c}')
ax.axhline(0,color='#555',lw=.6);ax.grid(alpha=.2)
ax.set(xlabel='Analyzer time (s)',ylabel='Follower minus node 2 (us)')
ax.legend(loc='upper right',ncol=3)
hist.set(xlabel='Offset (us)',ylabel='Count');hist.grid(alpha=.2)
if (p.parent/'settings.json').exists():
    settings=json.loads((p.parent/'settings.json').read_text())
else:
    result=json.loads((p/'result.json').read_text())
    build=result.get('health_before',{}).get('0',{}).get('build_id')
    if not build and len(sys.argv)>2:build=sys.argv[2]
    if not build:raise RuntimeError('Need recorded firmware identity or explicit build ID argument')
    settings={'build':build}
fig.suptitle(f"{p.name} | {settings['build']} | 16 MS/s\nRelative GPIO timing; uncalibrated analyzer; no offset outliers removed",fontsize=11)
fig.savefig(p/'offsets.png',dpi=170);fig.savefig(p/'offsets.svg')
with (p/'offsets.csv').open('w',newline='') as f:
    w=csv.writer(f);w.writerow(['node','reference_time_s','offset_us']);w.writerows(records)
print(p/'offsets.png')
