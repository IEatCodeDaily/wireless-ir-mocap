/*
 * ftm_sync.c -- Wi-Fi FTM session orchestration (server-hosted responder).
 *
 * Every node is an FTM initiator. The responder is the server's dedicated
 * radio, which is the same AP the node's STA joined; its BSSID/channel comes
 * from the STA association itself (wifi_get_joined), echoed by the MLAN
 * announce for cross-checking. There is no node master.
 */
#include "ftm_sync.h"
#include "ftm_clock_diag.h"
#include "lan_cmd.h"

#include <stdlib.h>
#include <string.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_wifi.h"
#include "esp_private/wifi.h"
#include "esp_timer.h"
#include "strobe_clock.h"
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
static uint32_t s_fit_peer_boot;
static uint8_t s_fit_peer[6];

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

bool ftm_sync_init(void)
{
    if (s_eg) return true;
    s_eg = xEventGroupCreate();
    if (!s_eg) return false;
    esp_err_t err = esp_event_handler_instance_register(
        WIFI_EVENT, WIFI_EVENT_FTM_REPORT, &on_ftm_event, NULL, NULL);
    if (err != ESP_OK) {
        vEventGroupDelete(s_eg);
        s_eg = NULL;
        ESP_LOGE(TAG, "FTM event handler registration failed: %s", esp_err_to_name(err));
        return false;
    }
    return true;
}

/* Snapshot publication does not log, allocate or modify the model. */
static void publish_report_diag(ftm_clock_diag_t *d, const clock_model_t *m)
{
    d->model=*m;
    d->published_us=esp_timer_get_time();
    ftm_clock_diag_publish(d);
}

/* ---- initiator: pull report, build samples, fit model, log ---- */
static clock_model_t process_report(uint32_t session)
{
    ftm_clock_diag_t diag={0};
    diag.session=session; diag.count=s_num_entries; diag.status=s_status;
    memcpy(diag.peer,s_peer_mac,6);
    diag.reason=FTM_DIAG_EMPTY;
    if (s_num_entries == 0) {
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        publish_report_diag(&diag,&m);
        return m;
    }

    int n = s_num_entries;
    wifi_ftm_report_entry_t *rep = malloc(sizeof(wifi_ftm_report_entry_t) * n);
    if (!rep) {
        diag.reason=FTM_DIAG_REPORT_ALLOC;
        ESP_LOGE(TAG, "alloc failure for %d report entries", n);
        esp_wifi_ftm_get_report(NULL, 0);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        publish_report_diag(&diag,&m);
        return m;
    }
    memset(rep, 0, sizeof(wifi_ftm_report_entry_t) * n);
    if (esp_wifi_ftm_get_report(rep, n) != ESP_OK) {
        diag.reason=FTM_DIAG_REPORT_READ;
        ESP_LOGE(TAG, "esp_wifi_ftm_get_report failed");
        free(rep);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        publish_report_diag(&diag,&m);
        return m;
    }

    const wifi_ftm_report_entry_t *last=&rep[n-1];
    diag.tuple_present=true; diag.index=(uint32_t)(n-1);
    diag.raw[0]=last->t1; diag.raw[1]=last->t2; diag.raw[2]=last->t3; diag.raw[3]=last->t4;
    diag.driver_rtt=last->rtt; diag.rssi=last->rssi;
    clock_sample_t *samples = malloc(sizeof(clock_sample_t) * n);
    if (!samples) {
        diag.reason=FTM_DIAG_SAMPLE_ALLOC;
        free(rep);
        s_num_entries = 0;
        clock_model_t m = clock_model_get();
        telemetry_session(session, &m);
        publish_report_diag(&diag,&m);
        return m;
    }
    uint64_t peer_us; uint32_t peer_boot;
    if(!lan_coord_get_clock_epoch_diagnostic(s_peer_mac,&peer_us,&peer_boot,
            &diag.peer_age_us,&diag.peer_age_valid)) {
        diag.reason=FTM_DIAG_NO_PEER_EPOCH;
        ESP_LOGW(TAG,"FTM fit deferred: no fresh responder rollover epoch");
        free(samples); free(rep); s_num_entries=0;
        clock_model_t m=clock_model_get();
        publish_report_diag(&diag,&m);
        return m;
    }
    diag.peer_epoch_valid=true; diag.peer_anchor_us=peer_us; diag.peer_boot=peer_boot;
    if(peer_boot!=s_fit_peer_boot || memcmp(s_fit_peer,s_peer_mac,6)) {
        clock_model_reset(); s_fit_peer_boot=peer_boot; memcpy(s_fit_peer,s_peer_mac,6);
    }
    diag.local_clock_present=true;
    diag.esp_before_us=esp_timer_get_time();
    diag.mac_raw=esp_wifi_internal_get_mac_clock_time();
    diag.esp_after_us=esp_timer_get_time();
    uint64_t local_us=(uint64_t)strobe_mac_extend(diag.mac_raw,(uint64_t)diag.esp_after_us);
    diag.local_anchor_us=local_us;
    int ngood = 0;
    for (int i = 0; i < n; i++) {
        uint64_t t1 = rep[i].t1, t2 = rep[i].t2, t3 = rep[i].t3, t4 = rep[i].t4;
        if (t1 == 0 || t2 == 0 || t3 == 0 || t4 == 0) {
            if(i==n-1) diag.reason=FTM_DIAG_ZERO;
            continue;
        }
        t1=strobe_ftm_extend(t1,peer_us*1000000ULL);
        t4=strobe_ftm_extend(t4,t1);
        t2=strobe_ftm_extend(t2,local_us*1000000ULL);
        t3=strobe_ftm_extend(t3,t2);
        int64_t rtt_ps = ((int64_t)t4-(int64_t)t1)-((int64_t)t3-(int64_t)t2);
        if(i==n-1) {
            diag.extensions_present=true;
            diag.extended[0]=t1; diag.extended[1]=t2; diag.extended[2]=t3; diag.extended[3]=t4;
            diag.computed_rtt_ps=rtt_ps;
            diag.reason=rtt_ps<0 ? FTM_DIAG_RTT_NEGATIVE :
                rtt_ps>INT32_MAX ? FTM_DIAG_RTT_LARGE : FTM_DIAG_ACCEPTED;
        }
        if (rtt_ps < 0 || rtt_ps>INT32_MAX) continue;
        uint64_t remote_ps = t1 + (uint64_t)(rtt_ps / 2);
        samples[ngood].remote_ps = remote_ps;
        samples[ngood].local_ps  = t2;
        samples[ngood].rtt_ps    = (int32_t)rtt_ps;
        samples[ngood].rssi      = rep[i].rssi;
        telemetry_frame(session, ngood, rep[i].t1, rep[i].t2, rep[i].t3, rep[i].t4,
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

    publish_report_diag(&diag,&m);
    telemetry_session(session, &m);

    free(samples);
    free(rep);
    s_num_entries = 0;
    return m;
}

/* Over-Wi-Fi debug: why each initiator round ended (printed by clockdiag). */
static volatile uint32_t s_n_no_master, s_n_init_fail, s_n_timeout, s_n_fail, s_n_report;
static volatile int32_t s_last_init_err, s_last_fail_status = -1;
static volatile int64_t s_last_round_us, s_last_report_us;
static uint32_t s_consecutive_fail;
int64_t ftm_sync_last_report_age_ms(void)
{
    return s_last_report_us ? (esp_timer_get_time() - s_last_report_us) / 1000 : -1;
}
void ftm_sync_print_loop_stats(void)
{
    printf("clockdiag loop rounds: report=%lu no_master=%lu init_fail=%lu (last_err=%ld) fail=%lu (last_status=%ld) timeout=%lu last_round_age_us=%lld\n",
           (unsigned long)s_n_report, (unsigned long)s_n_no_master, (unsigned long)s_n_init_fail, (long)s_last_init_err,
           (unsigned long)s_n_fail, (long)s_last_fail_status, (unsigned long)s_n_timeout,
           (long long)(s_last_round_us ? esp_timer_get_time() - s_last_round_us : -1));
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
        s_last_round_us = esp_timer_get_time();
        if (!lan_coord_get_master(&announce)) {
            s_n_no_master++;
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
            s_n_init_fail++; s_last_init_err = e;
            ESP_LOGW(TAG, "initiate_session failed: %s", esp_err_to_name(e));
            vTaskDelay(pdMS_TO_TICKS(1000));
            continue;
        }

        EventBits_t bits = xEventGroupWaitBits(
            s_eg, BIT_REPORT | BIT_FAIL, pdTRUE, pdFALSE,
            pdMS_TO_TICKS(SESSION_TIMEOUT_MS));
        if (bits & BIT_REPORT) {
            s_n_report++; s_consecutive_fail = 0; s_last_report_us = esp_timer_get_time();
            process_report(session);
        } else {
            if (bits & BIT_FAIL) {
                s_n_fail++; s_last_fail_status = s_status;
                ESP_LOGW(TAG, "session %lu reported failure", (unsigned long)session);
            } else {
                s_n_timeout++;
                ESP_LOGW(TAG, "session %lu timed out; ending", (unsigned long)session);
                esp_wifi_ftm_end_session();
            }
            /* Nudge the responder every 8 straight failures (~10-20 s). */
            if (++s_consecutive_fail % 8 == 0)
                lan_cmd_broadcast(LAN_CMD_FTM_KICK, 0, (uint16_t)s_consecutive_fail);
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
