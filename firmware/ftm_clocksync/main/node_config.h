/*
 * node_config.h -- runtime, persistent node configuration.
 *
 * The build-time Kconfig sets only a FALLBACK default. The real node_id lives
 * in NVS so that the identical node firmware image can be flashed to every
 * camera node; each board is then assigned its id once over USB with the
 * `node_id <N>` console command, surviving reboots and power cycles.
 *
 * NVS namespace "ftmcs", key "node_id" (u8).
 */
#ifndef NODE_CONFIG_H
#define NODE_CONFIG_H

#include <stdint.h>
#include <stdbool.h>

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Load config from NVS at startup. If no node_id is stored yet, seeds it from
 * CONFIG_FTMCS_NODE_ID (the build-time fallback) and persists that. Must be
 * called once, after nvs_flash_init(), before anyone reads the id. */
esp_err_t node_config_init(void);

#define NODE_CONFIG_ID_UNAVAILABLE UINT8_MAX
/* False before initialization or failed initial storage loading/seeding. */
bool node_config_identity_ready(void);

/* Current unique node id, or NODE_CONFIG_ID_UNAVAILABLE until ready. */
uint8_t node_config_get_id(void);

/* Persist a new node id. Returns ESP_OK on success. Range-checked 0..15.
 * The change takes effect after `restart` / next boot (the FTM task reads the
 * id at startup, so a live change would need a restart to fully apply). */
esp_err_t node_config_set_id(uint8_t id);

/* ---- FTM role ----
 * 0 = initiator (default): plain STA, ranges the joined AP's BSSID.
 * 1 = responder: boots as softAP with ftm_responder enabled on the stored
 *     SSID/pass/channel; other nodes join and range it. Identical firmware
 *     image; designate exactly one board per rig with `ftm_role responder`.
 * Stored in NVS key "ftm_role". */
uint8_t node_config_get_ftm_role(void);
void node_config_set_ftm_role(uint8_t role);

/* Register the console commands (node_id, status, restart). Call after the
 * console REPL is created so the commands appear in `help`. */
void node_config_register_commands(void);

/* ---- boot mode ---- */
/* The operating mode to auto-start at boot (after Wi-Fi + clock model).
 * 0=OFF (no auto-start), 1=LIVE_TRACK, 2=FRAME_SYNC, 3=1HZ.
 * Stored in NVS key "boot_mode". Set via `boot_mode <mode> [value]` command. */
uint8_t node_config_get_boot_mode(void);
uint16_t node_config_get_boot_value(void);   /* fps (live) or period_ms (frame) */
void node_config_set_boot_mode(uint8_t mode, uint16_t value);

#ifdef __cplusplus
}
#endif
#endif /* NODE_CONFIG_H */
