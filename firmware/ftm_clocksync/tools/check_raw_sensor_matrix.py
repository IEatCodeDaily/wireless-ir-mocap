"""Validate native raw sensor bars at each resolution without exporting large frames.

The node owns capture exclusively and returns bounded band/column measurements.
Pattern failures are recorded across resolutions; any health/control failure stops.
"""
import argparse
from datetime import datetime
import json
from pathlib import Path
import time
from urllib.parse import quote
from urllib.request import Request, urlopen
from urllib.error import HTTPError
from pipeline_frame_metrics import health_regressions
from run_timing_methods import screenshot
from audit_fps_profiles import audit_raw_chunk, parse_profile_fields
import re


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--nodes',type=int,nargs='+',default=[2])
    parser.add_argument('--resolutions',nargs='+',choices=['qvga','vga','hd','sxga','fhd'],default=['qvga','vga','hd','sxga','fhd'])
    parser.add_argument('--raw-dma',choices=['on','off'],default='off')
    parser.add_argument('--raw-chunk',type=int,choices=[0,3840,7680])
    parser.add_argument('--raw-ring',type=int,choices=[0,32,48,64])
    parser.add_argument('--perf',choices=['on','off'],default='on')
    parser.add_argument('--raw-vco',type=int,default=0)
    parser.add_argument('--qvga-div',type=int,default=0)
    args=parser.parse_args()
    if args.raw_chunk and (args.resolutions!=['qvga'] or args.raw_dma!='off'):
        parser.error('Nonzero raw chunk requires QVGA only and copy DMA')
    def api(route,body=None):
        request=Request('http://127.0.0.1:3001/api/'+route,data=None if body is None else json.dumps(body).encode(),headers={'Content-Type':'application/json','x-mocap-studio':'1'})
        try:response=urlopen(request,timeout=45)
        except HTTPError as error:
            body=error.read().decode()
            if error.code==400 and 'raw pattern selftest: FAILED' in body:return body
            raise RuntimeError(f'HTTP {error.code}: {body}') from error
        with response:
            raw=response.read().decode()
            try:return json.loads(raw)
            except ValueError:return raw
    def health(node):
        started=time.monotonic()
        with urlopen(f'http://{node["ip_address"]}:8082/health',timeout=5) as response:value=json.load(response)
        value.update(request_start_monotonic=started,request_end_monotonic=time.monotonic())
        return value
    nodes=[n for n in api('nodes/refresh',{}) if n.get('online') and n.get('node_id') in args.nodes]
    if sorted(n['node_id'] for n in nodes)!=sorted(args.nodes):raise RuntimeError('Every requested node must be uniquely online')
    root=Path('test-output/pipeline')/(datetime.now().strftime('%Y%m%d-%H%M%S')+'-raw-pattern-matrix');root.mkdir(parents=True)
    report={'settings':vars(args),'rows':[]}
    screenshot(root.resolve(),'logic-raw-pattern-before')
    failed=False
    try:
        for node in nodes:
            route='nodes/'+quote(node['port'],safe='')+'/command'
            def command(cmd):return api(route,{'cmd':cmd})
            for resolution in args.resolutions:
                row={'node':node['node_id'],'resolution':resolution};report['rows'].append(row)
                try:
                    row['before']=health(node)
                    row['stop']=command('mode off --nomesh')
                    row['settings']=[]
                    commands=[f'cam perf {args.perf}',f'cam rawdma {args.raw_dma}',f'cam rawclock {args.raw_vco}',f'cam qdiv {args.qvga_div}']
                    if args.raw_ring is not None:commands.append(f'cam rawring {args.raw_ring}')
                    if args.raw_chunk is not None:commands.append(f'cam rawchunk {args.raw_chunk}')
                    for cmd in commands:
                        reply=command(cmd);row['settings'].append(reply)
                        if ': OK' not in reply:raise RuntimeError(reply)
                    row['result']=command('cam framecheck '+resolution)
                    if args.raw_chunk is not None:
                        profiles=re.findall(r'camera profile: ([^\r\n]+)',row['result'])
                        if len(profiles)!=1:raise RuntimeError('Expected one raw-pattern profile')
                        fields=parse_profile_fields(profiles[0])
                        chunk_errors=audit_raw_chunk(dict(vars(args),mode='tracking',resolution=resolution),fields)
                        if chunk_errors:raise RuntimeError(str(chunk_errors))
                    row['after']=health(node)
                    errors=health_regressions(row['before'],row['after'])
                    if errors:raise RuntimeError(str(errors))
                    row['passed']='raw pattern selftest: PASS' in row['result']
                    failed=failed or not row['passed']
                    print(json.dumps({'node':node['node_id'],'resolution':resolution,'passed':row['passed'],'result':row['result']}),flush=True)
                except Exception as error:
                    row['error']=str(error);failed=True
                    try:
                        row['failure_health']=health(node)
                        row['failure_health_regressions']=health_regressions(row.get('before',{}),row['failure_health'])
                    except Exception as diagnostic_error:row['failure_health_error']=str(diagnostic_error)
                    try:row['failure_stop']=command('mode off --nomesh')
                    except Exception as cleanup_error:row['failure_stop_error']=str(cleanup_error)
                    raise
                finally:(root/'result.json').write_text(json.dumps(report,indent=2))
    finally:
        screenshot(root.resolve(),'logic-raw-pattern-after')
        print('RESULT',root.resolve(),flush=True)
    return int(failed)


if __name__=='__main__':raise SystemExit(main())
