"""Sequential node0 image-integrity preflight for the internal DMA ring trial."""
import json,subprocess,sys
from pathlib import Path
from datetime import datetime
root=Path('test-output/fps-max')/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-ring-patterns');root.mkdir(parents=True)
rows=[]
print(root,flush=True)
for ring in (32,48,64):
 run=subprocess.run([sys.executable,'firmware/ftm_clocksync/tools/check_raw_sensor_matrix.py','--nodes','0','--resolutions','qvga','vga','hd','--raw-dma','off','--perf','on','--raw-ring',str(ring)],capture_output=True,text=True,encoding='utf-8')
 (root/f'{ring}.stdout.txt').write_text(run.stdout,encoding='utf-8');(root/f'{ring}.stderr.txt').write_text(run.stderr,encoding='utf-8')
 rows.append({'ring_kib':ring,'exit_code':run.returncode,'result':[l[7:] for l in run.stdout.splitlines() if l.startswith('RESULT ')]})
 (root/'index.json').write_text(json.dumps(rows,indent=2));print(rows[-1],flush=True)
 if run.returncode:raise SystemExit(run.returncode)
