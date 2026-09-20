"""Check sensor-generated bars through UDP; restores pattern off and stops capture."""
import argparse,json,struct,time
from pathlib import Path
from datetime import datetime
from urllib.request import Request,urlopen
from urllib.error import HTTPError
from urllib.parse import quote
from io import BytesIO
from PIL import Image,ImageStat
from run_timing_methods import screenshot
from pipeline_frame_metrics import RESOLUTIONS,validate_frame,health_regressions
p=argparse.ArgumentParser();p.add_argument('--node',type=int,default=1);p.add_argument('--gray',action='store_true')
p.add_argument('--raw-dma',choices=['on','off'])
p.add_argument('--jpeg-quality',type=int,choices=range(64),default=20)
p.add_argument('--expected-build-id')
p.add_argument('--radio-power',type=int,choices=[44,52,60,72,80])
p.add_argument('--resolution',choices=RESOLUTIONS,default='qvga');a=p.parse_args()
if a.gray and a.resolution!='qvga':p.error('Raw UDP calibration supports QVGA only')
root=Path('test-output/pipeline')/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-sensor-pattern');root.mkdir(parents=True)

def open_checked(request,timeout):
 try:return urlopen(request,timeout=timeout)
 except HTTPError as error:
  body=error.read().decode(errors='replace')
  raise RuntimeError(f'HTTP {error.code}: {body}') from error
def api(route,body=None):
 req=Request('http://127.0.0.1:3001/api/'+route,data=None if body is None else json.dumps(body).encode(),headers={'Content-Type':'application/json','x-mocap-studio':'1'})
 with open_checked(req,timeout=35) as r:
  raw=r.read()
  try:return json.loads(raw)
  except ValueError:return raw.decode()
nodes=api('nodes/refresh',{});node=next(n for n in nodes if n.get('node_id')==a.node and n.get('online'));route='nodes/'+quote(node['port'],safe='')
def cmd(text):return api(route+'/command',{'cmd':text})
report={'node':node,'gray':a.gray,'resolution':a.resolution,'jpeg_quality':a.jpeg_quality,'evaluator_version':2,'frame_identities':[]};session=None
cursor='';last_identity=None;last_capture=None
def health():
 started=time.monotonic()
 with urlopen(f'http://{node["ip_address"]}:8082/health',timeout=5) as response:snapshot=json.load(response)
 snapshot.update(request_start_monotonic=started,request_end_monotonic=time.monotonic())
 return snapshot
try:
 report['health_before']=health()
 if a.expected_build_id and report['health_before'].get('build_id')!=a.expected_build_id:raise RuntimeError('Unexpected firmware build')
 api('camera/stop',{})
 if a.radio_power is not None:
  report['mode_off']=cmd('mode off --nomesh')
  report['radio_power_command']=cmd('cam radiopower '+str(a.radio_power))
  if ': OK' not in report['radio_power_command']:raise RuntimeError(report['radio_power_command'])
 if a.raw_dma is not None:
  report['mode_off']=cmd('mode off --nomesh')
  report['raw_dma_command']=cmd('cam rawdma '+a.raw_dma)
  if ': OK' not in report['raw_dma_command']:raise RuntimeError(report['raw_dma_command'])
 session=api('camera/configure',dict(target_node_ids=[a.node],prefer_jpeg=not a.gray,resolution=a.resolution,transport='udp',synchronized=False,capture_fps=0,jpeg_quality=a.jpeg_quality))['session']
 def frame():
  global cursor,last_identity,last_capture
  with open_checked('http://127.0.0.1:3001/api/'+route+'/frame?session='+str(session)+cursor,timeout=30) as response:
   raw=response.read();generation=response.headers.get('x-ftmcs-source-generation');sequence=response.headers.get('x-ftmcs-source-sequence')
  validate_frame(raw,a.resolution,a.gray)
  if generation is None or sequence is None:raise RuntimeError('Frame identity unavailable')
  identity=(generation,int(sequence));capture=int.from_bytes(raw[17:25],'little')
  if last_identity is not None and (identity==last_identity or generation!=last_identity[0] or capture<=last_capture):raise RuntimeError('Repeated/restarted/nonmonotonic pattern frame')
  last_identity=identity;last_capture=capture
  cursor='&after_source_generation='+generation+'&after_sequence='+sequence
  report['frame_identities'].append({'generation':generation,'sequence':int(sequence),'capture_us':capture})
  return raw
 frame() # Initialize the controlled sender before changing a volatile register.
 report['camera_stats']=cmd('cam stats')
 if a.radio_power is not None and ('txpower_quarter_dbm='+str(a.radio_power)+' ') not in report['camera_stats']:raise RuntimeError('Requested radio power not active')
 if a.raw_dma is not None and ('direct_dma='+('1' if a.gray and a.raw_dma=='on' else '0')) not in report['camera_stats']:raise RuntimeError('Requested DMA mode not active')
 for label,enabled in [('pattern',True),('optical',False)]:
  report[label+'_command']=cmd('cam pattern '+('on' if enabled else 'off'))
  if ': OK' not in report[label+'_command']:raise RuntimeError(report[label+'_command'])
  # Drain distinct frames, not repeated reads of the latest cached image.
  for _ in range(12): raw=frame()
  validate_frame(raw,a.resolution,a.gray)
  (root/(label+'.bin')).write_bytes(raw);w,h=struct.unpack_from('<II',raw,1)
  im=Image.frombytes('L',(w,h),raw[25:]) if a.gray else Image.open(BytesIO(raw[25:]));im.load();im.save(root/(label+'.png'))
  gray=im.convert('L');report[label]={'size':im.size,'extrema':gray.getextrema(),'std':ImageStat.Stat(gray).stddev,'column_means':[ImageStat.Stat(gray.crop((i*w//8,0,(i+1)*w//8,h))).mean[0] for i in range(8)],'band_column_means':[[ImageStat.Stat(gray.crop((i*w//8,b*h//4,(i+1)*w//8,(b+1)*h//4))).mean[0] for i in range(8)] for b in range(4)]}
 screenshot(root,'logic-pattern-check')
except Exception as error:
 report['error']=str(error)
 raise
finally:
 try:report['pattern_off']=cmd('cam pattern off')
 except Exception as e:report['pattern_off_error']=str(e)
 try:report['stop']=api('camera/stop',{})
 except Exception as e:report['stop_error']=str(e)
 failures=[]
 try:
  report['health_after']=health()
  failures.extend(health_regressions(report.get('health_before',{}),report['health_after']))
 except Exception as error:failures.append('Health readback failed: '+str(error))
 pattern=report.get('pattern',{})
 if pattern.get('size')!=RESOLUTIONS[a.resolution] or not pattern.get('std') or pattern['std'][0]<20:failures.append('Sensor pattern lacks expected geometry/contrast')
 bands=pattern.get('band_column_means',[])
 if len(bands)!=4 or any(max(band)-min(band)<80 for band in bands):failures.append('Sensor bars do not span every vertical quarter')
 if bands and max(max(b[i] for b in bands)-min(b[i] for b in bands) for i in range(8))>30:failures.append('Sensor bars differ across vertical quarters; possible partial/stale frame')
 if report.get('pattern_off_error') or report.get('stop_error'):failures.append('Cleanup failed')
 report['validation_errors']=failures
 (root/'result.json').write_text(json.dumps(report,indent=2));print('RESULT',root.resolve(),flush=True);print(json.dumps(report),flush=True)

raise SystemExit(1 if report.get("validation_errors") else 0)
