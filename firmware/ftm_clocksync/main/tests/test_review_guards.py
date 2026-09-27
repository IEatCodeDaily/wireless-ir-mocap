#!/usr/bin/env python3
"""Compile production C bodies against deterministic fault-injection stubs.
No hardware/network access. Run: python3 main/tests/test_review_guards.py [FW-03 ...]
Only platform boundaries are faked; guards/dispatch are read from shipping sources.
"""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def block(text, start):
    # Mask comments/strings so their braces cannot terminate a C body.
    masked = re.sub(r'/\*.*?\*/|//[^\n]*|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'',
                    lambda m: ' ' * len(m[0]), text, flags=re.S)
    opening = masked.index('{', start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (masked[end] == '{') - (masked[end] == '}')
        end += 1
    return text[start:end]


def functions(file, names):
    text = (ROOT / file).read_text()
    result = []
    for name in names:
        match = re.search(r'^\w[^;\n]*\b' + name + r'\([^;]*?\)\s*\{', text, re.M)
        if not match:
            raise RuntimeError(f'{file}: missing production function {name}')
        result.append(block(text, match.start()))
    return '\n'.join(result)


COMMON = r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define ESP_LOGI(...) ((void)0)
#define ESP_LOGW(...) ((void)0)
#define ESP_LOGE(...) ((void)0)
#define pdTRUE 1
#define portMAX_DELAY 0
#define pdMS_TO_TICKS(x) (x)
typedef void *SemaphoreHandle_t;
'''


def camera():
    text = (ROOT / 'camera_cmd.c').read_text()
    branch = block(text, text.index('    if (strcmp(sub, "reg") == 0)'))
    helper = functions('camera_capture.c', ['camera_sensor_register'])
    return COMMON + r'''
static bool allowed, held, absent;
static int accesses;
typedef struct sensor sensor_t;
struct sensor { int (*get_reg)(sensor_t *, int, int); int (*set_reg)(sensor_t *, int, int, int); };
static bool camera_sensor_mutation_begin(void) { if (!allowed) return false; held=true; return true; }
static void camera_sensor_mutation_end(void) { assert(held); held=false; }
static int get(sensor_t *s,int a,int m) { assert(held); ++accesses; return 0x42; }
static int set(sensor_t *s,int a,int m,int v) { assert(held); ++accesses; return 0; }
static sensor_t sensor={get,set};
static sensor_t *esp_camera_sensor_get(void) { assert(held && "sensor lookup requires lifetime ownership"); return absent ? NULL : &sensor; }
struct { const char *sval[2]; } opts={{"503d","82"}};
struct { typeof(opts) *opts; } cam_args={&opts};
''' + helper + '\nstatic int reg_command(int argc) { const char *sub="reg";\n' + branch + r'''
return 1;
}
int main(void) {
    assert(reg_command(3)==1); assert(reg_command(4)==1); assert(accesses==0 && !held);
    allowed=true;
    assert(reg_command(3)==0); assert(reg_command(4)==0); assert(accesses==2 && !held);
    absent=true; assert(reg_command(3)==1); assert(!held);
    puts("FW-03 PASS: raw command obeys lifetime/CIP lease for reads and writes");
}
'''


def mode():
    text = (ROOT / 'mode_ctrl.c').read_text()
    state = text[text.index('static strobe_mode_t s_current'):text.index('bool mode_ctrl_init')]
    names = ['mode_ctrl_init', 'stop_running_mode', 'apply_locked', 'mode_ctrl_apply',
             'mode_ctrl_apply_uvc', 'mode_ctrl_start_tcp_preview', 'mode_ctrl_start_sync_preview',
             'mode_ctrl_run_raw_pattern_check', 'mode_ctrl_set_threshold']
    return COMMON + r'''
typedef enum { STROBE_OFF, STROBE_LIVE_TRACK, STROBE_FRAME_SYNC, STROBE_1HZ, STROBE_UVC } strobe_mode_t;
typedef enum { CAM_RES_QVGA, CAM_RES_VGA, CAM_RES_SXGA, CAM_RES_HD, CAM_RES_FHD } cam_res_t;
typedef struct { int threshold,min_area,border; } centroid_cfg_t;
#define CENTROID_CFG_DEFAULT() ((centroid_cfg_t){0})
#define CONFIG_FTMCS_SYNC_CAPTURE_DEFAULT_PERIOD_MS 1000
#define MODE_UVC_JPEG_FLAG 0x8000U
#define MODE_FRAME_UDP_FLAG 0x8000U
#define MODE_FRAME_UDP_FREE_FLAG 0x4000U
#define MODE_FRAME_UDP_GRAY_FLAG 0x2000U
#define MODE_FRAME_UDP_RES_SHIFT 8U
#define MODE_FRAME_UDP_RES_MASK 0x0700U
#define MODE_FRAME_UDP_FPS_MASK 0x00ffU
#define REC_MODE 1
static bool uploading, at_lock, held, live;
static int starts, stops, leases;
static void *xSemaphoreCreateMutex(void) { return (void*)1; }
static int xSemaphoreTake(void *lock,int timeout) { held=true; if(at_lock) uploading=true; return pdTRUE; }
static void xSemaphoreGive(void *lock) { assert(held); held=false; }
static bool ota_server_uploading(void) { return uploading; }
static uint32_t recovery_begin(int k,int ms) { ++leases; return 1; }
static void recovery_end(uint32_t g) { --leases; }
static bool live_track_running(void) { return live; }
static bool sync_capture_running(void) { return false; }
static bool camera_server_running(void) { return false; }
static bool uvc_webcam_running(void) { return false; }
static bool live_track_stop(void) { live=false; return true; }
static bool sync_capture_stop(void) { return true; }
static bool camera_server_stop(void) { return true; }
static void uvc_webcam_stop(void) {}
static void camera_stop(void) { ++stops; }
static void strobe_gpio_set_mode(strobe_mode_t m) {}
static bool live_track_start(uint32_t f,cam_res_t r,const centroid_cfg_t *c) { ++starts; return true; }
static bool sync_capture_start(uint32_t f,cam_res_t r) { ++starts; return true; }
static bool sync_capture_start_udp(uint32_t f,cam_res_t r) { ++starts; return true; }
static bool sync_capture_start_udp_preview(uint32_t f,cam_res_t r,bool g) { ++starts; return true; }
static bool uvc_webcam_start(cam_res_t r,bool j) { ++starts; return true; }
static void uvc_webcam_set_sync_fps(uint32_t f) {}
static void camera_server_set_raw_gray(bool g) {}
static bool camera_server_start(cam_res_t r) { ++starts; return true; }
static bool camera_check_raw_pattern(cam_res_t r) { ++starts; return true; }
''' + state + functions('mode_ctrl.c', names) + r'''
int main(void) {
    /* Upload starts while request is waiting for ownership, not at entry. */
    for(int race=0;race<2;++race) {
        for(int path=0;path<7;++path) {
            uploading=!race; at_lock=race; starts=0; s_current=STROBE_OFF;
            bool ok=false;
            switch(path) {
                case 0: ok=mode_ctrl_start_tcp_preview(CAM_RES_VGA); break;
                case 1: ok=mode_ctrl_start_sync_preview(100,CAM_RES_VGA); break;
                case 2: ok=mode_ctrl_apply(STROBE_LIVE_TRACK,30); break;
                case 3: ok=mode_ctrl_apply(STROBE_FRAME_SYNC,100); break;
                case 4: ok=mode_ctrl_apply(STROBE_UVC,320); break;
                case 5: ok=mode_ctrl_apply_uvc(320,false,30); break;
                case 6: ok=mode_ctrl_run_raw_pattern_check(CAM_RES_VGA); break;
            }
            assert(!ok && starts==0 && "OTA must exclude capture after mode lock");
            assert(!held && leases==0);
        }
    }
    uploading=true; at_lock=false; s_current=STROBE_LIVE_TRACK; live=true;
    starts=0; mode_ctrl_set_threshold(100); assert(starts==0 && !held);
    assert(mode_ctrl_apply(STROBE_OFF,0)); assert(stops>0 && !held && leases==0);
    uploading=false;
    assert(mode_ctrl_start_tcp_preview(CAM_RES_VGA));
    assert(mode_ctrl_start_sync_preview(100,CAM_RES_VGA));
    assert(mode_ctrl_apply(STROBE_LIVE_TRACK,30));
    assert(mode_ctrl_apply_uvc(320,false,30));
    assert(!held && leases==0);
    puts("FW-04 PASS: OTA blocks all capture entries and lock-wait races; OFF allowed");
}
'''


def command():
    return COMMON + r'''
#include <sys/socket.h>
#include <netinet/in.h>
#include <sys/time.h>
#define CONFIG_FTMCS_CMD_PORT 8081
#define CLIENT_IDLE_TIMEOUT_MS 1000
#define CMD_BUF_LEN 256
#define BACKLOG 4
#define VFS_PREFIX "/cmdsock"
#define REC_COMMAND 1
#define SERVICE_STOPPED 0
#define SERVICE_READY 2
#define ESP_OK 0
#define ESP_ERR_NOT_FOUND 1
#define ESP_ERR_INVALID_ARG 2
typedef int esp_err_t;
static bool s_running=true;
static int s_service_state,s_cmd_vfs,s_redirect_sock;
static int now, deadline, leases, commands, receive_timeout;
static uint32_t recovery_begin(int k,int ms) { if(!leases) deadline=now+ms; ++leases; return leases; }
static void recovery_end(uint32_t g) { --leases; }
static void vTaskDelete(void *p) {}
static int esp_vfs_register(const char *p,void *a,void *b) { return 0; }
static void esp_vfs_unregister(const char *p) {}
static const char *esp_err_to_name(int e) { return "error"; }
static int esp_console_run(char *line,int *ret) { assert(leases>=1); ++commands; return 0; }
static FILE *fake_fopen(const char *p,const char *m) { return tmpfile(); }
#define fopen fake_fopen
static int fake_socket(int a,int b,int c) { return 1; }
static int fake_bind(int s,const struct sockaddr *a,socklen_t l) { return 0; }
static int fake_listen(int s,int n) { return 0; }
static int fake_accept(int s,struct sockaddr *a,socklen_t *l) { return 2; }
static int fake_close(int s) { return 0; }
static ssize_t fake_send(int s,const void *b,size_t l,int f) { return l; }
static int fake_setsockopt(int s,int level,int opt,const void *v,socklen_t l) {
    if(opt==SO_RCVTIMEO) { const struct timeval *t=v; receive_timeout=t->tv_sec*1000+t->tv_usec/1000; }
    return 0;
}
static ssize_t fake_recv(int s,void *b,size_t l,int f) {
    static int count;
    now+=500;
    assert((!leases || now<deadline) && "healthy connection must not expire recovery lease");
    if(++count>160) { s_running=false; return 0; }
    *(char*)b=count%2 ? 'x' : '\n'; return 1;
}
#define socket fake_socket
#define bind fake_bind
#define listen fake_listen
#define accept fake_accept
#define close fake_close
#define send fake_send
#define recv fake_recv
#define setsockopt fake_setsockopt
''' + functions('cmd_server.c', ['run_line_to_socket', 'server_task']) + r'''
int main(void) {
    server_task(NULL);
    assert(now>30000 && commands==80 && leases==0 && receive_timeout==1000);
    puts("FW-05 PASS: 80-second healthy connection retains only per-command lease and receive timeout");
}
'''


def clock():
    text = (ROOT / 'clock_model.c').read_text()
    text = re.sub(r'^#include.*$', '', text, flags=re.M)
    return COMMON + '#include <math.h>\n#include "clock_model.h"\n' + r'''
static bool fail_alloc=true, fail_mutex;
static int mutexes;
static void *xSemaphoreCreateMutex(void) { if(fail_mutex)return NULL; ++mutexes; return (void*)1; }
static void vSemaphoreDelete(void *p) { --mutexes; }
static int xSemaphoreTake(void *p,int t) { assert(p); return 1; }
static void xSemaphoreGive(void *p) { assert(p); }
static void *fault_calloc(size_t n,size_t s) { return fail_alloc ? NULL : calloc(n,s); }
#define calloc fault_calloc
''' + text + r'''
int main(void) {
    clock_model_init(8);
    assert(s_lock==NULL && mutexes==0 && "allocation failure must not publish readiness");
    clock_sample_t sample={0};
    assert(!clock_model_add_session(&sample,1).valid);
    assert(clock_model_to_hub(1)==0 && clock_model_to_node(1)==0);
    clock_model_reset(); assert(!clock_model_get().valid);
    fail_alloc=false; fail_mutex=true; clock_model_init(8); assert(!s_lock && !s_buf);
    fail_mutex=false; clock_model_init(8); assert(s_lock && s_buf && mutexes==1);
    clock_model_add_session(&sample,1); assert(s_len==1);
    clock_model_init(8); assert(s_len==1 && mutexes==1);
    free(s_buf); vSemaphoreDelete(s_lock);
    puts("FW-06 PASS: allocation faults fail closed, release mutex, and allow safe retry");
}
'''


CASES = {'FW-03': camera, 'FW-04': mode, 'FW-05': command, 'FW-06': clock}
if __name__ == '__main__':
    for name in sys.argv[1:] or CASES:
        with tempfile.TemporaryDirectory(prefix='fw-review-', dir=os.environ.get('TMPDIR')) as d:
            source = Path(d) / 'check.c'
            source.write_text(CASES[name]())
            exe = Path(d) / 'check'
            subprocess.run(['nice', '-n', '10', 'gcc', '-std=gnu11', '-O0', '-I', str(ROOT),
                            str(source), '-lm', '-o', str(exe)], check=True)
            result = subprocess.run([str(exe)], text=True, capture_output=True)
            if result.returncode:
                print(result.stderr.strip(), flush=True)
                raise SystemExit(1)
            print(result.stdout.splitlines()[-1], flush=True)
