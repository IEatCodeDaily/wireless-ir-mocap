"""Exercise exact command/discovery worker startup under mocked socket failures."""
import hashlib,json,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'test-output/network-service-lifecycle/workers'
PREFIX=r"""
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <errno.h>
#include <setjmp.h>
typedef void *TaskHandle_t;
typedef int BaseType_t;
typedef unsigned socklen_t;
typedef enum {SERVICE_STOPPED,SERVICE_STARTING,SERVICE_READY} service_state_t;
struct in_addr { unsigned s_addr; };
struct sockaddr_in { int sin_family,sin_port; struct in_addr sin_addr; };
struct sockaddr { int unused; };
struct timeval { int tv_sec,tv_usec; };
#define AF_INET 1
#define SOCK_STREAM 1
#define SOCK_DGRAM 2
#define IPPROTO_TCP 1
#define IPPROTO_UDP 2
#define SOL_SOCKET 1
#define SO_REUSEADDR 1
#define SO_BROADCAST 2
#define SO_RCVTIMEO 3
#define SO_SNDTIMEO 4
#define INADDR_ANY 0
#define CONFIG_FTMCS_CMD_PORT 8081
#define DISCOVERY_PORT 7778
#define DISCOVERY_INTERVAL_MS 500
#define FTMCS_FIRMWARE_PROTOCOL 1
#define FTMCS_CONTROL_CORE 0
#define CLIENT_IDLE_TIMEOUT_MS 1000
#define CMD_BUF_LEN 512
#define BACKLOG 4
#define VFS_PREFIX "/fixture"
#define pdPASS 1
#define pdMS_TO_TICKS(x) (x)
#define ESP_OK 0
#define REC_COMMAND 1
#define ESP_LOGE(...) ((void)0)
#define ESP_LOGI(...) ((void)0)
#define ESP_LOGW(...) ((void)0)
#define ESP_LOGD(...) ((void)0)
static bool s_running;
static int s_service_state;
static bool fake_cas(int *p,int *expected,int desired){if(*p!=*expected){*expected=*p;return false;}*p=desired;return true;}
#define atomic_compare_exchange_strong fake_cas
static TaskHandle_t s_task;
static int s_cmd_vfs;
static int fail,closed,created,steps;
static jmp_buf jump;
static void(*worker)(void*);
static int htons(int n){return n;}
static unsigned htonl(unsigned n){return n;}
static unsigned inet_addr(const char *s){return 0;}
static int socket(int a,int b,int c){steps++;return fail==1?-1:10;}
static int setsockopt(int s,int l,int o,const void*v,unsigned n){steps++;return fail==2?-1:0;}
static int bind(int s,const struct sockaddr*a,unsigned n){steps++;return fail==3?-1:0;}
static int listen(int s,int n){steps++;return fail==4?-1:0;}
static int close(int s){closed++;return 0;}
static int esp_vfs_register(const char*p,const void*f,void*c){steps++;return fail==5?-1:0;}
static void esp_vfs_unregister(const char*p){}
static int accept(int s,struct sockaddr*a,socklen_t*n){longjmp(jump,2);return -1;}
static int send(int s,const void*b,unsigned n,int f){return n;}
static int recv(int s,void*b,unsigned n,int f){return -1;}
static int sendto(int s,const void*b,unsigned n,int f,const struct sockaddr*a,unsigned len){return n;}
static int node_config_get_id(void){return 3;}
static bool ota_server_uploading(void){return false;}
static int recovery_begin(int a,int b){return 1;}
static void recovery_end(int g){}
static void run_line_to_socket(int s,char*b){}
static void vTaskDelete(void*t){longjmp(jump,1);}
static void vTaskDelay(int t){longjmp(jump,2);}
static int xTaskCreatePinnedToCore(void(*f)(void*),const char*n,int st,void*a,int p,void**h,int core){created++;if(fail==6)return 0;worker=f;if(h)*h=(void*)1;return 1;}
#define CHECK(x) do{if(!(x)){fprintf(stderr,"%d: %s\n",__LINE__,#x);return 1;}}while(0)
"""
SUFFIX=r"""
int main(void){
 int cases=0;
 for(int f=0;f<=MAX_FAILURE;f++){
  fail=f;closed=created=steps=0;s_task=0;s_running=false;s_service_state=SERVICE_STOPPED;
  CHECK(START());CHECK(STATE()==SERVICE_STARTING);CHECK(created==1);CHECK(START());CHECK(created==1);
  int ended=setjmp(jump);if(!ended)worker(NULL);
  if(f){CHECK(ended==1&&STATE()==SERVICE_STOPPED&&s_task==NULL);CHECK(closed==(f==1?0:1));}
  else{CHECK(ended==2&&STATE()==SERVICE_READY);CHECK(START());CHECK(created==1);}
  cases++;
 }
 fail=6;s_service_state=SERVICE_STOPPED;s_task=0;CHECK(!START());CHECK(STATE()==SERVICE_STOPPED&&s_task==NULL);cases++;
 printf("{\"passed\":true,\"cases\":%d}\n",cases);return 0;
}
"""
def function(source,signature):
 a=source.index(signature);opening=source.index('{',a);depth=0
 for i in range(opening,len(source)):
  if source[i]=='{':depth+=1
  elif source[i]=='}':
   depth-=1
   if depth==0:return source[a:i+1]
 raise ValueError('Unclosed fixture function')
def main():
 if not __debug__:raise RuntimeError('Run without -O')
 OUT.mkdir(parents=True,exist_ok=True);rows=[]
 for kind,file,sigs,maximum in [('command','cmd_server.c',('static void server_task(void *arg)','bool cmd_server_start(void)','service_state_t cmd_server_state(void)'),5),('discovery','discovery_beacon.c',('static void discovery_task(void *arg)','bool discovery_beacon_start(void)','service_state_t discovery_beacon_state(void)'),2)]:
  path=ROOT/'firmware/ftm_clocksync/main'/file;source=path.read_text();body='\n'.join(function(source,s) for s in sigs)
  start='cmd_server_start' if kind=='command' else 'discovery_beacon_start';state='cmd_server_state' if kind=='command' else 'discovery_beacon_state'
  (OUT/(kind+'.c')).write_text(PREFIX+body+f'\n#define START {start}\n#define STATE {state}\n#define MAX_FAILURE {maximum}\n'+SUFFIX)
  vcvars=r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat'
  cmd=OUT/(kind+'.cmd');cmd.write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /std:c17 /DNDEBUG "{OUT/(kind+".c")}" /Fo"{OUT/(kind+".obj")}" /Fe"{OUT/(kind+".exe")}"\n')
  r=subprocess.run(['cmd','/c',str(cmd)],cwd=OUT,capture_output=True,text=True);(OUT/(kind+'-build.log')).write_text(r.stdout+r.stderr)
  if r.returncode:raise RuntimeError(r.stdout+r.stderr)
  r=subprocess.run([str(OUT/(kind+'.exe'))],capture_output=True,text=True,timeout=5);(OUT/(kind+'-run.log')).write_text(r.stdout+r.stderr)
  if r.returncode:raise RuntimeError(r.stdout+r.stderr)
  row=json.loads(r.stdout);row.update(kind=kind,source_sha256=hashlib.sha256(path.read_bytes()).hexdigest());rows.append(row)
 result=dict(passed=True,rows=rows,limitations='Exact worker/start bodies with mocked socket/task APIs; no real threading, listeners or devices.')
 (OUT/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
if __name__=='__main__':main()
