"""Exact FTM/LAN/OTA init bodies with native failure injection; no hardware."""
import hashlib,json,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'test-output/network-service-lifecycle/init-contracts'
PREFIX=r"""
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
typedef int esp_err_t;
typedef void *EventGroupHandle_t;
typedef void *QueueHandle_t;
typedef struct { int unused; } lan_command_t;
typedef struct { int server_port,ctrl_port,stack_size,recv_wait_timeout,send_wait_timeout; } httpd_config_t;
typedef struct {const char*uri;int method;int(*handler)(void*);} httpd_uri_t;
typedef struct {int unused;} esp_partition_t;
typedef int esp_ota_img_states_t;
#define HTTPD_DEFAULT_CONFIG() {0}
#define CONFIG_FTMCS_OTA_PORT 8082
#define HTTP_OPTIONS 0
#define HTTP_POST 1
#define HTTP_GET 2
#define ESP_OK 0
#define ESP_OTA_IMG_VALID 2
#define ESP_OTA_IMG_PENDING_VERIFY 1
#define WIFI_EVENT 1
#define WIFI_EVENT_FTM_REPORT 2
#define pdPASS 1
#define FTMCS_CONTROL_CORE 0
#define ESP_LOGE(...) ((void)0)
#define ESP_LOGI(...) ((void)0)
static void *s_eg,*s_command_queue,*s_server;
static int failed,step_count,deleted,mark_calls,image_state=1,query_fail,mark_fail,no_partition;
static bool ok(void){return ++step_count!=failed;}
static const char *esp_err_to_name(int e){return "fixture";}
static void *xEventGroupCreate(void){return ok()?(void*)1:NULL;}
static void vEventGroupDelete(void*p){deleted++;}
static void on_ftm_event(void*a,int b,int32_t i,void*d){}
static int esp_event_handler_instance_register(int b,int i,void(*f)(void*,int,int32_t,void*),void*a,void*h){return ok()?0:-1;}
static void *xQueueCreate(int n,int s){return ok()?(void*)1:NULL;}
static void vQueueDelete(void*q){deleted++;}
static void command_task(void*a){}
static int xTaskCreatePinnedToCore(void(*f)(void*),const char*n,int s,void*a,int p,void*h,int c){return ok()?pdPASS:0;}
static int httpd_start(void**h,const httpd_config_t*c){if(!ok())return -1;*h=(void*)1;return 0;}
static int httpd_register_uri_handler(void*h,const httpd_uri_t*u){return ok()?0:-1;}
static int httpd_stop(void*h){deleted++;return 0;}
static int options_handler(void*r){return 0;}
static int ota_handler(void*r){return 0;}
static int health_handler(void*r){return 0;}
static int crash_handler(void*r){return 0;}
static const esp_partition_t *esp_ota_get_running_partition(void){return no_partition?NULL:(void*)1;}
static int esp_ota_get_state_partition(const esp_partition_t*p,int*s){*s=image_state;return query_fail?-1:0;}
static int esp_ota_mark_app_valid_cancel_rollback(void){mark_calls++;return mark_fail?-1:0;}
#define CHECK(x) do{if(!(x)){fprintf(stderr,"%d: %s\n",__LINE__,#x);return 1;}}while(0)
"""
TESTS=r"""
int main(void){int cases=0;
 for(int which=0;which<3;which++)for(int f=1;f<=(which==2?5:2);f++){
  s_eg=s_command_queue=s_server=NULL;failed=f;step_count=deleted=0;
  bool first=which==0?ftm_sync_init():which==1?lan_cmd_init():ota_server_start();
  CHECK(!first);CHECK(s_eg==NULL&&s_command_queue==NULL&&s_server==NULL);CHECK(deleted==(f==1?0:1));
  failed=0;CHECK(which==0?ftm_sync_init():which==1?lan_cmd_init():ota_server_start());
  int count=step_count;CHECK(which==0?ftm_sync_init():which==1?lan_cmd_init():ota_server_start());CHECK(step_count==count);cases++;
 }
 no_partition=1;CHECK(!ota_try_mark_running_app_valid()&&mark_calls==0);cases++;
 no_partition=0;query_fail=1;CHECK(!ota_try_mark_running_app_valid()&&mark_calls==0);cases++;
 query_fail=0;image_state=2;CHECK(ota_try_mark_running_app_valid()&&mark_calls==0);cases++;
 image_state=0;CHECK(!ota_try_mark_running_app_valid()&&mark_calls==0);cases++;
 image_state=1;mark_fail=1;CHECK(!ota_try_mark_running_app_valid()&&mark_calls==1);cases++;
 mark_fail=0;CHECK(ota_try_mark_running_app_valid()&&mark_calls==2);cases++;
 printf("{\"passed\":true,\"cases\":%d}\n",cases);return 0;}
"""
def extract(s,name):
 a=s.index(name);return s[a:s.index('\n}',a)+2]
def main():
 if not __debug__:raise RuntimeError('Run without -O')
 OUT.mkdir(parents=True,exist_ok=True);base=ROOT/'firmware/ftm_clocksync/main';spec={'ftm_sync.c':['bool ftm_sync_init(void)'],'lan_cmd.c':['bool lan_cmd_init(void)'],'ota_server.c':['bool ota_server_start(void)','bool ota_try_mark_running_app_valid(void)']}
 bodies='\n'.join(extract((base/f).read_text(),fn) for f,fns in spec.items() for fn in fns)
 (OUT/'init.c').write_text(PREFIX+bodies+TESTS)
 vcvars=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat'
 (OUT/'build.cmd').write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /std:c17 /DNDEBUG "{OUT/"init.c"}" /Fo"{OUT/"init.obj"}" /Fe"{OUT/"init.exe"}"\n')
 r=subprocess.run(['cmd','/c',str(OUT/'build.cmd')],cwd=OUT,capture_output=True,text=True);(OUT/'build.log').write_text(r.stdout+r.stderr)
 if r.returncode:raise RuntimeError(r.stdout+r.stderr)
 r=subprocess.run([str(OUT/'init.exe')],capture_output=True,text=True,timeout=5);(OUT/'run.log').write_text(r.stdout+r.stderr)
 if r.returncode:raise RuntimeError(r.stdout+r.stderr)
 result=json.loads(r.stdout);result['source_hashes']={f:hashlib.sha256((base/f).read_bytes()).hexdigest() for f in spec};result['limitations']='Exact init/mark bodies, mock SDK resource APIs; no real sockets, tasks or flash writes.'
 (OUT/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
if __name__=='__main__':main()
