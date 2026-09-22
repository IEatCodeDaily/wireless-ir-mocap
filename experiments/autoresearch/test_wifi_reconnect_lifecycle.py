"""Exact Wi-Fi callback/responder lifecycle with host event and API fault injection."""
import hashlib,json,re,subprocess
from pathlib import Path
from test_wifi_startup_readiness import PREFIX
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'test-output/network-service-lifecycle/reconnect'
TESTS=r"""
#define CHECK(x) do{if(!(x)){fprintf(stderr,"%d: %s\n",__LINE__,#x);return 1;}}while(0)
static void connected(int channel) {
 wifi_event_sta_connected_t e={0};e.channel=channel;e.bssid[0]=2;
 on_event(NULL,WIFI_EVENT,WIFI_EVENT_STA_CONNECTED,&e);
}
static void got_ip(void) {
 ip_event_got_ip_t e={0};e.esp_netif=s_sta_netif;e.ip_info.ip.addr=123;
 on_event(NULL,IP_EVENT,IP_EVENT_STA_GOT_IP,&e);
}
static void disconnected(void) { wifi_event_sta_disconnected_t e={0};on_event(NULL,WIFI_EVENT,WIFI_EVENT_STA_DISCONNECTED,&e); }
int main(int argc,char **argv) {
 role=1;associated=0;fail_at=0;CHECK(!wifi_start());CHECK(wifi_startup_ready());CHECK(netifs==2);
 CHECK(!wifi_reconcile_responder());connected(6);CHECK(!wifi_responder_ready());
 int f=atoi(argv[1]);int initial=steps;fail_at=f?steps+f:0;
 bool reconciled=wifi_reconcile_responder();CHECK(reconciled==(f==0));CHECK(wifi_startup_ready());
 if(f){CHECK(!wifi_responder_ready());fail_at=0;CHECK(wifi_reconcile_responder());}
 uint8_t bssid[6],channel=0;CHECK(wifi_get_responder_info(bssid,&channel)&&channel==6);
 int completed=steps;CHECK(wifi_reconcile_responder());CHECK(steps==completed&&netifs==2);
 got_ip();wifi_connectivity_t first=wifi_get_connectivity();CHECK(first.ip_ready&&first.associated);
 got_ip();CHECK(wifi_get_connectivity().generation==first.generation);
 on_event(NULL,IP_EVENT,IP_EVENT_STA_LOST_IP,NULL);CHECK(!wifi_get_connectivity().ip_ready);CHECK(wifi_get_connectivity().generation!=first.generation);
 got_ip();disconnected();CHECK(!wifi_get_connectivity().ip_ready&&!wifi_responder_ready());CHECK(!wifi_get_responder_info(bssid,&channel));
 connected(11);CHECK(!wifi_responder_ready());CHECK(wifi_reconcile_responder());CHECK(netifs==2);CHECK(wifi_get_responder_info(bssid,&channel)&&channel==11);
 /* Association changes during AP writes must not publish old-generation readiness. */
 disconnected();connected(6);race_disconnect=1;CHECK(!wifi_reconcile_responder());CHECK(!wifi_responder_ready());
 connected(11);CHECK(wifi_reconcile_responder());CHECK(netifs==2);CHECK(wifi_get_responder_info(bssid,&channel)&&channel==11);
 printf("{\"passed\":true,\"responder_failure_step\":%d,\"netifs\":%d}\n",f,netifs);return 0;
}
"""
def main():
 if not __debug__:raise RuntimeError('Run without -O')
 OUT.mkdir(parents=True,exist_ok=True);base=ROOT/'firmware/ftm_clocksync/main';path=base/'wifi_setup.c';source=re.sub(r'^#include[^\n]*\n','',path.read_text(),flags=re.M)
 header=(base/'wifi_setup.h').read_text();a=header.index('typedef struct {');b=header.index('} wifi_connectivity_t;',a)+len('} wifi_connectivity_t;')
 prefix=PREFIX
 old='static int esp_wifi_set_config(int i,const wifi_config_t *c) { return step(i==WIFI_IF_STA?"sta_config":"ap_config"); }'
 new='static int race_disconnect;\nstatic void on_event(void*,esp_event_base_t,int32_t,void*);\nstatic int esp_wifi_set_config(int i,const wifi_config_t *c) { int e=step(i==WIFI_IF_STA?"sta_config":"ap_config");if(i==WIFI_IF_AP&&race_disconnect){race_disconnect=0;wifi_event_sta_disconnected_t d={0};on_event(NULL,WIFI_EVENT,WIFI_EVENT_STA_DISCONNECTED,&d);}return e; }'
 if old not in prefix:raise RuntimeError('WiFi stub changed; update explicit fault injector')
 prefix=prefix.replace(old,new)
 (OUT/'reconnect.c').write_text(prefix+header[a:b]+'\n'+source+TESTS)
 vcvars=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat'
 (OUT/'build.cmd').write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /std:c17 /DNDEBUG "{OUT/"reconnect.c"}" /Fo"{OUT/"reconnect.obj"}" /Fe"{OUT/"reconnect.exe"}"\n')
 r=subprocess.run(['cmd','/c',str(OUT/'build.cmd')],cwd=OUT,capture_output=True,text=True);(OUT/'build.log').write_text(r.stdout+r.stderr)
 if r.returncode:raise RuntimeError(r.stdout+r.stderr)
 rows=[]
 for fail in range(5):
  r=subprocess.run([str(OUT/'reconnect.exe'),str(fail)],capture_output=True,text=True,timeout=5);(OUT/f'run-{fail}.log').write_text(r.stdout+r.stderr)
  if r.returncode:raise RuntimeError(r.stdout+r.stderr)
  rows.append(json.loads(r.stdout))
 result=dict(passed=True,rows=rows,source_sha256=hashlib.sha256(path.read_bytes()).hexdigest(),limitations='Exact callback/AP code with single-thread mocks; injected event during AP writes, not true parallel race coverage.')
 (OUT/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
if __name__=='__main__':main()
