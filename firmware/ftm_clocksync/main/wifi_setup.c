/*
 * wifi_setup.c -- see wifi_setup.h.
 *
 * Every node starts as a STA. lan_coord elects the lowest live node id and
 * calls wifi_set_master() to promote/demote APSTA + FTM responder at runtime.
 *
 * Both set WIFI_PS_NONE for low latency.
 */
#include "wifi_setup.h"

#include <string.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "nvs_flash.h"

/* node_config is needed to learn the runtime role (id 0 == master) before we
 * bring Wi-Fi up. Its init reads NVS, which we initialise just above. */
#include "node_config.h"
#include "wifi_config.h"

static const char *TAG = "wifi_setup";

#define BIT_AP_UP        (1 << 0)
#define BIT_STA_JOINED   (1 << 1)
#define BIT_STA_FAIL     (1 << 2)

static EventGroupHandle_t s_eg;
static uint8_t s_sta_bssid[6];      /* PC AP BSSID we joined            */
static uint8_t s_sta_channel;       /* PC AP channel                    */
static uint8_t s_ap_bssid[6];       /* our own SoftAP BSSID (master)    */
static volatile bool s_is_master = false;
static bool    s_wifi_started = false;
static int     s_retry;
static esp_timer_handle_t s_reconnect_timer;

static void schedule_reconnect(void);

static void reconnect_timer_cb(void *arg)
{
    (void)arg;
    esp_err_t err = esp_wifi_connect();
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_wifi_connect failed (%s); keeping reconnect loop alive",
                 esp_err_to_name(err));
        schedule_reconnect();
    }
}

static void schedule_reconnect(void)
{
    s_retry++;
    uint32_t shift = (uint32_t)(s_retry > 5 ? 4 : s_retry - 1);
    uint64_t delay_us = 250000ULL << shift; /* 250 ms .. 4 s */
    if (delay_us > 5000000ULL) delay_us = 5000000ULL;
    if (s_retry == 1 || (s_retry % 10) == 0) {
        ESP_LOGW(TAG, "scheduling STA reconnect attempt %d in %llu ms",
                 s_retry, (unsigned long long)(delay_us / 1000ULL));
    }
    if (!s_reconnect_timer) return;
    esp_timer_stop(s_reconnect_timer);
    esp_err_t err = esp_timer_start_once(s_reconnect_timer, delay_us);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "could not schedule reconnect timer: %s", esp_err_to_name(err));
    }
}

bool wifi_is_master(void) { return s_is_master; }

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base != WIFI_EVENT) return;

    if (id == WIFI_EVENT_AP_START) {
        /* Read our own SoftAP BSSID so we can advertise it over LAN UDP. */
        if (esp_wifi_get_mac(WIFI_IF_AP, s_ap_bssid) == ESP_OK) {
            ESP_LOGI(TAG, "master SoftAP up, BSSID=" MACSTR " (FTM responder ready)",
                     MAC2STR(s_ap_bssid));
        } else {
            ESP_LOGI(TAG, "master SoftAP up (FTM responder ready)");
        }
        xEventGroupSetBits(s_eg, BIT_AP_UP);
    } else if (id == WIFI_EVENT_AP_STACONNECTED) {
        wifi_event_ap_staconnected_t *e = data;
        ESP_LOGI(TAG, "initiator joined our SoftAP: mac=" MACSTR " aid=%d",
                 MAC2STR(e->mac), e->aid);
    } else if (id == WIFI_EVENT_STA_CONNECTED) {
        wifi_event_sta_connected_t *e = data;
        /* Retry accounting is per outage, not per boot. Without this reset,
         * harmless hotspot/service cycles eventually exhausted a lifetime
         * budget and left an otherwise healthy node offline forever. */
        s_retry = 0;
        if (s_reconnect_timer) esp_timer_stop(s_reconnect_timer);
        xEventGroupClearBits(s_eg, BIT_STA_FAIL);
        memcpy(s_sta_bssid, e->bssid, 6);
        s_sta_channel = e->channel;
        ESP_LOGI(TAG, "joined PC AP ssid=%s bssid=" MACSTR " channel=%d",
                 e->ssid, MAC2STR(e->bssid), e->channel);
        xEventGroupSetBits(s_eg, BIT_STA_JOINED);
    } else if (id == WIFI_EVENT_STA_DISCONNECTED) {
        wifi_event_sta_disconnected_t *e = data;
        xEventGroupClearBits(s_eg, BIT_STA_JOINED);
        ESP_LOGW(TAG, "STA disconnected (reason=%d)", e->reason);
        /* This is an unattended capture appliance. Never permanently give up
         * after a finite number of AP outages, and do not rely on another
         * disconnect event if esp_wifi_connect itself rejects an attempt. */
        schedule_reconnect();
    }
}

/* Configure the STA side (joins the PC AP). Used by both roles. Credentials
 * come from wifi_config (NVS-configured via `wifi <ssid> <pass>`). */
static void config_sta(void)
{
    char ssid[FTMCS_MAX_SSID_LEN];
    char pass[FTMCS_MAX_PASS_LEN];
    uint8_t ch;
    if (!wifi_config_get(ssid, pass, &ch)) {
        ESP_LOGW(TAG, "no Wi-Fi credentials configured; run `wifi <ssid> <pass>`");
        return;
    }
    wifi_config_t sta = {0};
    strlcpy((char *)sta.sta.ssid, ssid, sizeof(sta.sta.ssid));
    strlcpy((char *)sta.sta.password, pass, sizeof(sta.sta.password));
    sta.sta.channel = ch;   /* 0 = scan all channels */
    sta.sta.scan_method = WIFI_ALL_CHANNEL_SCAN;
    sta.sta.bssid_set = false;
    sta.sta.sort_method = WIFI_CONNECT_AP_BY_SIGNAL;
    ESP_ERROR_CHECK(esp_wifi_set_config(WIFI_IF_STA, &sta));
}

/* Configure the SoftAP side (master only, FTM responder). In APSTA the AP
 * channel is locked to the STA's channel by the single radio; we set channel 0
 * here and it tracks the STA association automatically. */
static bool config_master_ap(void)
{
    wifi_config_t ap = {0};
    strncpy((char *)ap.ap.ssid, CONFIG_FTMCS_MASTER_SOFTAP_SSID, sizeof(ap.ap.ssid) - 1);
    /* No password on the FTM-responder AP: it carries no data, only FTM frames,
     * and OPEN avoids WPA handshake overhead during ranging. */
    ap.ap.authmode = WIFI_AUTH_OPEN;
    ap.ap.channel = 0;                 /* tracks the STA's channel (single radio) */
    ap.ap.max_connection = 8;          /* up to 8 initiator nodes        */
    ap.ap.beacon_interval = 100;
    ap.ap.ssid_hidden = 0;
    ap.ap.ftm_responder = true;        /* <-- this makes us the FTM master */
    esp_err_t err = esp_wifi_set_config(WIFI_IF_AP, &ap);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "could not configure FTM responder SoftAP: %s",
                 esp_err_to_name(err));
        return false;
    }
    return true;
}

bool wifi_set_master(bool master)
{
    if (!s_wifi_started) return false;
    if (master == s_is_master) return true;

    if (master) {
        ESP_LOGI(TAG, "election: promoting node %u to master", node_config_get_id());
        s_is_master = true;
        if (esp_wifi_set_mode(WIFI_MODE_APSTA) != ESP_OK) goto promote_fail;
        /* Promotion is an availability optimization, not a boot invariant.
         * During a rolling v4 -> v5 OTA, a v5 initiator cannot hear the old
         * coordination protocol and may temporarily elect itself. Never turn
         * a recoverable AP configuration failure into ESP_ERROR_CHECK abort +
         * OTA rollback; remain a healthy STA so Studio can verify/retry. */
        if (!config_master_ap()) {
            esp_wifi_set_mode(WIFI_MODE_STA);
            goto promote_fail;
        }
        esp_wifi_set_bandwidth(WIFI_IF_AP, WIFI_BW_HT20);
        return true;
promote_fail:
        s_is_master = false;
        ESP_LOGE(TAG, "could not promote to APSTA master");
        return false;
    }

    ESP_LOGI(TAG, "election: demoting node %u to initiator", node_config_get_id());
    s_is_master = false;
    memset(s_ap_bssid, 0, sizeof(s_ap_bssid));
    xEventGroupClearBits(s_eg, BIT_AP_UP);
    if (esp_wifi_set_mode(WIFI_MODE_STA) != ESP_OK) {
        ESP_LOGE(TAG, "could not demote to STA mode");
        return false;
    }
    return true;
}

bool wifi_start(void)
{
    /* NVS is required by the Wi-Fi driver (and by node_config). */
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    ESP_ERROR_CHECK(err);

    s_eg = xEventGroupCreate();
    s_retry = 0;
    /* Load the runtime node id + Wi-Fi creds now that NVS is up, so we know
     * our role and which AP to join before bringing Wi-Fi up. */
    node_config_init();
    wifi_config_init();
    s_is_master = false;

    /* Quiet the Wi-Fi layer so FTM session logs don't drown the console. */
    esp_log_level_set("wifi", ESP_LOG_ERROR);
    esp_log_level_set("wifi_init", ESP_LOG_ERROR);

    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());

    /* Create both netifs once; election switches the active Wi-Fi mode later. */
    esp_netif_create_default_wifi_sta();
    esp_netif_create_default_wifi_ap();

    wifi_init_config_t wic = WIFI_INIT_CONFIG_DEFAULT();
    wic.static_rx_buf_num = 16;   /* larger RX pool for back-to-back FTM frames */
    ESP_ERROR_CHECK(esp_wifi_init(&wic));
    const esp_timer_create_args_t reconnect_args = {
        .callback = reconnect_timer_cb,
        .name = "wifi_rejoin",
    };
    ESP_ERROR_CHECK(esp_timer_create(&reconnect_args, &s_reconnect_timer));

    ESP_ERROR_CHECK(esp_event_handler_instance_register(
        WIFI_EVENT, ESP_EVENT_ANY_ID, &on_event, NULL, NULL));

    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    config_sta();

    /* HT20 for predictable timing on the small fixed channel. */
    esp_wifi_set_bandwidth(WIFI_IF_STA, WIFI_BW_HT20);
    ESP_ERROR_CHECK(esp_wifi_set_ps(WIFI_PS_NONE));
    ESP_ERROR_CHECK(esp_wifi_start());
    s_wifi_started = true;
    s_retry = 0;
    schedule_reconnect();

    /* Wait specifically for the STA to join the PC AP (both roles need it).
     * NOTE: xEventGroupWaitBits must wait-for-ALL=false here so it returns on
     * EITHER join or failure; the AP-up bit is NOT in the wait mask because on
     * the master it fires in ~10ms and would short-circuit the wait before the
     * STA has had a chance to associate. */
    EventBits_t want = BIT_STA_JOINED;
    EventBits_t b = xEventGroupWaitBits(s_eg,
                                        BIT_STA_JOINED | BIT_STA_FAIL,
                                        pdFALSE, pdFALSE,
                                        30000 / portTICK_PERIOD_MS);
    ESP_LOGI(TAG, "candidate id=%u: joined PC AP=%d (ch=%d); awaiting election",
             node_config_get_id(), (b & BIT_STA_JOINED) != 0, s_sta_channel);
    return (b & want) == want;
}

void wifi_get_joined(uint8_t bssid_out[6], uint8_t *channel_out)
{
    if (bssid_out) memcpy(bssid_out, s_sta_bssid, 6);
    if (channel_out) *channel_out = s_sta_channel;
}

void wifi_get_master_ap_bssid(uint8_t bssid_out[6])
{
    if (bssid_out) memcpy(bssid_out, s_ap_bssid, 6);
}
