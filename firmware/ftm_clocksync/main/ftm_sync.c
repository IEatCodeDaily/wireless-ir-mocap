/*
 * ftm_sync.c -- Wi-Fi FTM session orchestration (server-hosted responder).
 *
 * Every node is an FTM initiator. The responder is the server's dedicated
 * radio, which is the same AP the node's STA joined; its BSSID/channel comes
 * from the STA association itself (wifi_get_joined), echoed by the MLAN
 * announce for cross-checking. There is no node master.
 */
#include "ftm_sync.h"

#include <stdlib.h>
#include <string.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/task.h"

#include "clock_model.h"
#include "lan_coord.h"
#include "node_config.h"
#include "ota_server.h"
#include "telemetry.h"
#include "wifi_setup.h"

static const char *TAG = "ftm_sync";

#define BIT_REPORT  (1 << 0)
#define BIT_FAIL    (1 << 1)
#define SESSION_TIMEOUT_MS 8000

static EventGroupHandle_t s_eg;
static uint8_t  s_num_entries;
static uint32_t s_rtt_est_ns;
static uint32_t s_dist_est_cm;
static uint8_t  s_peer_mac[6];
static uint8_t  s_status;

static void on_ftm_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base != WIFI_EVENT || id != WIFI_EVENT_FTM_REPORT) return;

    const wifi_event_ftm_report_t *evt = data;
    s_num_entries = evt->ftm_report_num_entries;
    s_rtt_est_ns  = evt->rtt_est;
    s_dist_est_cm = evt->dist_est;
    s_status      = (uint8_t)evt->status;
    memcpy(s_peer_mac, evt->peer_mac, 6);

    if (evt->status == FTM_STATUS_SUCCESS) {
        xEventGroupSetBits(s_eg, BIT_REPORT);
    } else if (evt->status == FTM_STATUS_USER_TERM) {
        /* ignore */
    } else {
        ESP_LOGW(TAG, "FTM session failed, status=%d peer=" MACSTR,
                 evt->status, MAC2STR(evt->peer_mac));
        xEventGroupSetBits(s_eg, BIT_FAIL);
    }
}

void ftm_sync_init(void)
{
    s_eg = xEventGroupCreate();
    ESP_ERROR_CHECK(esp_event_handler_instance_register(
        WIFI_EVENT, WIFI_EVENT_FTM_REPORT, &on_ftm_event, NULL, NULL));
}

/* ---- initiator: pull report, build samples, fit model, log ---- */
static clock_model_t process_report(uint32_t session)
{
    if (s_num_entries == 0) {
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        return m;
    }

    int n = s_num_entries;
    wifi_ftm_report_entry_t *rep = malloc(sizeof(wifi_ftm_report_entry_t) * n);
    if (!rep) {
        ESP_LOGE(TAG, "alloc failure for %d report entries", n);
        esp_wifi_ftm_get_report(NULL, 0);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        return m;
    }
    memset(rep, 0, sizeof(wifi_ftm_report_entry_t) * n);
    if (esp_wifi_ftm_get_report(rep, n) != ESP_OK) {
        ESP_LOGE(TAG, "esp_wifi_ftm_get_report failed");
        free(rep);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        return m;
    }

    clock_sample_t *samples = malloc(sizeof(clock_sample_t) * n);
    if (!samples) {
        free(rep);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        return m;
    }
    int ngood = 0;
    for (int i = 0; i < n; i++) {
        uint64_t t1 = rep[i].t1, t2 = rep[i].t2, t3 = rep[i].t3, t4 = rep[i].t4;
        if (t1 == 0 || t2 == 0 || t3 == 0 || t4 == 0) continue;
        int64_t rtt_ps = (int64_t)((t4 - t1) - (t3 - t2));
        if (rtt_ps < 0) continue;
        uint64_t remote_ps = t1 + (uint64_t)(rtt_ps / 2);
        samples[ngood].remote_ps = remote_ps;
        samples[ngood].local_ps  = t2;
        samples[ngood].rtt_ps    = (int32_t)rtt_ps;
        samples[ngood].rssi      = rep[i].rssi;
        telemetry_frame(session, ngood, t1, t2, t3, t4,
                        (int32_t)rtt_ps, remote_ps, t2, rep[i].rssi);
        ngood++;
    }

    clock_model_t m = clock_model_add_session(samples, ngood);
    ESP_LOGI(TAG, "session %lu: frames=%d good=%d status=%d rtt_est=%luns "
             "dist=%lu.%02lum -> inliers=%lu resid_std=%.1fns drift=%.2fppm",
             (unsigned long)session, n, ngood, s_status,
             (unsigned long)s_rtt_est_ns,
             (unsigned long)(s_dist_est_cm / 100),
             (unsigned long)(s_dist_est_cm % 100),
             (unsigned long)m.n_inlier, m.resid_ns_std, m.drift_ppm);

    telemetry_session(session, &m);

    free(samples);
    free(rep);
    s_num_entries = 0;
    return m;
}

static void initiator_loop(void)
{
    /* Stagger session starts across nodes so bursts don't collide. */
#if CONFIG_FTMCS_FTM_SESSION_INTERVAL_MS > 0
    {
        int stagger_ms = (node_config_get_id() * CONFIG_FTMCS_FTM_SESSION_INTERVAL_MS) / 8;
        if (stagger_ms > 0) vTaskDelay(pdMS_TO_TICKS(stagger_ms));
    }
#endif

    uint32_t session = 0;
    while (1) {
        if (ota_server_uploading()) {
            vTaskDelay(pdMS_TO_TICKS(250));
            continue;
        }
        session++;
        xEventGroupClearBits(s_eg, BIT_REPORT | BIT_FAIL);

        uint8_t bssid[6];
        uint8_t channel = 0;
        lan_announce_t announce;
        if (!lan_coord_get_master(&announce)) {
            /* Never range the server hotspot: wait for the designated node's
             * responder BSSID announcement. */
            vTaskDelay(pdMS_TO_TICKS(2000));
            continue;
        }
        memcpy(bssid, announce.master_bssid, 6);
        channel = announce.channel;

        wifi_ftm_initiator_cfg_t cfg = {0};
        memcpy(cfg.resp_mac, bssid, 6);
        cfg.channel = channel;
        cfg.frm_count = CONFIG_FTMCS_FTM_FRM_COUNT;
        cfg.burst_period = CONFIG_FTMCS_FTM_BURST_PERIOD;
        cfg.use_get_report_api = true;

        esp_err_t e = esp_wifi_ftm_initiate_session(&cfg);
        if (e != ESP_OK) {
            ESP_LOGW(TAG, "initiate_session failed: %s", esp_err_to_name(e));
            vTaskDelay(pdMS_TO_TICKS(1000));
            continue;
        }

        EventBits_t bits = xEventGroupWaitBits(
            s_eg, BIT_REPORT | BIT_FAIL, pdTRUE, pdFALSE,
            pdMS_TO_TICKS(SESSION_TIMEOUT_MS));
        if (bits & BIT_REPORT) {
            process_report(session);
        } else {
            if (bits & BIT_FAIL) {
                ESP_LOGW(TAG, "session %lu reported failure", (unsigned long)session);
            } else {
                ESP_LOGW(TAG, "session %lu timed out; ending", (unsigned long)session);
                esp_wifi_ftm_end_session();
            }
            clock_model_t m = clock_model_get();
            telemetry_session(session, &m);
        }

        vTaskDelay(pdMS_TO_TICKS(CONFIG_FTMCS_FTM_SESSION_INTERVAL_MS));
    }
}

void ftm_sync_loop(void)
{
    initiator_loop();
}
