/*
 * wifi_setup.c -- Wi-Fi bring-up for the unified node image (server-hosted).
 *
 * Every node is a plain STA on the server's AP. The master/election roles are
 * gone: the FTM responder is a dedicated radio at the server, so all nodes
 * run identical initiator-side logic. Reconnect is unconditional and
 * exponential-backoff; there is no APSTA promotion path to fail.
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

#include "node_config.h"
#include "wifi_config.h"

static const char *TAG = "wifi_setup";

#define BIT_STA_JOINED   (1 << 1)
#define BIT_STA_FAIL     (1 << 2)

static EventGroupHandle_t s_eg;
static uint8_t s_sta_bssid[6];      /* server AP BSSID we joined */
static uint8_t s_sta_channel;       /* server AP channel         */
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
        ESP_LOGE(TAG, "could not schedule reconnect timer: %s",
                 esp_err_to_name(err));
    }
}

bool wifi_is_master(void) { return false; }

bool wifi_set_master(bool master)
{
    (void)master;
    return true; /* no node master anymore */
}

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base != WIFI_EVENT) return;

    if (id == WIFI_EVENT_STA_CONNECTED) {
        wifi_event_sta_connected_t *e = data;
        /* Retry accounting is per outage, not per boot. */
        s_retry = 0;
        if (s_reconnect_timer) esp_timer_stop(s_reconnect_timer);
        xEventGroupClearBits(s_eg, BIT_STA_FAIL);
        memcpy(s_sta_bssid, e->bssid, 6);
        s_sta_channel = e->channel;
        ESP_LOGI(TAG, "joined server AP ssid=%s bssid=" MACSTR " channel=%d",
                 e->ssid, MAC2STR(e->bssid), e->channel);
        xEventGroupSetBits(s_eg, BIT_STA_JOINED);
    } else if (id == WIFI_EVENT_STA_DISCONNECTED) {
        wifi_event_sta_disconnected_t *e = data;
        xEventGroupClearBits(s_eg, BIT_STA_JOINED);
        ESP_LOGW(TAG, "STA disconnected (reason=%d)", e->reason);
        schedule_reconnect();
    }
}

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

bool wifi_start(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    ESP_ERROR_CHECK(err);

    s_eg = xEventGroupCreate();
    s_retry = 0;
    node_config_init();
    wifi_config_init();

    /* Quiet the Wi-Fi layer so FTM session logs don't drown the console. */
    esp_log_level_set("wifi", ESP_LOG_ERROR);
    esp_log_level_set("wifi_init", ESP_LOG_ERROR);

    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());

    if (node_config_get_ftm_role() == 1) {
        esp_netif_create_default_wifi_ap();
    } else {
        esp_netif_create_default_wifi_sta();
    }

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

    if (node_config_get_ftm_role() == 1) {
        /* Designated responder: softAP + FTM responder on the same SSID/pass
         * initiator nodes already store. Initiators associate and range this
         * board's BSSID through the normal STA path — ftm_sync.c unchanged. */
        wifi_config_t ap = {0};
        char ssid[FTMCS_MAX_SSID_LEN];
        char pass[FTMCS_MAX_PASS_LEN];
        uint8_t ch = 0;
        if (wifi_config_get(ssid, pass, &ch)) {
            strlcpy((char *)ap.ap.ssid, ssid, sizeof(ap.ap.ssid));
            ap.ap.ssid_len = (uint8_t)strlen(ssid);
            if (pass[0] != '\0') {
                strlcpy((char *)ap.ap.password, pass, sizeof(ap.ap.password));
                ap.ap.authmode = WIFI_AUTH_WPA2_PSK;
            } else {
                ap.ap.authmode = WIFI_AUTH_OPEN;
            }
            ap.ap.channel = ch ? ch : 6;
            ap.ap.max_connection = 8;
            ap.ap.ftm_responder = true;
        } else {
            /* No stored credentials: open AP with the build-default name. */
            strlcpy((char *)ap.ap.ssid, CONFIG_FTMCS_STA_SSID, sizeof(ap.ap.ssid));
            ap.ap.ssid_len = (uint8_t)strlen(CONFIG_FTMCS_STA_SSID);
            ap.ap.channel = 6;
            ap.ap.max_connection = 8;
            ap.ap.ftm_responder = true;
        }
        ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_AP));
        ESP_ERROR_CHECK(esp_wifi_set_config(WIFI_IF_AP, &ap));
        ESP_ERROR_CHECK(esp_wifi_set_ps(WIFI_PS_NONE));
        ESP_ERROR_CHECK(esp_wifi_start());
        s_wifi_started = true;
        ESP_LOGW(TAG, "FTM RESPONDER: AP ssid=\"%s\" channel=%d ftm_responder=on",
                 ap.ap.ssid, ap.ap.channel);
        return true;
    }

    ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    config_sta();

    /* HT20 for predictable timing on the small fixed channel. */
    esp_wifi_set_bandwidth(WIFI_IF_STA, WIFI_BW_HT20);
    ESP_ERROR_CHECK(esp_wifi_set_ps(WIFI_PS_NONE));
    ESP_ERROR_CHECK(esp_wifi_start());
    s_wifi_started = true;
    s_retry = 0;
    schedule_reconnect();

    EventBits_t want = BIT_STA_JOINED;
    EventBits_t b = xEventGroupWaitBits(s_eg,
                                        BIT_STA_JOINED | BIT_STA_FAIL,
                                        pdFALSE, pdFALSE,
                                        30000 / portTICK_PERIOD_MS);
    ESP_LOGI(TAG, "node id=%u: joined server AP=%d (ch=%d)",
             node_config_get_id(), (b & BIT_STA_JOINED) != 0, s_sta_channel);
    return (b & want) == want;
}

void wifi_get_joined(uint8_t bssid_out[6], uint8_t *channel_out)
{
    if (bssid_out) memcpy(bssid_out, s_sta_bssid, 6);
    if (channel_out) *channel_out = s_sta_channel;
}
