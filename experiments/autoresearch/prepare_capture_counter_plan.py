"""Prepare node0 diagnostic overhead controls and capture-stage measurements."""
import argparse,json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id',required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args()
source=json.loads(Path('experiments/autoresearch/validated-three-node-quality-plan.json').read_text())
plan=[]
profiles=[('tracking','qvga','off'),('tracking','qvga','on'),
          ('tracking','vga','off'),('tracking','vga','on'),
          ('tracking','hd','on'),('tracking','sxga','on'),('tracking','fhd','on'),
          ('preview','qvga','on'),('preview','vga','on'),('preview','hd','on')]
for mode,res,diag in profiles:
    trial=next(t.copy() for t in source if t[t.index('--mode')+1]==mode
        and t[t.index('--resolution')+1]==res and (mode!='tracking' or t[t.index('--raw-ring')+1]=='0')
        and (mode!='preview' or t[t.index('--jpeg-quality')+1]=='20'))
    i=trial.index('--nodes'); trial[i+1:i+4]=['0']
    trial[trial.index('--expected-build-id')+1]=a.build_id
    trial[trial.index('--seconds')+1]='30'
    trial+=['--udp-pacer','0','--udp-retries','4','--udp-backoff','128',
            '--capture-diagnostics',diag,'--diagnostic-nodes','0']
    plan.append(trial)
a.output.write_text(json.dumps(plan,indent=2)+'\n')
