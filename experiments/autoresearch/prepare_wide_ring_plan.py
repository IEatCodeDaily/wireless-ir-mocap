"""Prepare wide-resolution internal DMA-ring comparisons using existing firmware knobs."""
import argparse,json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id',required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args()
source=json.loads(Path('experiments/autoresearch/capture-counter-plan.json').read_text())
plan=[]
for res in ['hd','sxga','fhd']:
    template=next(t for t in source if t[t.index('--mode')+1]=='tracking' and t[t.index('--resolution')+1]==res)
    for ring in [32,48,64,32]:
        trial=template.copy()
        trial[trial.index('--expected-build-id')+1]=a.build_id
        trial[trial.index('--raw-ring')+1]=str(ring)
        plan.append(trial)
a.output.write_text(json.dumps(plan,indent=2)+'\n')
