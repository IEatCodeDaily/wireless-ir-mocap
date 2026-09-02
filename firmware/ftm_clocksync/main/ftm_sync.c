/*
 * ftm_sync.c -- see ftm_sync.h.
 *
 * Runtime dispatch:
 *   master (wifi_is_master())    -> master_loop() (responder + idle)
 *   initiator                    -> initiator_loop() (targets mesh master BSSID)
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

/* Resolve the FTM target: the master's SoftAP BSSID learned via LAN UDP.
 * Returns true if the master announce has been received (bssid_out / channel_out
 * valid). Returns false if we're still waiting: the caller must NOT initiate
 * against the PC-AP in that case -- the PC hotspot is not an FTM responder, so
 * initiating against its BSSID just produces endless status=3 failures. Wait
 * for the real announce instead. */
static bool resolve_master_target(uint8_t bssid_out[6], uint8_t *channel_out)
{
    lan_announce_t ann;
    if (lan_coord_get_master(&ann)) {
        memcpy(bssid_out, ann.master_bssid, 6);
        if (channel_out) *channel_out = ann.channel;
        return true;
    }
    return false;
}

static void initiator_loop(void)
{
    /* Stagger session starts across initiators so multiple initiators don't
     * collide on the shared channel. */
#if CONFIG_FTMCS_FTM_SESSION_INTERVAL_MS > 0
    {
        int stagger_ms = (node_config_get_id() * CONFIG_FTMCS_FTM_SESSION_INTERVAL_MS) / 8;
        if (stagger_ms > 0) vTaskDelay(pdMS_TO_TICKS(stagger_ms));
    }
#endif

    uint32_t session = 0;
    uint8_t  last_target[6] = {0};
    while (!wifi_is_master()) {
        if (ota_server_uploading()) {
            vTaskDelay(pdMS_TO_TICKS(250));
            continue;
        }
        session++;
        xEventGroupClearBits(s_eg, BIT_REPORT | BIT_FAIL);

        uint8_t bssid[6];
        uint8_t channel = 0;
        if (!resolve_master_target(bssid, &channel)) {
            /* No master announce yet. It may be unreachable or the AP may be
             * isolating clients while Studio's relay is offline. Never FTM
             * the PC hotspot itself; wait for the real responder. */
            static int wait_n = 0;
            if (++wait_n % 5 == 1) {
                ESP_LOGI(TAG, "initiator %u: waiting for master announce...",
                         node_config_get_id());
            }
            vTaskDelay(pdMS_TO_TICKS(2000));
            continue;
        }

        wifi_ftm_initiator_cfg_t cfg = {0};
        memcpy(cfg.resp_mac, bssid, 6);
        cfg.channel = channel;
        cfg.frm_count = CONFIG_FTMCS_FTM_FRM_COUNT;
        cfg.burst_period = CONFIG_FTMCS_FTM_BURST_PERIOD;
        cfg.use_get_report_api = true;

        if (memcmp(bssid, last_target, 6) != 0) {
            ESP_LOGI(TAG, "initiator %u: FTM target=" MACSTR " ch=%d frm=%d bp=%d",
                     node_config_get_id(), MAC2STR(bssid), channel,
                     cfg.frm_count, cfg.burst_period);
            memcpy(last_target, bssid, 6);
        }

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

static void master_loop(void)
{
    /* Optional responder calibration offset (cm). 0 = use as-is. */
    esp_wifi_ftm_resp_set_offset(0);
    ESP_LOGI(TAG, "master: FTM responder active on SoftAP \"%s\"; idling as clock reference",
             CONFIG_FTMCS_MASTER_SOFTAP_SSID);
    /* The responder is driven entirely by the Wi-Fi layer responding to
     * initiators; nothing for us to do but keep the task alive. */
    while (wifi_is_master()) {
        vTaskDelay(pdMS_TO_TICKS(500));
    }
}

void ftm_sync_loop(void)
{
    while (1) {
        if (wifi_is_master()) master_loop();
        else initiator_loop();
        vTaskDelay(pdMS_TO_TICKS(100));
    }
}
