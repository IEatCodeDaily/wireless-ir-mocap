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
#include <stdatomic.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_timer.h"
#include "esp_system.h"
#include "esp_wifi.h"
#include "esp_wifi_default.h"
#include "esp_netif_defaults.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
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
static uint8_t s_responder_bssid[6];
static bool s_start_attempted;
static atomic_bool s_stack_ready;
static atomic_bool s_startup_ready;
static esp_netif_t *s_sta_netif;
static esp_netif_t *s_ap_netif;
static portMUX_TYPE s_connectivity_lock = portMUX_INITIALIZER_UNLOCKED;
static wifi_connectivity_t s_connectivity;
static uint32_t s_ip_address;
static uint32_t s_responder_generation;
static bool s_responder_ready;
static int     s_retry;
static esp_timer_handle_t s_reconnect_timer;

static bool schedule_reconnect(void);

static void reconnect_timer_cb(void *arg)
{
    (void)arg;
    if (!s_startup_ready) return;
    esp_err_t err = esp_wifi_connect();
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_wifi_connect failed (%s); keeping reconnect loop alive",
                 esp_err_to_name(err));
        schedule_reconnect();
    }
}

static bool schedule_reconnect(void)
{
    if (!s_startup_ready || !s_reconnect_timer) return false;
    s_retry++;
    uint32_t shift = (uint32_t)(s_retry > 5 ? 4 : s_retry - 1);
    uint64_t delay_us = 250000ULL << shift; /* 250 ms .. 4 s */
    if (delay_us > 5000000ULL) delay_us = 5000000ULL;
    if (s_retry == 1 || (s_retry % 10) == 0) {
        ESP_LOGW(TAG, "scheduling STA reconnect attempt %d in %llu ms",
                 s_retry, (unsigned long long)(delay_us / 1000ULL));
    }
    esp_timer_stop(s_reconnect_timer);
    esp_err_t err = esp_timer_start_once(s_reconnect_timer, delay_us);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "could not schedule reconnect timer: %s",
                 esp_err_to_name(err));
    }
    return err == ESP_OK;
}

bool wifi_network_stack_ready(void) { return s_stack_ready; }
bool wifi_startup_ready(void) { return s_startup_ready; }

bool wifi_is_master(void) { return node_config_get_ftm_role() == 1; }

bool wifi_set_master(bool master)
{
    (void)master;
    return true; /* no node master anymore */
}

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    if (!s_startup_ready) return;
    if (base == IP_EVENT) {
        if (id == IP_EVENT_STA_GOT_IP) {
            ip_event_got_ip_t *e = data;
            if (!e || e->esp_netif != s_sta_netif) return;
            taskENTER_CRITICAL(&s_connectivity_lock);
            if (s_connectivity.associated) {
                if (!s_connectivity.ip_ready || s_ip_address != e->ip_info.ip.addr)
                    ++s_connectivity.generation;
                s_ip_address = e->ip_info.ip.addr;
                s_connectivity.ip_ready = s_ip_address != 0;
            }
            taskEXIT_CRITICAL(&s_connectivity_lock);
        } else if (id == IP_EVENT_STA_LOST_IP) {
            taskENTER_CRITICAL(&s_connectivity_lock);
            if (s_connectivity.ip_ready) ++s_connectivity.generation;
            s_connectivity.ip_ready = false;
            s_ip_address = 0;
            taskEXIT_CRITICAL(&s_connectivity_lock);
        }
        return;
    }
    if (base != WIFI_EVENT) return;

    if (id == WIFI_EVENT_STA_CONNECTED) {
        wifi_event_sta_connected_t *e = data;
        /* Retry accounting is per outage, not per boot. */
        s_retry = 0;
        if (s_reconnect_timer) esp_timer_stop(s_reconnect_timer);
        xEventGroupClearBits(s_eg, BIT_STA_FAIL);
        taskENTER_CRITICAL(&s_connectivity_lock);
        memcpy(s_sta_bssid, e->bssid, 6);
        s_sta_channel = e->channel;
        s_connectivity.associated = true;
        s_connectivity.ip_ready = false;
        s_connectivity.channel = e->channel;
        ++s_connectivity.generation;
        ++s_connectivity.association_generation;
        s_responder_ready = false;
        taskEXIT_CRITICAL(&s_connectivity_lock);
        ESP_LOGI(TAG, "joined server AP ssid=%s bssid=" MACSTR " channel=%d",
                 e->ssid, MAC2STR(e->bssid), e->channel);
        xEventGroupSetBits(s_eg, BIT_STA_JOINED);
    } else if (id == WIFI_EVENT_STA_DISCONNECTED) {
        wifi_event_sta_disconnected_t *e = data;
        xEventGroupClearBits(s_eg, BIT_STA_JOINED);
        taskENTER_CRITICAL(&s_connectivity_lock);
        s_connectivity.associated = false;
        s_connectivity.ip_ready = false;
        ++s_connectivity.generation;
        s_responder_ready = false;
        memset(s_sta_bssid, 0, sizeof(s_sta_bssid));
        s_sta_channel = 0;
        taskEXIT_CRITICAL(&s_connectivity_lock);
        ESP_LOGW(TAG, "STA disconnected (reason=%d)", e->reason);
        schedule_reconnect();
    }
}

/* ESP_ERROR_CHECK discards failures under this release build's NDEBUG.
 * Explicit checks keep partially initialized networking out of socket users. */
static bool startup_check(esp_err_t err, const char *stage)
{
    if (err == ESP_OK) return true;
    ESP_LOGE(TAG, "%s failed: %s", stage, esp_err_to_name(err));
    return false;
}
#define WIFI_START_CHECK(call) do { if (!startup_check((call), #call)) goto fatal; } while (0)

static bool config_sta(void)
{
    char ssid[FTMCS_MAX_SSID_LEN];
    char pass[FTMCS_MAX_PASS_LEN];
    uint8_t ch;
    if (!wifi_config_get(ssid, pass, &ch)) {
        ESP_LOGW(TAG, "no Wi-Fi credentials configured; run `wifi <ssid> <pass>`");
        return true; /* Initialized radio may remain offline until restart. */
    }
    wifi_config_t sta = {0};
    strlcpy((char *)sta.sta.ssid, ssid, sizeof(sta.sta.ssid));
    strlcpy((char *)sta.sta.password, pass, sizeof(sta.sta.password));
    sta.sta.channel = ch;   /* 0 = scan all channels */
    sta.sta.scan_method = WIFI_ALL_CHANNEL_SCAN;
    sta.sta.bssid_set = false;
    sta.sta.sort_method = WIFI_CONNECT_AP_BY_SIGNAL;
    return startup_check(esp_wifi_set_config(WIFI_IF_STA, &sta), "STA configuration");
}

bool wifi_start(void)
{
    /* A failed attempt may retain driver/event-loop objects. Do not register
     * duplicates or retry partially initialized resources in this boot. */
    if (s_start_attempted) {
        ESP_LOGE(TAG, "Wi-Fi startup already attempted; restart required");
        return false;
    }
    s_start_attempted = true;
    esp_err_t err = nvs_flash_init();
    /* Never erase identity/credentials on initialization failure. Even a
     * full or newer-version NVS partition needs explicit recovery; erasing
     * and seeding the shared build default can impersonate another node. */
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "NVS initialization failed: %s; Wi-Fi disabled", esp_err_to_name(err));
        return false;
    }
    err = node_config_init();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "node identity unavailable: %s; Wi-Fi disabled", esp_err_to_name(err));
        return false;
    }
    s_eg = xEventGroupCreate();
    if (!s_eg) { ESP_LOGE(TAG, "Wi-Fi event group allocation failed"); goto fatal; }
    s_retry = 0;
    wifi_config_init();

    /* Quiet the Wi-Fi layer so FTM session logs don't drown the console. */
    esp_log_level_set("wifi", ESP_LOG_ERROR);
    esp_log_level_set("wifi_init", ESP_LOG_ERROR);

    WIFI_START_CHECK(esp_netif_init());
    WIFI_START_CHECK(esp_event_loop_create_default());
    s_stack_ready = true;

    /* Public primitives expose errors hidden by the default helpers' asserts. */
    esp_netif_config_t sta_netif_config = ESP_NETIF_DEFAULT_WIFI_STA();
    s_sta_netif = esp_netif_new(&sta_netif_config);
    if (!s_sta_netif) { ESP_LOGE(TAG, "STA netif allocation failed"); goto fatal; }
    WIFI_START_CHECK(esp_netif_attach_wifi_station(s_sta_netif));
    WIFI_START_CHECK(esp_wifi_set_default_wifi_sta_handlers());
    if (node_config_get_ftm_role() == 1) {
        esp_netif_config_t ap_netif_config = ESP_NETIF_DEFAULT_WIFI_AP();
        s_ap_netif = esp_netif_new(&ap_netif_config);
        if (!s_ap_netif) { ESP_LOGE(TAG, "AP netif allocation failed"); goto fatal; }
        WIFI_START_CHECK(esp_netif_attach_wifi_ap(s_ap_netif));
        WIFI_START_CHECK(esp_wifi_set_default_wifi_ap_handlers());
    }

    wifi_init_config_t wic = WIFI_INIT_CONFIG_DEFAULT();
    wic.static_rx_buf_num = 16;   /* larger RX pool for back-to-back FTM frames */
    WIFI_START_CHECK(esp_wifi_init(&wic));
    const esp_timer_create_args_t reconnect_args = {
        .callback = reconnect_timer_cb,
        .name = "wifi_rejoin",
    };
    WIFI_START_CHECK(esp_timer_create(&reconnect_args, &s_reconnect_timer));

    WIFI_START_CHECK(esp_event_handler_instance_register(
        WIFI_EVENT, ESP_EVENT_ANY_ID, &on_event, NULL, NULL));
    WIFI_START_CHECK(esp_event_handler_instance_register(
        IP_EVENT, ESP_EVENT_ANY_ID, &on_event, NULL, NULL));

    /* Every node joins the server hotspot first. The designated responder only
     * adds its radio-only AP after the STA channel is established. */
    WIFI_START_CHECK(esp_wifi_set_mode(WIFI_MODE_STA));
    if (!config_sta()) goto fatal;
    WIFI_START_CHECK(esp_wifi_set_bandwidth(WIFI_IF_STA, WIFI_BW_HT20));
    WIFI_START_CHECK(esp_wifi_set_ps(WIFI_PS_NONE));
    WIFI_START_CHECK(esp_wifi_start());
    /* No connect is scheduled until this limit is applied. Restore the tested
     * power after every reboot instead of waiting for a host-side command. */
    WIFI_START_CHECK(esp_wifi_set_max_tx_power(CONFIG_FTMCS_WIFI_BOOT_TX_POWER));
    int8_t boot_power = 0;
    WIFI_START_CHECK(esp_wifi_get_max_tx_power(&boot_power));
    ESP_LOGI(TAG, "boot radio limit: requested_quarter_dbm=%d effective_quarter_dbm=%d",
             CONFIG_FTMCS_WIFI_BOOT_TX_POWER, (int)boot_power);
    s_startup_ready = true;
    s_retry = 0;
    if (!schedule_reconnect()) goto fatal;

    EventBits_t want = BIT_STA_JOINED;
    EventBits_t b = xEventGroupWaitBits(s_eg,
                                        BIT_STA_JOINED | BIT_STA_FAIL,
                                        pdFALSE, pdFALSE,
                                        30000 / portTICK_PERIOD_MS);
    ESP_LOGI(TAG, "node id=%u: joined server AP=%d (ch=%d)",
             node_config_get_id(), (b & BIT_STA_JOINED) != 0, s_sta_channel);
    return (b & want) == want;

fatal:
    /* Deliberate fail-stop: retain partial objects for this boot, suppress
     * callbacks/reconnect, and require restart rather than retrying init.
     * No normal socket/FTM startup is permitted by app_main after this path. */
    s_startup_ready = false;
    if (s_reconnect_timer) esp_timer_stop(s_reconnect_timer);
    ESP_LOGE(TAG, "network startup incomplete; console recovery only, restart required");
    return false;
}
#undef WIFI_START_CHECK

wifi_connectivity_t wifi_get_connectivity(void)
{
    taskENTER_CRITICAL(&s_connectivity_lock);
    wifi_connectivity_t value = s_connectivity;
    taskEXIT_CRITICAL(&s_connectivity_lock);
    return value;
}

bool wifi_responder_ready(void)
{
    if (node_config_get_ftm_role() != 1) return true;
    taskENTER_CRITICAL(&s_connectivity_lock);
    bool ready = s_responder_ready && s_connectivity.associated &&
                 s_responder_generation == s_connectivity.association_generation;
    taskEXIT_CRITICAL(&s_connectivity_lock);
    return ready;
}

bool wifi_get_responder_info(uint8_t bssid_out[6], uint8_t *channel_out)
{
    taskENTER_CRITICAL(&s_connectivity_lock);
    bool ready = s_responder_ready && s_connectivity.associated &&
                 s_responder_generation == s_connectivity.association_generation;
    if (ready) {
        if (bssid_out) memcpy(bssid_out, s_responder_bssid, 6);
        if (channel_out) *channel_out = s_connectivity.channel;
    }
    taskEXIT_CRITICAL(&s_connectivity_lock);
    return ready;
}

static uint32_t s_rearm_count;
uint32_t wifi_rearm_count(void) { return s_rearm_count; }

/* Measured 2026-09-24: the responder stopped answering one initiator
 * (FTM_STATUS_NO_RESPONSE on every round) while still serving the others;
 * only a responder reboot cleared it. Re-arming the AP FTM responder is the
 * lightest reset of that driver state.
 * Measured 2026-09-28: re-arms alone did not clear it (rearms=51, every
 * initiator reference_stale); a responder restart did. So escalate: 4 re-arms
 * from 2+ nodes with no quiet 2 min in between restart the responder (~5 s outage
 * vs a fleet with no clock). */
void wifi_rearm_responder(uint8_t requester)
{
    static int64_t s_last_rearm_us;
    if (node_config_get_ftm_role() != 1 || !wifi_responder_ready()) return;
    int64_t now = esp_timer_get_time();
    if (s_last_rearm_us && now - s_last_rearm_us < 30000000LL) return;
    static uint32_t s_rearm_streak, s_streak_senders;
    bool streak = s_last_rearm_us && now - s_last_rearm_us < 120000000LL;
    s_rearm_streak = streak ? s_rearm_streak + 1 : 1;
    s_streak_senders = (streak ? s_streak_senders : 0) | (1UL << (requester & 31));
    /* One node with a bad radio must not take the whole fleet's clock down. */
    if (s_rearm_streak > 4 && (s_streak_senders & (s_streak_senders - 1))) {
        ESP_LOGE(TAG, "FTM responder still stuck after %lu re-arms; restarting", (unsigned long)(s_rearm_streak - 1));
        esp_restart();
    }
    s_last_rearm_us = now;
    wifi_config_t ap = {0};
    if (esp_wifi_get_config(WIFI_IF_AP, &ap) != ESP_OK) return;
    ap.ap.ftm_responder = false;
    esp_err_t off = esp_wifi_set_config(WIFI_IF_AP, &ap);
    vTaskDelay(pdMS_TO_TICKS(100));
    ap.ap.ftm_responder = true;
    esp_err_t on = esp_wifi_set_config(WIFI_IF_AP, &ap);
    s_rearm_count++;
    ESP_LOGW(TAG, "FTM responder re-armed for node %u (off=%s on=%s)", requester,
             esp_err_to_name(off), esp_err_to_name(on));
}

bool wifi_reconcile_responder(void)
{
    if (!s_startup_ready) return false;
    if (node_config_get_ftm_role() != 1) return true;
    wifi_connectivity_t before = wifi_get_connectivity();
    if (!before.associated || !s_ap_netif) return false;
    if (wifi_responder_ready()) return true;
    wifi_config_t ap = {0};
    strlcpy((char *)ap.ap.ssid, "mocap-ftm", sizeof(ap.ap.ssid));
    ap.ap.ssid_len = 9;
    ap.ap.authmode = WIFI_AUTH_OPEN;
    ap.ap.channel = before.channel;
    ap.ap.max_connection = 1;
    ap.ap.ftm_responder = true;
    uint8_t bssid[6];
    /* These operations update the existing AP interface; never create a netif
     * after association. A failure remains retryable by the single supervisor. */
    if (!startup_check(esp_wifi_set_mode(WIFI_MODE_APSTA), "responder mode") ||
        !startup_check(esp_wifi_set_config(WIFI_IF_AP, &ap), "responder config") ||
        !startup_check(esp_wifi_set_bandwidth(WIFI_IF_AP, WIFI_BW_HT20), "responder bandwidth") ||
        !startup_check(esp_wifi_get_mac(WIFI_IF_AP, bssid), "responder MAC")) return false;
    taskENTER_CRITICAL(&s_connectivity_lock);
    bool current = s_connectivity.associated &&
                   s_connectivity.association_generation == before.association_generation;
    if (current) {
        memcpy(s_responder_bssid, bssid, 6);
        s_responder_generation = before.association_generation;
        s_responder_ready = true;
    }
    taskEXIT_CRITICAL(&s_connectivity_lock);
    return current;
}

void wifi_get_joined(uint8_t bssid_out[6], uint8_t *channel_out)
{
    taskENTER_CRITICAL(&s_connectivity_lock);
    if (bssid_out) memcpy(bssid_out, s_sta_bssid, 6);
    if (channel_out) *channel_out = s_sta_channel;
    taskEXIT_CRITICAL(&s_connectivity_lock);
}

void wifi_get_responder_bssid(uint8_t bssid_out[6])
{
    taskENTER_CRITICAL(&s_connectivity_lock);
    if (bssid_out) {
        if (s_responder_ready && s_connectivity.associated &&
            s_responder_generation == s_connectivity.association_generation)
            memcpy(bssid_out, s_responder_bssid, 6);
        else memset(bssid_out, 0, 6);
    }
    taskEXIT_CRITICAL(&s_connectivity_lock);
}
