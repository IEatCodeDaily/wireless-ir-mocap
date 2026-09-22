"""Compile exact node_config function bodies against fault-injected host NVS; no devices."""
import ctypes as C
import hashlib
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'test-output/identity-readiness/native'
OUT.mkdir(parents=True, exist_ok=True)
source = (ROOT/'firmware/ftm_clocksync/main/node_config.c').read_text()

def function(signature):
    start = source.index(signature)
    return source[start:source.index('\n}', start)+2]

prefix = r"""
#include <stdint.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <stdarg.h>
typedef int esp_err_t;
typedef int nvs_handle_t;
#define ESP_OK 0
#define ESP_ERR_INVALID_ARG 258
#define ESP_ERR_NVS_NOT_FOUND 4354
#define NVS_READONLY 0
#define NVS_READWRITE 1
#define NVS_NAMESPACE "ftmcs"
#define NVS_KEY_NODE_ID "node_id"
#define NVS_KEY_FTM_ROLE "ftm_role"
#define CONFIG_FTMCS_NODE_ID 0
#define NODE_CONFIG_ID_UNAVAILABLE UINT8_MAX
#define FTMCS_FIRMWARE_PROTOCOL 1
#define ESP_LOGI(...) ((void)0)
#define ESP_LOGE(...) ((void)0)
static const char *TAG="test";
static uint8_t s_node_id=NODE_CONFIG_ID_UNAVAILABLE, s_ftm_role;
static int ro_error, rw_error, id_error, role_error, set_error, commit_error;
static uint8_t stored_id, stored_role;
static int writes, commits, closes;
static char output[1024];
static int nvs_open(const char *ns,int mode,nvs_handle_t *h) { *h=1; return mode ? rw_error : ro_error; }
static int nvs_get_u8(nvs_handle_t h,const char *key,uint8_t *v) {
    if (!strcmp(key,NVS_KEY_NODE_ID)) { *v=stored_id; return id_error; }
    *v=stored_role; return role_error;
}
static int nvs_set_u8(nvs_handle_t h,const char *key,uint8_t v) { writes++; return set_error; }
static int nvs_commit(nvs_handle_t h) { commits++; return commit_error; }
static void nvs_close(nvs_handle_t h) { closes++; }
static const char *esp_err_to_name(int e) { return "injected"; }
static int fake_printf(const char *fmt,...) {
    va_list args; va_start(args,fmt); int n=vsnprintf(output+strlen(output),sizeof(output)-strlen(output),fmt,args); va_end(args); return n;
}
#define printf fake_printf
typedef struct { int valid; unsigned model_rev,n_inlier,n_total; double drift_ppm,resid_ns_std,resid_ns_max,r2,rtt_med_ns; } clock_model_t;
static clock_model_t clock_model_get(void) { clock_model_t m={0};return m; }
esp_err_t node_config_set_id(uint8_t id);
"""
bodies='\n'.join(function(s) for s in (
    'esp_err_t node_config_init(void)', 'bool node_config_identity_ready(void)',
    'uint8_t node_config_get_id(void)', 'uint8_t node_config_get_ftm_role(void)',
    'esp_err_t node_config_set_id(uint8_t id)', 'static int cmd_status(int argc, char **argv)'))
wrapper=r"""
__declspec(dllexport) void setup(int ro,int rw,int readid,int readrole,int set,int commit,int id,int role) {
 ro_error=ro;rw_error=rw;id_error=readid;role_error=readrole;set_error=set;commit_error=commit;
 stored_id=id;stored_role=role;writes=commits=closes=0;s_node_id=NODE_CONFIG_ID_UNAVAILABLE;s_ftm_role=0;output[0]=0;
}
__declspec(dllexport) int initialize(void) { return node_config_init(); }
__declspec(dllexport) int ready(void) { return node_config_identity_ready(); }
__declspec(dllexport) int identity(void) { return node_config_get_id(); }
__declspec(dllexport) int write_count(void) { return writes; }
__declspec(dllexport) int commit_count(void) { return commits; }
__declspec(dllexport) int status(void) { output[0]=0;return cmd_status(0,0); }
__declspec(dllexport) const char *reply(void) { return output; }
__declspec(dllexport) int change_id(int id) { return node_config_set_id((uint8_t)id); }
"""
wifi_source = (ROOT/'firmware/ftm_clocksync/main/wifi_setup.c').read_text()
# This fixture isolates the unchanged NVS/identity guard. The full startup
# lifecycle (including once-per-boot state) has its own fault-injection harness.
a = wifi_source.index('    esp_err_t err = nvs_flash_init();', wifi_source.index('bool wifi_start(void)'))
b = wifi_source.index('    s_eg = xEventGroupCreate();', a)
wifi_guard = 'bool wifi_start(void) {\n' + wifi_source[a:b] + '    return true;\n}\n'
extra = r"""
#define ESP_ERR_NVS_NO_FREE_PAGES 4365
#define ESP_ERR_NVS_NEW_VERSION_FOUND 4368
static int init_error, erase_error, erased;
static int s_eg,s_retry;
static int nvs_flash_init(void) { return init_error; }
static int nvs_flash_erase(void) { erased++;return erase_error; }
static int xEventGroupCreate(void) { return 1; }
"""
extra_wrapper = r"""
__declspec(dllexport) void storage_error(int init,int erase) { init_error=init;erase_error=erase;erased=0; }
__declspec(dllexport) int start_guard(void) { return wifi_start(); }
__declspec(dllexport) int erase_count(void) { return erased; }
"""
(OUT/'identity.c').write_text(prefix+bodies+wrapper+extra+wifi_guard+extra_wrapper)
vcvars=Path(r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat')
(OUT/'build.cmd').write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /LD /std:c17 /DNDEBUG "{OUT / "identity.c"}" /Fo"{OUT / "identity.obj"}" /Fe"{OUT / "identity.dll"}"\n')
r=subprocess.run(['cmd','/c',str(OUT/'build.cmd')],cwd=OUT,capture_output=True,text=True)
(OUT/'build.log').write_text(r.stdout+r.stderr)
if r.returncode:raise RuntimeError(r.stdout+r.stderr)
lib=C.CDLL(str(OUT/'identity.dll'));lib.reply.restype=C.c_char_p
cases=[]
def setup(**kw):
 keys=['ro','rw','readid','readrole','set','commit','id','role']
 lib.setup(*(kw.get(k,0) for k in keys))
def unavailable():
 assert not lib.ready() and lib.identity()==255
 assert lib.status()!=0 and b'role=' not in lib.reply() and b'node_id=' not in lib.reply()
def test(name,**kw):
 setup(**kw);result=lib.initialize();cases.append(name);return result
setup();unavailable();cases.append('early console has no routable identity')
for nid in (0,3,15):
 assert test(f'persisted {nid}',id=nid)==0 and lib.ready() and lib.identity()==nid
 assert lib.write_count()==0 and lib.status()==0 and f'node_id={nid} '.encode() in lib.reply()
assert test('missing optional role',id=3,readrole=4354)==0
for name,kw in [('missing namespace',{'ro':4354}),('missing id',{'readid':4354})]:
 assert test(name,**kw)==0 and lib.identity()==0 and lib.write_count()==1 and lib.commit_count()==1
for name,kw in [('open access failure',{'ro':259}),('id access failure',{'readid':259}),('role access failure',{'role':1,'readrole':259}),('invalid stored id',{'id':255}),('invalid stored role',{'id':3,'role':2})]:
 assert test(name,**kw)!=0;unavailable();assert lib.write_count()==0
for key in ('rw','set','commit'):
 assert test('seed '+key+' failure',ro=4354,**{key:259})!=0;unavailable()
assert test('known identity write failure',id=3,set=259)==0
assert lib.change_id(4)!=0 and lib.identity()==3
assert test('explicit invalid id',id=3)==0
assert lib.change_id(16)!=0 and lib.identity()==3 and lib.write_count()==0
for error in (259, 4353, 4365, 4368):
 setup();lib.storage_error(error,0)
 assert not lib.start_guard() and lib.erase_count()==0 and lib.write_count()==0;unavailable()
 cases.append(f'NDEBUG storage initialization error {error}')
setup(ro=259);lib.storage_error(0,0)
assert not lib.start_guard();unavailable()
cases.append('NDEBUG identity load failure stops WiFi')
setup(id=3);lib.storage_error(0,0)
assert lib.start_guard() and lib.identity()==3
cases.append('NDEBUG initialized identity permits WiFi')
result={'passed':True,'cases':cases,'count':len(cases),'source_sha256':hashlib.sha256(source.encode()).hexdigest(),'wifi_source_sha256':hashlib.sha256(wifi_source.encode()).hexdigest(),'scope':'Exact extracted production function bodies, host NVS fault injection. No ESP build/device calls. Full init/control integration still needs target build and review.'}
(OUT/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
