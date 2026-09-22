"""Offline fault injection of exact wifi_setup.c under release-style checks.
Run only after hardware measurement ownership is released. No device imports.
"""
import hashlib
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'test-output/wifi-startup-readiness/native'

PREFIX = r"""
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <setjmp.h>
/* Single-thread host model: exercises error propagation, not ISR ordering. */
typedef bool atomic_bool;
typedef int esp_err_t;
typedef void *EventGroupHandle_t;
typedef void *esp_timer_handle_t;
typedef int esp_event_base_t;
typedef int portMUX_TYPE;
#define portMUX_INITIALIZER_UNLOCKED 0
#define taskENTER_CRITICAL(p) ((void)0)
#define taskEXIT_CRITICAL(p) ((void)0)
typedef unsigned EventBits_t;
typedef struct { int dummy; } esp_netif_t;
typedef struct { int kind; } esp_netif_config_t;
typedef struct { esp_netif_t *esp_netif; struct { struct { uint32_t addr; } ip; } ip_info; } ip_event_got_ip_t;
typedef struct { int static_rx_buf_num; } wifi_init_config_t;
typedef struct { void (*callback)(void *); const char *name; } esp_timer_create_args_t;
typedef struct { uint8_t bssid[6],channel; char ssid[33]; } wifi_event_sta_connected_t;
typedef struct { int reason; } wifi_event_sta_disconnected_t;
typedef struct {
 struct { unsigned char ssid[33],password[65]; int channel,scan_method,bssid_set,sort_method; } sta;
 struct { unsigned char ssid[33]; int ssid_len,authmode,channel,max_connection,ftm_responder; } ap;
} wifi_config_t;
#define ESP_OK 0
#define WIFI_EVENT 1
#define IP_EVENT 2
#define IP_EVENT_STA_GOT_IP 3
#define IP_EVENT_STA_LOST_IP 4
#define WIFI_EVENT_STA_CONNECTED 1
#define WIFI_EVENT_STA_DISCONNECTED 2
#define ESP_EVENT_ANY_ID -1
#define WIFI_IF_STA 0
#define WIFI_IF_AP 1
#define WIFI_MODE_STA 1
#define WIFI_MODE_APSTA 2
#define WIFI_BW_HT20 0
#define WIFI_PS_NONE 0
#define WIFI_AUTH_OPEN 0
#define WIFI_ALL_CHANNEL_SCAN 0
#define WIFI_CONNECT_AP_BY_SIGNAL 0
#define FTMCS_MAX_SSID_LEN 33
#define FTMCS_MAX_PASS_LEN 65
#define CONFIG_FTMCS_WIFI_BOOT_TX_POWER 52
#define CONFIG_FTMCS_STROBE_GPIO 41
#define CONFIG_FTMCS_CAPTURE_TRIGGER_WIDTH_US 10
#define ESP_LOG_ERROR 1
#define pdFALSE 0
#define portTICK_PERIOD_MS 1
#define pdMS_TO_TICKS(x) (x)
#define ESP_NETIF_DEFAULT_WIFI_STA() {0}
#define ESP_NETIF_DEFAULT_WIFI_AP() {1}
#define WIFI_INIT_CONFIG_DEFAULT() {0}
#define ESP_LOGI(...) ((void)0)
#define ESP_LOGE(...) ((void)0)
#define ESP_LOGW(...) ((void)0)
#define ESP_ERROR_CHECK(call) ((void)(call))
static int fail_at,steps,role,associated,identity=1,connects,waits,normal,local,network_services,netifs;
static const char *step_names[128];
static jmp_buf stopped;
static int step(const char *name) { step_names[++steps]=name; return steps==fail_at ? -1 : 0; }
static const char *esp_err_to_name(int e) { return "injected"; }
static size_t strlcpy(char *d,const char *s,size_t n) { size_t l=strlen(s); if(n){size_t c=l<n-1?l:n-1;memcpy(d,s,c);d[c]=0;} return l; }
static int nvs_flash_init(void) { return step("nvs"); }
static int node_config_init(void) { return step("identity"); }
static bool node_config_identity_ready(void) { return identity; }
static int node_config_get_ftm_role(void) { return role; }
static int node_config_get_id(void) { return 3; }
static void *xEventGroupCreate(void) { return step("event_group") ? NULL : (void*)1; }
static void xEventGroupClearBits(void *g,int b) { if(!g) abort(); }
static void xEventGroupSetBits(void *g,int b) { if(!g) abort(); }
static int xEventGroupWaitBits(void *g,int b,int c,int d,int t) { if(!g)abort();waits++;return associated ? 2 : 0; }
static void wifi_config_init(void) {}
static bool wifi_config_get(char *ssid,char *pass,uint8_t *channel) { strcpy(ssid,"fixture");strcpy(pass,"fixture");*channel=0;return true; }
static void esp_log_level_set(const char *s,int l) {}
static int esp_netif_init(void) { return step("netif_init"); }
static int esp_event_loop_create_default(void) { return step("event_loop"); }
static esp_netif_t *esp_netif_new(const esp_netif_config_t *cfg) { if(step(cfg->kind?"ap_alloc":"sta_alloc"))return NULL;netifs++;return (void*)(uintptr_t)(cfg->kind+1); }
static int esp_netif_attach_wifi_station(void *p) { return step("sta_attach"); }
static int esp_netif_attach_wifi_ap(void *p) { return step("ap_attach"); }
static int esp_wifi_set_default_wifi_sta_handlers(void) { return step("sta_handlers"); }
static int esp_wifi_set_default_wifi_ap_handlers(void) { return step("ap_handlers"); }
static int esp_wifi_init(const wifi_init_config_t *c) { return step("wifi_init"); }
static int esp_timer_create(const esp_timer_create_args_t *a,void **t) { int e=step("timer_create");if(!e)*t=(void*)1;return e; }
static int esp_timer_stop(void *t) { return 0; }
static int esp_timer_start_once(void *t,uint64_t us) { if(!t)abort();return step("timer_start"); }
static int esp_event_handler_instance_register(int base,int id,void(*cb)(void*,int,int32_t,void*),void *a,void *h) { return step("event_handler"); }
static int esp_wifi_set_mode(int m) { return step(m==WIFI_MODE_STA?"sta_mode":"apsta_mode"); }
static int esp_wifi_set_config(int i,const wifi_config_t *c) { return step(i==WIFI_IF_STA?"sta_config":"ap_config"); }
static int esp_wifi_set_bandwidth(int i,int b) { return step(i==WIFI_IF_STA?"sta_bandwidth":"ap_bandwidth"); }
static int esp_wifi_set_ps(int p) { return step("power_save"); }
static int esp_wifi_start(void) { return step("wifi_start"); }
static int esp_wifi_set_max_tx_power(int p) { return step("tx_power_set"); }
static int esp_wifi_get_max_tx_power(int8_t *p) { *p=52;return step("tx_power_get"); }
static int esp_wifi_get_mac(int i,uint8_t *m) { memset(m,0,6);return step("ap_mac"); }
static int esp_wifi_connect(void) { connects++;return 0; }
static void vTaskDelay(int t) { longjmp(stopped,1); }
static void ftm_sync_init(void) { normal++; }
static void network_services_poll(void) { network_services++; }
static void telemetry_init(int n,const char *r) { normal++; }
static void centroid_packet_init(int n) { normal++; }
static void strobe_gpio_init(int n) { local++; }
static void strobe_gpio_set_width_us(int n) { local++; }
static void lan_coord_start(void) { network_services++; }
static void lan_cmd_init(void) { network_services++; }
static void cmd_server_start(void) { network_services++; }
static void ota_server_start(void) { network_services++; }
static void discovery_beacon_start(void) { network_services++; }
static void ota_schedule_mark_running_app_valid(void) { network_services++; }
"""

SUFFIX = r"""
int main(int argc,char **argv) {
 fail_at=atoi(argv[1]);role=atoi(argv[2]);associated=atoi(argv[3]);
 bool joined=wifi_start();
 int original_steps=steps;
 bool ready=wifi_startup_ready();
 if(!ready) {
   wifi_event_sta_disconnected_t e={0};
   on_event(NULL,WIFI_EVENT,WIFI_EVENT_STA_DISCONNECTED,&e);
   reconnect_timer_cb(NULL);
   if(connects || steps!=original_steps) return 10;
 }
 if(wifi_start()) return 11;
 if(steps!=original_steps) return 12; /* no duplicated partial init */
 if(!setjmp(stopped)) app_prefix(joined);
 printf("{\"joined\":%d,\"ready\":%d,\"stack_ready\":%d,\"steps\":%d,\"normal\":%d,\"local\":%d,\"network_services\":%d,\"waits\":%d,\"netifs\":%d,\"failed_stage\":\"%s\"}\n",
 joined,ready,wifi_network_stack_ready(),steps,normal,local,network_services,waits,netifs,
 fail_at>0&&fail_at<=steps?step_names[fail_at]:"none");
 return 0;
}
"""


def main():
    if not __debug__:
        raise RuntimeError('Run without -O: verification must remain enabled')
    OUT.mkdir(parents=True,exist_ok=True)
    wifi=ROOT/'firmware/ftm_clocksync/main/wifi_setup.c'
    app=ROOT/'firmware/ftm_clocksync/main/app_main.c'
    source=re.sub(r'^#include[^\n]*\n','',wifi.read_text(),flags=re.M)
    app_source=app.read_text()
    start=app_source.index('    if (!node_config_identity_ready())')
    end=app_source.index('    if (wifi_ok) {\n        /* Auto-start logic',start)
    app_body='static void app_prefix(bool wifi_ok) {\n'+app_source[start:end]+'\n}\n'
    header=(ROOT/'firmware/ftm_clocksync/main/wifi_setup.h').read_text()
    ta=header.index('typedef struct {');tb=header.index('} wifi_connectivity_t;',ta)+len('} wifi_connectivity_t;')
    (OUT/'wifi.c').write_text(PREFIX+header[ta:tb]+'\n'+source+app_body+SUFFIX)
    vcvars=Path(r'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat')
    (OUT/'build.cmd').write_text(f'@echo off\ncall "{vcvars}" >nul\nif errorlevel 1 exit /b 1\ncl /nologo /std:c17 /DNDEBUG "{OUT / "wifi.c"}" /Fo"{OUT / "wifi.obj"}" /Fe"{OUT / "wifi.exe"}"\n')
    build=subprocess.run(['cmd','/c',str(OUT/'build.cmd')],cwd=OUT,capture_output=True,text=True)
    (OUT/'build.log').write_text(build.stdout+build.stderr)
    if build.returncode:raise RuntimeError(build.stdout+build.stderr)
    rows=[]
    def run(fail,role,joined):
        result=subprocess.run([str(OUT/'wifi.exe'),str(fail),str(role),str(joined)],capture_output=True,text=True,timeout=5)
        if result.returncode:raise RuntimeError((fail,role,joined,result.returncode,result.stdout,result.stderr))
        row=json.loads(result.stdout);row.update(injected_step=fail,role=role,associated_input=joined);rows.append(row);return row
    for role in (0,1):
        for associated in (0,1):
            good=run(0,role,associated)
            assert good['ready'] and good['stack_ready'] and good['joined']==associated
            assert good['normal']==2 and good['local']==2
            assert good['network_services']==1  # supervisor poll runs on either association outcome
            assert good['netifs']==role+1
            for fail in range(1,good['steps']+1):
                bad=run(fail,role,associated)
                assert not bad['ready'] and not bad['joined']
                assert bad['normal']==bad['local']==bad['network_services']==0
                assert bad['steps']==fail
    report=dict(passed=True,cases=rows,source_hashes={p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in (wifi,app)},limitations='Single-thread mocked ESP APIs; validates actual startup/app gating under NDEBUG, not target SDK linking or callback interleavings.')
    (OUT/'result.json').write_text(json.dumps(report,indent=2)+'\n')
    print(json.dumps(dict(passed=True,cases=len(rows),output=str(OUT/'result.json'))))

if __name__=='__main__':main()
