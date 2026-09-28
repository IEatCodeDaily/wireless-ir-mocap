/* Independent deadline supervisor. Never waits on camera, socket, stdio or
 * mode-control locks. Fault evidence survives software reset in RTC memory. */
#include "recovery.h"
#include "live_track.h"
#include "cmd_server.h"
#include "ota_server.h"
#include "lwip/sockets.h"
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "esp_attr.h"
#include "esp_console.h"
#include "esp_rom_sys.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define REC_MAGIC 0x52454331u
/* Preview, OTA/control clients and both ends of the local probe coexist.
 * Prevent an alternate sdkconfig silently restoring the ten-socket limit. */
_Static_assert(CONFIG_LWIP_MAX_SOCKETS >= 16, "Recovery and preview require at least 16 lwIP sockets");
static RTC_NOINIT_ATTR struct { uint32_t magic, count, fault; } retained;
static struct { int64_t deadline; uint32_t timeout_ms, kind, token; } leases[16];
static portMUX_TYPE lock=portMUX_INITIALIZER_UNLOCKED;
static uint32_t next_token;
static bool safe_boot;
static uint32_t boot_fault; /* fault that caused THIS boot */

static bool command_busy(void)
{
    bool busy=false;
    portENTER_CRITICAL(&lock);
    for(unsigned i=0;i<16;i++) if(leases[i].token &&
        (leases[i].kind==REC_COMMAND || leases[i].kind==REC_MODE)) busy=true;
    portEXIT_CRITICAL(&lock);
    return busy;
}

/* Runs separately from the supervisor: even a wedged lwIP socket call cannot
 * prevent the lease deadline from firing. Idle listening is otherwise not a
 * failure. Skip legitimate in-flight commands and OTA. */
static void control_probe(void *arg)
{
    (void)arg;
    unsigned failures=0;
    for(;;) {
        vTaskDelay(pdMS_TO_TICKS(10000));
        if(!cmd_server_running() || cmd_server_client_active() || ota_server_uploading() || command_busy()) continue;
        uint32_t guard=recovery_begin(REC_CONTROL_PROBE,10000);
        int fd=socket(AF_INET,SOCK_STREAM,IPPROTO_TCP);
        bool ok=false;
        if(fd>=0) {
            struct timeval timeout={.tv_sec=1};
            setsockopt(fd,SOL_SOCKET,SO_RCVTIMEO,&timeout,sizeof(timeout));
            struct sockaddr_in addr={.sin_family=AF_INET,.sin_port=htons(CONFIG_FTMCS_CMD_PORT),.sin_addr.s_addr=htonl(INADDR_LOOPBACK)};
            if(connect(fd,(struct sockaddr*)&addr,sizeof(addr))==0) {
                char banner[16];
                ok=recv(fd,banner,sizeof(banner),0)>0;
            }
            close(fd);
        }
        if(ok) failures=0; else failures++;
        if(failures>=3) {
            /* Leave this lease armed so the independent supervisor records
             * and performs recovery; do not log through suspect stdio. */
            vTaskDelay(pdMS_TO_TICKS(15000));
        }
        recovery_end(guard);
    }
}

uint32_t recovery_begin(uint32_t kind,uint32_t timeout_ms)
{
    uint32_t token=0;
    portENTER_CRITICAL(&lock);
    for(unsigned i=0;i<16;i++) if(!leases[i].token) {
        token=++next_token;
        if(!token) token=++next_token;
        leases[i].token=token; leases[i].kind=kind;
        leases[i].timeout_ms=timeout_ms;
        leases[i].deadline=esp_timer_get_time()+(int64_t)timeout_ms*1000;
        break;
    }
    portEXIT_CRITICAL(&lock);
    /* Failing closed is preferable to silently running an unguarded command. */
    if (!token) abort(); /* Release builds disable configASSERT. */
    return token;
}
void recovery_progress(uint32_t token)
{
    portENTER_CRITICAL(&lock);
    for(unsigned i=0;i<16;i++) if(leases[i].token==token && token)
        leases[i].deadline=esp_timer_get_time()+(int64_t)leases[i].timeout_ms*1000;
    portEXIT_CRITICAL(&lock);
}
void recovery_end(uint32_t token)
{
    portENTER_CRITICAL(&lock);
    for(unsigned i=0;i<16;i++) if(leases[i].token==token && token) leases[i].token=0;
    portEXIT_CRITICAL(&lock);
}
uint32_t recovery_count(void) { return retained.count; }
uint32_t recovery_last_fault(void) { return boot_fault; }
bool recovery_safe_boot(void) { return safe_boot; }

static void supervisor(void *arg)
{
    (void)arg;
    uint32_t last_frames=0;
    int64_t last_progress=0;
    for(;;) {
        vTaskDelay(pdMS_TO_TICKS(250));
        uint32_t fault=0;
        int64_t now=esp_timer_get_time();
        portENTER_CRITICAL(&lock);
        for(unsigned i=0;i<16;i++) if(leases[i].token && now>=leases[i].deadline) {
            fault=leases[i].kind; break;
        }
        portEXIT_CRITICAL(&lock);
        live_track_stats_t live=live_track_get_stats();
        /* An idle sensor/absent marker is valid; no completed frames during
         * uncapped tracking is not. Clock-waiting paced mode is separate. */
        if(live.running && live.target_fps==0) {
            if(!last_progress || live.frames!=last_frames) last_progress=now;
            last_frames=live.frames;
            if(now-last_progress>20000000) fault=REC_LIVE_STALL;
        } else last_progress=0;
        if(fault) {
            retained.fault=fault; retained.count++;
            /* ROM output bypasses a potentially wedged newlib FILE lock. */
            esp_rom_printf("RECOVERY deadline fault=%lu count=%lu; reboot to OFF\n",
                           (unsigned long)fault,(unsigned long)retained.count);
            esp_restart();
        }
    }
}
int recovery_command(int argc,char **argv)
{
    if(argc==3 && !strcmp(argv[1],"test") && !strcmp(argv[2],"stall")) {
        (void)recovery_begin(REC_TEST,2500);
        vTaskDelay(pdMS_TO_TICKS(10000));
        return 1;
    }
    if(argc==3 && !strcmp(argv[1],"test") && !strcmp(argv[2],"cancel")) {
        uint32_t token=recovery_begin(REC_TEST,1000);
        recovery_end(token);
    }
    printf("recovery count=%lu last_fault=%lu safe_boot=%d reset_reason=%d\n",
           (unsigned long)retained.count,(unsigned long)boot_fault,safe_boot,esp_reset_reason());
    return 0;
}
void recovery_init(void)
{
    esp_reset_reason_t reason=esp_reset_reason();
    if(retained.magic!=REC_MAGIC || reason==ESP_RST_POWERON || reason==ESP_RST_BROWNOUT) {
        retained.magic=REC_MAGIC;retained.count=0;retained.fault=0;
    }
    /* Never automatically re-enter a mode that crashed or stalled. Explicit
     * subsequent host commands can start it, while NVS boot preferences remain. */
    safe_boot=(retained.fault!=0 || reason==ESP_RST_BROWNOUT || reason==ESP_RST_PANIC ||
               reason==ESP_RST_TASK_WDT || reason==ESP_RST_INT_WDT || reason==ESP_RST_WDT);
    /* Consume the fault: it guards the boot it caused, not every later OTA or
     * deliberate restart (those stayed in safe boot forever before). */
    boot_fault=retained.fault; retained.fault=0;
    configASSERT(xTaskCreatePinnedToCore(supervisor,"recovery",3072,NULL,6,NULL,0)==pdPASS);
    configASSERT(xTaskCreatePinnedToCore(control_probe,"control_probe",3072,NULL,2,NULL,0)==pdPASS);
    const esp_console_cmd_t cmd={.command="recovery",.help="status; test stall (reboots); test cancel",.func=recovery_command};
    ESP_ERROR_CHECK(esp_console_cmd_register(&cmd));
}
