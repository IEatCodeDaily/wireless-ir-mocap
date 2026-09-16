/* Main-task-owned late-IP service lifecycle. No callback starts tasks. */
#include "network_services.h"
#include <stdatomic.h>
#include "network_service_policy.h"
#include "wifi_setup.h"
#include "node_config.h"
#include "cmd_server.h"
#include "discovery_beacon.h"
#include "lan_coord.h"
#include "lan_cmd.h"
#include "ftm_sync.h"
#include "ota_server.h"
#include "task_cores.h"
#include "esp_timer.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

static network_service_policy_t s_policy;
static bool s_lan_commands_ready, s_lan_ready, s_ftm_ready, s_http_ready;
static atomic_int s_ftm_state;
static const char *TAG = "network_services";

static void ftm_task(void *arg)
{
    (void)arg;
    s_ftm_state = SERVICE_READY;
    ftm_sync_loop();
    /* Defensive contract if a future implementation returns. */
    s_ftm_state = SERVICE_STOPPED;
    vTaskDelete(NULL);
}

static bool services_ready(void)
{
    return s_lan_commands_ready && s_lan_ready && s_ftm_ready && s_ftm_state == SERVICE_READY &&
           s_http_ready && cmd_server_state() == SERVICE_READY &&
           discovery_beacon_state() == SERVICE_READY && wifi_responder_ready();
}

void network_services_poll(void)
{
    wifi_connectivity_t connection = wifi_get_connectivity();
    const int64_t now = esp_timer_get_time();
    const bool usable = wifi_startup_ready() && node_config_identity_ready() &&
                        connection.associated && connection.ip_ready;
    /* Retry responder radio setup after every association, even before DHCP. */
    bool attempt = network_policy_attempt(&s_policy, now,
                                          wifi_startup_ready() && connection.associated);
    if (attempt) {
        (void)wifi_reconcile_responder();
        if (usable) {
            if (!s_lan_commands_ready) s_lan_commands_ready = lan_cmd_init();
            if (s_lan_commands_ready && !s_lan_ready) s_lan_ready = lan_coord_start();
            if (!s_ftm_ready) s_ftm_ready = ftm_sync_init();
            if (s_lan_ready && s_ftm_ready && s_ftm_state == SERVICE_STOPPED) {
                s_ftm_state = SERVICE_STARTING;
                if (xTaskCreatePinnedToCore(ftm_task, "ftm_sync", 8192, NULL, 5,
                                           NULL, FTMCS_CONTROL_CORE) != pdPASS) {
                    s_ftm_state = SERVICE_STOPPED;
                    ESP_LOGE(TAG, "FTM task creation failed; will retry");
                }
            }
            if (cmd_server_state() == SERVICE_STOPPED) (void)cmd_server_start();
            if (!s_http_ready) s_http_ready = ota_server_start();
            if (discovery_beacon_state() == SERVICE_STOPPED) (void)discovery_beacon_start();
        }
    }
    /* Start calls may block and connectivity can change during them. Credit
     * readiness only from a fresh post-start observation, never the old time. */
    wifi_connectivity_t observed = wifi_get_connectivity();
    bool observed_usable = wifi_startup_ready() && node_config_identity_ready() &&
                           observed.associated && observed.ip_ready;
    bool confirm = network_policy_update(&s_policy, esp_timer_get_time(), observed_usable,
                                         observed.generation, services_ready());
    if (confirm && attempt) {
        /* Re-read after starts and immediately before marking; task creation
         * alone is never readiness. Outages between polls change generation. */
        wifi_connectivity_t latest = wifi_get_connectivity();
        if (latest.associated && latest.ip_ready &&
            latest.generation == observed.generation && services_ready() &&
            ota_try_mark_running_app_valid()) s_policy.confirmed = true;
    }
}
