/*
 * wifi_setup.c -- see wifi_setup.h.
 *
 * Runtime-role bring-up:
 *   master (node_id 0): WIFI_MODE_APSTA
 *       - STA joins the PC AP (CONFIG_FTMCS_STA_SSID/PASS/CHANNEL)
 *       - SoftAP on the SAME channel with ftm_responder=true (the FTM responder)
 *   initiator (node_id != 0): WIFI_MODE_STA, joins the PC AP only
 *
 * Both set WIFI_PS_NONE for low latency.
 */
#include "wifi_setup.h"

#include <string.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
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
#define MAX_JOIN_RETRY   15

static EventGroupHandle_t s_eg;
static uint8_t s_sta_bssid[6];      /* PC AP BSSID we joined            */
static uint8_t s_sta_channel;       /* PC AP channel                    */
static uint8_t s_ap_bssid[6];       /* our own SoftAP BSSID (master)    */
static bool    s_is_master = false;
static int     s_retry;

bool wifi_is_master(void) { return s_is_master; }

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (base != WIFI_EVENT) return;

    if (id == WIFI_EVENT_AP_START) {
        /* Read our own SoftAP BSSID so we can advertise it over ESP-NOW. */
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
        memcpy(s_sta_bssid, e->bssid, 6);
        s_sta_channel = e->channel;
        ESP_LOGI(TAG, "joined PC AP ssid=%s bssid=" MACSTR " channel=%d",
                 e->ssid, MAC2STR(e->bssid), e->channel);
        xEventGroupSetBits(s_eg, BIT_STA_JOINED);
    } else if (id == WIFI_EVENT_STA_DISCONNECTED) {
        wifi_event_sta_disconnected_t *e = data;
        xEventGroupClearBits(s_eg, BIT_STA_JOINED);
        if (s_retry < MAX_JOIN_RETRY) {
            s_retry++;
            ESP_LOGW(TAG, "STA disconnected (reason=%d), retry %d",
                     e->reason, s_retry);
            esp_wifi_connect();
        } else {
            ESP_LOGE(TAG, "STA giving up after %d retries (reason=%d)",
                     s_retry, e->reason);
            xEventGroupSetBits(s_eg, BIT_STA_FAIL);
        }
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
    strncpy((char *)sta.sta.ssid, ssid, sizeof(sta.sta.ssid) - 1);
    strncpy((char *)sta.sta.password, pass, sizeof(sta.sta.password) - 1);
    sta.sta.channel = ch;   /* 0 = scan all channels */
    sta.sta.scan_method = WIFI_ALL_CHANNEL_SCAN;
    sta.sta.bssid_set = false;
    sta.sta.sort_method = WIFI_CONNECT_AP_BY_SIGNAL;
    ESP_ERROR_CHECK(esp_wifi_set_config(WIFI_IF_STA, &sta));
}

/* Configure the SoftAP side (master only, FTM responder). In APSTA the AP
 * channel is locked to the STA's channel by the single radio; we set channel 0
 * here and it tracks the STA association automatically. */
static void config_master_ap(void)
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
    ESP_ERROR_CHECK(esp_wifi_set_config(WIFI_IF_AP, &ap));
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
    s_is_master = (node_config_get_id() == 0);

    /* Quiet the Wi-Fi layer so FTM session logs don't drown the console. */
    esp_log_level_set("wifi", ESP_LOG_ERROR);
    esp_log_level_set("wifi_init", ESP_LOG_ERROR);

    ESP_ERROR_CHECK(esp_netif_init());
    ESP_ERROR_CHECK(esp_event_loop_create_default());

    /* Create netifs for whichever interfaces we use. */
    esp_netif_create_default_wifi_sta();
    if (s_is_master) {
        esp_netif_create_default_wifi_ap();
    }

    wifi_init_config_t wic = WIFI_INIT_CONFIG_DEFAULT();
    wic.static_rx_buf_num = 16;   /* larger RX pool for back-to-back FTM frames */
    ESP_ERROR_CHECK(esp_wifi_init(&wic));

    ESP_ERROR_CHECK(esp_event_handler_instance_register(
        WIFI_EVENT, ESP_EVENT_ANY_ID, &on_event, NULL, NULL));

    /* Mode + config. Master uses APSTA; initiators are STA-only. */
    if (s_is_master) {
        ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_APSTA));
        config_master_ap();
    } else {
        ESP_ERROR_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    }
    config_sta();

    /* HT20 for predictable timing on the small fixed channel. */
    esp_wifi_set_bandwidth(WIFI_IF_STA, WIFI_BW_HT20);
    if (s_is_master) {
        esp_wifi_set_bandwidth(WIFI_IF_AP, WIFI_BW_HT20);
    }
    ESP_ERROR_CHECK(esp_wifi_set_ps(WIFI_PS_NONE));
    ESP_ERROR_CHECK(esp_wifi_start());
    ESP_ERROR_CHECK(esp_wifi_connect());

    /* Wait specifically for the STA to join the PC AP (both roles need it).
     * NOTE: xEventGroupWaitBits must wait-for-ALL=false here so it returns on
     * EITHER join or failure; the AP-up bit is NOT in the wait mask because on
     * the master it fires in ~10ms and would short-circuit the wait before the
     * STA has had a chance to associate. */
    EventBits_t want = BIT_STA_JOINED | (s_is_master ? BIT_AP_UP : 0);
    EventBits_t b = xEventGroupWaitBits(s_eg,
                                        BIT_STA_JOINED | BIT_STA_FAIL,
                                        pdFALSE, pdFALSE,
                                        30000 / portTICK_PERIOD_MS);
    /* If we're the master, also confirm the SoftAP came up (it almost certainly
     * already did; this is a no-op check in practice). */
    if (s_is_master && (b & BIT_STA_JOINED) && !(b & BIT_AP_UP)) {
        b |= xEventGroupWaitBits(s_eg, BIT_AP_UP, pdFALSE, pdTRUE,
                                 5000 / portTICK_PERIOD_MS);
    }
    if (s_is_master) {
        ESP_LOGI(TAG, "MASTER: STA joined=%d SoftAP up=%d (master AP ssid=%s, ch=%d)",
                 (b & BIT_STA_JOINED) != 0, (b & BIT_AP_UP) != 0,
                 CONFIG_FTMCS_MASTER_SOFTAP_SSID, s_sta_channel);
    } else {
        ESP_LOGI(TAG, "INITIATOR id=%u: joined PC AP=%d (ch=%d)",
                 node_config_get_id(), (b & BIT_STA_JOINED) != 0, s_sta_channel);
    }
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
