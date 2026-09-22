"""Validate each clock/ring profile before allowing its throughput trial."""
import json,subprocess,sys
from pathlib import Path
from datetime import datetime
root=Path('test-output/fps-max')/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-clock-patterns');root.mkdir(parents=True)
rows=[]
configs=[('vga',64,v,0) for v in (640,400,480,560,600)]+[('qvga',r,0,d) for r in (32,64) for d in (0,5,6,7,8)]
print(root,flush=True)
for number,(res,ring,vco,divisor) in enumerate(configs):
 argv=[sys.executable,'firmware/ftm_clocksync/tools/check_raw_sensor_matrix.py','--nodes','0','--resolutions',res,'--raw-dma','off','--perf','on','--raw-ring',str(ring),'--raw-vco',str(vco),'--qvga-div',str(divisor)]
 run=subprocess.run(argv,capture_output=True,text=True,encoding='utf-8')
 (root/f'{number:02d}.stdout.txt').write_text(run.stdout,encoding='utf-8');(root/f'{number:02d}.stderr.txt').write_text(run.stderr,encoding='utf-8')
 paths=[l[7:] for l in run.stdout.splitlines() if l.startswith('RESULT ')]
 report=json.loads((Path(paths[-1])/'result.json').read_text()) if paths else {}
 samples=report.get('rows',[])
 healthy=bool(samples) and all(not r.get('error') and r.get('before',{}).get('build_id')=='ad72ac138ab0af37' for r in samples)
 item=dict(resolution=res,ring_kib=ring,raw_vco=vco,qvga_div=divisor,passed=run.returncode==0 and healthy,healthy=healthy,evidence=paths)
 rows.append(item);(root/'index.json').write_text(json.dumps(rows,indent=2));print(item,flush=True)
 if not healthy:raise SystemExit('Health/control/build failure: stop clock search')
base=json.loads(Path('experiments/autoresearch/ring-sustain-and-large.json').read_text())[0]
plan=[]
def trial(item):
 r=base.copy()
 for option,value in [('--resolution',item['resolution']),('--raw-ring',item['ring_kib']),('--raw-vco',item['raw_vco']),('--qvga-div',item['qvga_div']),('--expected-raw-chunk',15360)]:r[r.index(option)+1]=str(value)
 return r
for resolution,ring in [('vga',64),('qvga',32),('qvga',64)]:
 group=[item for item in rows if item['passed'] and item['resolution']==resolution and item['ring_kib']==ring]
 baseline=next((item for item in group if (item['raw_vco']==640 if resolution=='vga' else item['qvga_div']==0)),None)
 if not baseline:continue
 plan.extend(trial(item) for item in group)
 if group[-1]!=baseline:plan.append(trial(baseline))
Path('experiments/autoresearch/validated-clock-plan.json').write_text(json.dumps(plan,indent=2)+'\n')
