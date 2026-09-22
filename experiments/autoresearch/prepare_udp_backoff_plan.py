"""Create a canary backoff-cap exploration without contacting hardware."""
import argparse,json
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--build-id',required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args()
source=json.loads(Path('experiments/autoresearch/udp-policy-plan.json').read_text())
plan=[]
for template in source[:2]:
    trial=template.copy()
    trial[trial.index('--expected-build-id')+1]=a.build_id
    trial+=['--udp-backoff','128']
    plan.append(trial)
for retries,cap in [(4,128),(8,4),(4,128),(8,8),(8,16),(8,128),(4,128)]:
    trial=source[2].copy()
    trial[trial.index('--expected-build-map')+1]=json.dumps({'0':a.build_id,'1':'442f804bd19eb0fb','2':'442f804bd19eb0fb'})
    trial[trial.index('--udp-retries')+1]=str(retries)
    trial+=['--udp-backoff',str(cap)]
    plan.append(trial)
a.output.write_text(json.dumps(plan,indent=2)+'\n')
