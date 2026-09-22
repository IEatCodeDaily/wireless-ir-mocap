"""Install the canonical image on identified online nodes and verify boot slots.

Run with --build-id matching the new ELF identity. Uses repaired OTA receivers.
Does not print authentication or change IDs, roles, or saved network settings.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time
from urllib.request import Request, urlopen
from urllib.parse import quote

ROOT=Path(__file__).resolve().parents[3]
BUILD=ROOT/'firmware/ftm_clocksync/build-perf'

def expected_gpios(build_dir):
    """Strobe/identify GPIOs from the build that is being flashed.

    These were hardcoded as 'gpio=41 identify_gpio=2', but the shipped config
    sets identify_gpio=48, so the assertion could never pass and every flash
    reported a false 'verification failed' while the image was in fact running.
    Read them from the build's own sdkconfig so the check tracks the firmware
    instead of drifting from it."""
    gpios={}
    header=Path(build_dir)/'config/sdkconfig.h'
    if header.exists():
        text=header.read_text(errors='replace')
        for key,name in (('CONFIG_FTMCS_STROBE_GPIO','strobe'),
                         ('CONFIG_FTMCS_IDENTIFY_RGB_GPIO','identify')):
            found=re.search(r'#define\s+'+key+r'\s+(\d+)',text)
            if found:gpios[name]=int(found.group(1))
    return gpios


def get(url, body=None):
    request=Request(url, data=None if body is None else json.dumps(body).encode(),
                    headers={'Content-Type':'application/json','x-mocap-studio':'1'})
    # Only readback/discovery and idempotent mode-OFF use this helper. The
    # firmware upload below is never retried automatically.
    for attempt in range(3):
        try:
            with urlopen(request,timeout=6) as response:
                text=response.read().decode()
                try: return json.loads(text)
                except json.JSONDecodeError: return text
        except Exception as error:
            if attempt==2: raise
            print(f'Read/control retry {attempt+1}: {url}: {error}',flush=True)
            time.sleep(1)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--build-id',required=True)
    parser.add_argument('--build-dir',type=Path,default=BUILD,help='Canonical build or archived bin/ELF pair for an explicit rollback')
    parser.add_argument('--nodes',nargs='+',type=int,default=[0,1,2,3])
    parser.add_argument('--upload-kib-per-second',type=int,choices=[8,16,24,48],default=24)
    args=parser.parse_args()
    build=args.build_dir.resolve()
    if hashlib.sha256((build/'ftm_clocksync.elf').read_bytes()).hexdigest()[:16]!=args.build_id:
        raise RuntimeError('Requested build ID does not match canonical ELF')
    image=build/'ftm_clocksync.bin'
    token=json.loads(re.search(r'^CONFIG_FTMCS_OTA_TOKEN=(.+)$',(BUILD.parent/'sdkconfig').read_text(),re.M)[1])
    out=ROOT/'test-output/ota-fleet'/str(time.time_ns());out.mkdir(parents=True)
    (out/'settings.json').write_text(json.dumps({'build_id':args.build_id,'nodes':args.nodes,
        'upload_kib_per_second':args.upload_kib_per_second,'image_bytes':image.stat().st_size},indent=2))
    nodes=get('http://127.0.0.1:3001/api/nodes/refresh',{})
    chosen=[]
    for node_id in args.nodes:
        matches=[n for n in nodes if n.get('node_id')==node_id and n.get('online')]
        if len(matches)!=1: raise RuntimeError(f'Node {node_id} not uniquely online; no uploads started')
        node=dict(matches[0])
        # Always drive control commands over the network transport. Discovery
        # may resolve a node to a COMxx port when it is attached by USB, but a
        # USB-OTG board exposes no serial console there, so /api/nodes/COMxx/
        # command returns 400 and the OTA reports a false verification failure.
        # The node is reachable by IP regardless of how it is cabled.
        if node.get('ip_address') and not str(node.get('port','')).startswith('net@'):
            node['port']='net@'+node['ip_address']
        chosen.append(node)
    def update(node):
        node_id=node['node_id'];ip=node['ip_address'];folder=out/f'node{node_id}';folder.mkdir()
        health_url=f'http://{ip}:8082/health'
        route='http://127.0.0.1:3001/api/nodes/'+quote(node['port'],safe='')+'/command'
        before=get(health_url)
        (folder/'before.json').write_text(json.dumps(before,indent=2))
        if before.get('node_id')!=node_id: raise RuntimeError('Health node ID mismatch')
        get(route,{'cmd':'mode off --nomesh'})
        print(f'Uploading node {node_id}',flush=True)
        with (folder/'response.json').open('wb') as response,(folder/'transport.log').open('wb') as log:
            result=subprocess.run(['curl.exe','--config','-','--http1.0','--fail-with-body','--silent','--show-error',
                '--connect-timeout','5','--max-time','180','--limit-rate',str(args.upload_kib_per_second)+'k','-H','Expect:',
                '-H','Content-Type: application/octet-stream','--data-binary','@'+str(image),f'http://{ip}:8082/ota'],
                input=('header = '+json.dumps('X-OTA-Token: '+token)+'\n').encode(),stdout=response,stderr=log,timeout=190)
        try: accepted=json.loads((folder/'response.json').read_text())
        except ValueError: accepted={}
        transport_uncertain=bool(result.returncode or not accepted.get('ok') or accepted.get('build_id')!=args.build_id)
        # A connection can reset after the image was committed. Never blindly
        # re-upload: establish exact running image and changed slot below.
        time.sleep(10)
        deadline=time.monotonic()+80
        readback_errors=[]
        readback_health=[]
        while True:
            try:
                after=get(health_url)
                readback_health.append(after)
                (folder/'readback-health.json').write_text(json.dumps(readback_health,indent=2))
                if after.get('build_id')!=args.build_id:raise RuntimeError('New image not running yet')
                status=get(route,{'cmd':'status'});mode=get(route,{'cmd':'mode'})
                break
            except Exception as error:
                readback_errors.append(str(error))
                (folder/'readback-retries.json').write_text(json.dumps(readback_errors,indent=2))
                if time.monotonic()>=deadline:raise
                time.sleep(2)
        gpios=expected_gpios(args.build_dir)
        pin_expect=('gpio=%d identify_gpio=%d'%(gpios['strobe'],gpios['identify'])
                    if {'strobe','identify'}<=set(gpios) else None)
        # One named check per condition: a single ANDed assertion reported
        # "verification failed" without saying which half was wrong, which is
        # how a stale pin literal masqueraded as a bad flash for months.
        checks={
            'node_id':(after.get('node_id'),node_id,after.get('node_id')==node_id),
            'build_id':(after.get('build_id'),args.build_id,
                        after.get('build_id')==args.build_id),
            'partition_changed':(after.get('partition'),'!= %s'%before.get('partition'),
                                 after.get('partition')!=before.get('partition')),
            'status_node_id':(status.strip()[:80],'node_id=%d'%node_id,
                              bool(re.search(r'node_id='+str(node_id)+r'\b',status))),
            'status_role':(status.strip()[:80],'role=%s'%node['role'],
                           f'role={node["role"]} ' in status),
        }
        if pin_expect:
            checks['pins']=(mode.strip()[:80],pin_expect,pin_expect in mode)
        failed={name:detail for name,detail in checks.items() if not detail[2]}
        (folder/'verification.json').write_text(json.dumps(
            {name:{'saw':saw,'expected':want,'ok':ok}
             for name,(saw,want,ok) in checks.items()},indent=2,default=str))
        if failed:
            summary='; '.join(f'{name}: saw {saw!r} expected {want!r}'
                              for name,(saw,want,_) in failed.items())
            raise RuntimeError(f'Node {node_id} verification failed -> {summary}')
        report=dict(node_id=node_id,before=before,after=after,status=status,mode=mode,
                    transport_uncertain=transport_uncertain,transport_returncode=result.returncode,
                    application_sha256=hashlib.sha256(image.read_bytes()).hexdigest())
        (folder/'verified.json').write_text(json.dumps(report,indent=2))
        pins=(f", strobe GPIO{gpios['strobe']}, identify GPIO{gpios['identify']}"
              if pin_expect else ", pins unverified (no sdkconfig.h in build dir)")
        print(f'VERIFIED node {node_id}: {args.build_id}{pins}',flush=True)
        return report
    errors=[]
    # Boards share one USB supply. Sequential flash/reboot avoids coincident
    # power and Wi-Fi peaks; a prior parallel round browned out node 2.
    with ThreadPoolExecutor(max_workers=1) as pool:
        futures=[pool.submit(update,node) for node in chosen]
        for future in futures:
            try: future.result()
            except Exception as error: errors.append(str(error));print('FAILED:',error,flush=True)
    print('Evidence:',out,flush=True)
    return bool(errors)


if __name__=='__main__': raise SystemExit(main())
