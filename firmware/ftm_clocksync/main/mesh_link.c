/*
 * mesh_link.c -- see mesh_link.h.
 */
#include "mesh_link.h"

#include <string.h>

#include "esp_log.h"
#include "esp_mac.h"
#include "esp_now.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "wifi_setup.h"
#include "wifi_config.h"

#if CONFIG_FTMCS_MESH_ENABLE

static const char *TAG = "mesh_link";

/* Broadcast peer address (all zeros) -- ESP-NOW sends to every peer in range. */
static const uint8_t BROADCAST_MAC[6] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};

/* Latest announce received by an initiator (protected by the fact that ESP-NOW
 * recv runs on the ESP-NOW task; readers use the atomic-ish 32-bit seq + a copy). */
static mesh_announce_t s_last;
static volatile bool    s_have_master = false;

/* Forward non-announce frames to the mesh command handler (mode propagation). */
extern void mesh_cmd_on_recv(const uint8_t *data, int len);

static void on_recv(const esp_now_recv_info_t *info, const uint8_t *data, int len)
{
    if (len != sizeof(mesh_announce_t)) {
        /* Not an announce frame; maybe a mesh command. */
        mesh_cmd_on_recv(data, len);
        return;
    }
    const mesh_announce_t *a = (const mesh_announce_t *)data;
    if (a->magic != MESH_ANNOUNCE_MAGIC) {
        mesh_cmd_on_recv(data, len);
        return;
    }
    /* Ignore our own broadcasts (the master also has a recv path). */
    if (wifi_is_master()) return;

    s_last = *a;
    bool first = !s_have_master;
    s_have_master = true;
    /* If we have no credentials but the announce carries them, adopt + persist
     * them so we can join the PC AP on the next boot. */
    if (!wifi_config_present() && a->sta_ssid[0] != '\0') {
        ESP_LOGI(TAG, "adopting creds from master announce: ssid=\"%s\"", a->sta_ssid);
        wifi_config_set(a->sta_ssid, a->sta_pass, a->channel);
    }
    if (first) {
        ESP_LOGI(TAG, "heard master: bssid=" MACSTR " ch=%u seq=%u captures=%u",
                 MAC2STR(a->master_bssid), a->channel, a->seq, a->master_captures);
    }
}

static void on_send(const esp_now_send_info_t *info, esp_now_send_status_t status)
{
    if (status != ESP_NOW_SEND_SUCCESS) {
        ESP_LOGW(TAG, "announce send failed (status=%d)", status);
    }
}

/* Master task: broadcast an announce periodically. */
static void announce_task(void *arg)
{
    mesh_announce_t a;
    uint16_t seq = 0;
    while (1) {
        mesh_link_build_announce(&a);
        a.seq = seq++;
        esp_now_send(BROADCAST_MAC, (const uint8_t *)&a, sizeof(a));
        vTaskDelay(pdMS_TO_TICKS(CONFIG_FTMCS_MESH_ANNOUNCE_MS));
    }
}

bool mesh_link_start(void)
{
    ESP_ERROR_CHECK(esp_now_init());
    ESP_ERROR_CHECK(esp_now_register_recv_cb(on_recv));
    ESP_ERROR_CHECK(esp_now_register_send_cb(on_send));

    /* Add the broadcast peer. channel=0 -> ride the current Wi-Fi channel. */
    esp_now_peer_info_t peer = {0};
    memcpy(peer.peer_addr, BROADCAST_MAC, 6);
    peer.channel = 0;
    peer.ifidx = WIFI_IF_STA;
    peer.encrypt = false;
    esp_err_t e = esp_now_add_peer(&peer);
    if (e != ESP_OK && e != ESP_ERR_ESPNOW_EXIST) {
        ESP_LOGE(TAG, "esp_now_add_peer(broadcast): %s", esp_err_to_name(e));
        return false;
    }

    if (wifi_is_master()) {
        xTaskCreate(announce_task, "mesh_ann", 4096, NULL, 4, NULL);
        ESP_LOGI(TAG, "master: broadcasting announce every %d ms",
                 CONFIG_FTMCS_MESH_ANNOUNCE_MS);
    } else {
        ESP_LOGI(TAG, "initiator: listening for master announce");
    }
    return true;
}

bool mesh_link_get_master(mesh_announce_t *out)
{
    if (!s_have_master) return false;
    if (out) *out = s_last;
    return true;
}

void mesh_link_build_announce(mesh_announce_t *a)
{
    memset(a, 0, sizeof(*a));
    a->magic = MESH_ANNOUNCE_MAGIC;
    wifi_get_master_ap_bssid(a->master_bssid);
    /* Channel: the master SoftAP tracks the STA channel; report the joined
     * channel so initiators know where to look. */
    uint8_t ch;
    wifi_get_joined(NULL, &ch);
    a->channel = ch;
    a->master_captures = CONFIG_FTMCS_MASTER_CAPTURES ? 1 : 0;
    /* Propagate PC-AP creds so unconfigured initiators can auto-join. */
    wifi_config_get(a->sta_ssid, a->sta_pass, NULL);
    a->seq = 0;   /* filled by the task */
}

#else /* !CONFIG_FTMCS_MESH_ENABLE */

bool mesh_link_start(void) { ESP_LOGI("mesh_link", "mesh disabled"); return true; }
bool mesh_link_get_master(mesh_announce_t *out) { (void)out; return false; }
void mesh_link_build_announce(mesh_announce_t *a) { if (a) memset(a, 0, sizeof(*a)); }

#endif /* CONFIG_FTMCS_MESH_ENABLE */
