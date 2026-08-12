/*
 * mesh_cmd.c -- see mesh_cmd.h.
 *
 * Hooks into the same ESP-NOW broadcast peer that mesh_link uses. We
 * distinguish our command frames from the master announce by a different
 * magic, so both can ride the same broadcast channel.
 *
 * On receive, we apply the command locally via the same mode/apply functions
 * the UART console uses -- so a mesh-command and a UART command have identical
 * effect.
 */
#include "mesh_cmd.h"

#include <string.h>

#include "esp_log.h"
#include "esp_now.h"
#include "esp_wifi.h"

#include "mode_ctrl.h"   /* the single apply-mode entry point */

static const char *TAG = "mesh_cmd";

static const uint8_t BROADCAST_MAC[6] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};
static uint16_t s_last_seq = 0;
static bool     s_seen_any = false;

/* Hook called by the ESP-NOW recv path. We register a second callback; ESP-IDF
 * allows only one recv callback, so mesh_link must chain to us. To keep it
 * simple, we install our own filter here and mesh_link calls mesh_cmd_on_recv
 * for frames that don't match its announce magic. */
void mesh_cmd_on_recv(const uint8_t *data, int len)
{
    if (len != sizeof(mesh_command_t)) return;
    const mesh_command_t *c = (const mesh_command_t *)data;
    if (c->magic != MESH_CMD_MAGIC) return;

    /* Dedup by sequence (a broadcast may be heard multiple times). */
    if (s_seen_any && c->seq == s_last_seq) return;
    s_last_seq = c->seq;
    s_seen_any = true;

    ESP_LOGI(TAG, "received: kind=%u mode=%u value=%u seq=%u",
             c->kind, c->mode, c->value, c->seq);

    switch (c->kind) {
        case MESH_CMD_MODE:
            /* Apply the mode locally. value carries fps (live) or period (frame). */
            mode_ctrl_apply((strobe_mode_t)c->mode, c->value);
            break;
        case MESH_CMD_THRESH:
            mode_ctrl_set_threshold((uint8_t)c->value);
            break;
        case MESH_CMD_WIDTH:
            strobe_gpio_set_width_us(c->value);
            break;
        default:
            ESP_LOGW(TAG, "unknown mesh cmd kind %u", c->kind);
            break;
    }
}

bool mesh_cmd_broadcast(mesh_cmd_kind_t kind, uint8_t mode, uint16_t value)
{
    static uint16_t seq = 0;
    mesh_command_t c;
    c.magic = MESH_CMD_MAGIC;
    c.kind = (uint8_t)kind;
    c.mode = mode;
    c.value = value;
    c.seq = seq++;
    esp_err_t e = esp_now_send(BROADCAST_MAC, (const uint8_t *)&c, sizeof(c));
    if (e != ESP_OK) {
        ESP_LOGW(TAG, "broadcast failed: %s", esp_err_to_name(e));
        return false;
    }
    ESP_LOGI(TAG, "broadcast: kind=%u mode=%u value=%u seq=%u",
             kind, mode, value, (unsigned)(seq - 1));
    return true;
}

/* The ESP-NOW recv callback is owned by mesh_link. To keep coupling minimal,
 * mesh_link calls mesh_cmd_on_recv() for any frame whose magic isn't the
 * announce magic. This weak indirection means mesh_cmd needs no init of its
 * own beyond the ESP-NOW peer that mesh_link already added. */
void mesh_cmd_init(void)
{
    ESP_LOGI(TAG, "ready (commands arrive via the mesh_link ESP-NOW path)");
}
