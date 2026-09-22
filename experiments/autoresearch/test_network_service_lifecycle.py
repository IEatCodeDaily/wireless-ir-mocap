"""Native tests of production supervisor/policy with fault-injected service APIs.
No hardware imports; execute only after measurement ownership is released.
"""
import hashlib,json,re,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'test-output/network-service-lifecycle/native'
PREFIX=r"""
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
typedef void *TaskHandle_t;
typedef int atomic_int;
#define pdPASS 1
#define FTMCS_CONTROL_CORE 0
#define ESP_LOGE(...) ((void)0)
static int64_t fake_time, startup_delay;
static atomic_int s_ftm_state;
static bool synchronous_workers, disconnect_on_http;
static wifi_connectivity_t connection;
static bool stack_ready=true,identity_ready=true,responder=true;
static int calls[8],fails[8],cmd_state,beacon_state,marks,mark_fail;
static bool success(int i) { calls[i]++;if(fails[i]){fails[i]--;return false;}return true; }
static wifi_connectivity_t wifi_get_connectivity(void) { return connection; }
static int64_t esp_timer_get_time(void) { return fake_time; }
static bool wifi_startup_ready(void) { return stack_ready; }
static bool node_config_identity_ready(void) { return identity_ready; }
static bool wifi_responder_ready(void) { return responder; }
static bool wifi_reconcile_responder(void) { return responder; }
static bool lan_cmd_init(void) { return success(0); }
static bool lan_coord_start(void) { return success(1); }
static bool ftm_sync_init(void) { return success(2); }
static void ftm_sync_loop(void) {}
static int xTaskCreatePinnedToCore(void(*f)(void*),const char*n,int stack,void*a,int priority,void **t,int core) { if(!success(3))return 0;if(t)*t=(void*)1;if(synchronous_workers)s_ftm_state=SERVICE_READY;return pdPASS; }
static void vTaskDelete(void *t) {}
static service_state_t cmd_server_state(void) { return cmd_state; }
static service_state_t discovery_beacon_state(void) { return beacon_state; }
static bool cmd_server_start(void) { if(!success(4))return false;cmd_state=synchronous_workers?SERVICE_READY:SERVICE_STARTING;return true; }
static bool ota_server_start(void) { fake_time+=startup_delay;if(disconnect_on_http){connection.associated=connection.ip_ready=false;connection.generation++;}return success(5); }
static bool discovery_beacon_start(void) { if(!success(6))return false;beacon_state=synchronous_workers?SERVICE_READY:SERVICE_STARTING;return true; }
static bool ota_try_mark_running_app_valid(void) { marks++;if(mark_fail){mark_fail--;return false;}return true; }
"""
TESTS=r"""
static int cases;
#define CHECK(x) do { if(!(x)){fprintf(stderr,"line %d: %s\n",__LINE__,#x);return 1;} } while(0)
static void reset(void) {
 memset(&s_policy,0,sizeof(s_policy));s_lan_commands_ready=s_lan_ready=s_ftm_ready=s_http_ready=false;s_ftm_state=SERVICE_STOPPED;
 memset(calls,0,sizeof(calls));memset(fails,0,sizeof(fails));cmd_state=beacon_state=0;marks=mark_fail=0;
 fake_time=startup_delay=0;synchronous_workers=disconnect_on_http=false;stack_ready=identity_ready=responder=true;memset(&connection,0,sizeof(connection));connection.generation=1;
}
static void tick(int second) { fake_time=(int64_t)second*1000000;network_services_poll(); }
static void ip(void) { connection.associated=connection.ip_ready=true;connection.generation++; }
static void workers_ready(void) { cmd_state=beacon_state=SERVICE_READY;s_ftm_state=SERVICE_READY; }
int main(void) {
 reset();tick(0);tick(30);for(int i=0;i<7;i++)CHECK(calls[i]==0);CHECK(marks==0);
 ip();tick(31);CHECK(cmd_state==SERVICE_STARTING&&beacon_state==SERVICE_STARTING);CHECK(marks==0);
 workers_ready();tick(32);tick(46);CHECK(!marks);tick(47);CHECK(marks==1);tick(80);CHECK(marks==1);
 for(int i=0;i<7;i++)CHECK(calls[i]==1);cases++;
 /* Each synchronous/task-creation failure retries only its missing service. */
 for(int f=0;f<7;f++) {
  reset();ip();fails[f]=1;tick(0);CHECK(marks==0);tick(1);workers_ready();tick(2);tick(17);CHECK(marks==1);
  CHECK(calls[f]==2);for(int i=0;i<7;i++)if(i!=f)CHECK(calls[i]==1);cases++;
 }
 /* Workers can fail socket/bind/VFS after creation; STARTING is not ready. */
 for(int worker=0;worker<2;worker++) {
  reset();ip();tick(0);tick(20);CHECK(marks==0);CHECK(calls[worker?6:4]==1);
  if(worker)beacon_state=SERVICE_STOPPED;else cmd_state=SERVICE_STOPPED;
  tick(21);CHECK(calls[worker?6:4]==2);workers_ready();tick(22);tick(37);CHECK(marks==1);cases++;
 }
 reset();ip();tick(0);workers_ready();tick(1);
 connection.associated=connection.ip_ready=false;connection.generation++;tick(14);CHECK(!marks);
 ip();tick(15);tick(29);CHECK(!marks);tick(30);CHECK(marks==1);
 for(int i=0;i<7;i++)CHECK(calls[i]==1);cases++;
 /* Brief disconnected/reconnected interval between polls still resets window. */
 reset();ip();tick(0);workers_ready();tick(1);connection.generation+=2;tick(16);CHECK(!marks);tick(31);CHECK(marks==1);cases++;
 /* Duplicate GOT_IP has unchanged generation and must not recreate services. */
 reset();ip();tick(0);workers_ready();tick(1);tick(5);tick(16);CHECK(marks==1);for(int i=0;i<7;i++)CHECK(calls[i]==1);cases++;
 reset();ip();tick(0);workers_ready();tick(1);responder=false;tick(15);CHECK(!marks);responder=true;tick(16);tick(31);CHECK(marks==1);cases++;
 reset();ip();tick(0);workers_ready();tick(1);mark_fail=1;tick(16);CHECK(marks==1&&!s_policy.confirmed);tick(17);CHECK(marks==2&&s_policy.confirmed);tick(40);CHECK(marks==2);cases++;
 for(int bad=0;bad<2;bad++){reset();ip();if(bad)identity_ready=false;else stack_ready=false;tick(0);tick(30);for(int i=0;i<7;i++)CHECK(!calls[i]);CHECK(!marks);cases++;}
 /* IP unavailable while associated: no services; initialized local app remains independent. */
 reset();connection.associated=true;tick(0);tick(30);for(int i=0;i<7;i++)CHECK(!calls[i]);CHECK(!marks);cases++;
 reset();ip();synchronous_workers=true;startup_delay=5000000;tick(0);CHECK(s_policy.ready_since_us==5000000);tick(19);CHECK(!marks);tick(20);CHECK(marks==1);cases++;
 reset();ip();synchronous_workers=true;disconnect_on_http=true;tick(0);CHECK(!s_policy.timing_ready&&!marks);cases++;
 printf("{\"passed\":true,\"cases\":%d}\n",cases);return 0;
}
"""
def main():
 if not __debug__:raise RuntimeError('Run without -O')
 OUT.mkdir(parents=True,exist_ok=True)
 base=ROOT/'firmware/ftm_clocksync/main'
 wifi=(base/'wifi_setup.h').read_text();a=wifi.index('typedef struct {');b=wifi.index('} wifi_connectivity_t;',a)+len('} wifi_connectivity_t;')
 types='#include <stdbool.h>\n#include <stdint.h>\n'+wifi[a:b]+'\n'+(base/'service_state.h').read_text()
 source=re.sub(r'^#include[^\n]*\n','',(base/'network_services.c').read_text(),flags=re.M)
 (OUT/'lifecycle.c').write_text(types+PREFIX+(base/'network_service_policy.h').read_text()+source+TESTS)
 vcvars=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat'
 (OUT/'build.cmd').write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /std:c17 /DNDEBUG "{OUT/"lifecycle.c"}" /Fo"{OUT/"lifecycle.obj"}" /Fe"{OUT/"lifecycle.exe"}"\n')
 r=subprocess.run(['cmd','/c',str(OUT/'build.cmd')],cwd=OUT,capture_output=True,text=True);(OUT/'build.log').write_text(r.stdout+r.stderr)
 if r.returncode:raise RuntimeError(r.stdout+r.stderr)
 r=subprocess.run([str(OUT/'lifecycle.exe')],capture_output=True,text=True,timeout=10);(OUT/'run.log').write_text(r.stdout+r.stderr)
 if r.returncode:raise RuntimeError(r.stdout+r.stderr)
 result=json.loads(r.stdout);result['source_hashes']={n:hashlib.sha256((base/n).read_bytes()).hexdigest() for n in ('network_services.c','network_service_policy.h','wifi_setup.h')};result['limitations']='Exact supervisor/policy, mocked service APIs; worker startup and radio operations need separate fixtures and target qualification.'
 (OUT/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
if __name__=='__main__':main()
