/*
 * wifi_config.h -- runtime, persistent Wi-Fi credentials (NVS).
 *
 * The PC-AP SSID/password are NOT compiled in. They live in NVS so the
 * identical firmware image works for any deployment, and they are entered once
 * over the serial console:
 *
 *     ftmcs> wifi <ssid> <password>
 *     ftmcs> restart
 *
 * The master propagates them to initiators via the ESP-NOW announce, so only
 * the master needs to be told the credentials; initiators pick them up and
 * join automatically.
 */
#ifndef WIFI_CONFIG_H
#define WIFI_CONFIG_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define FTMCS_MAX_SSID_LEN 32
#define FTMCS_MAX_PASS_LEN 64

/* Load credentials from NVS. If none stored, seeds from the Kconfig fallback
 * defaults (CONFIG_FTMCS_STA_SSID/PASS). Call after nvs_flash_init(). */
void wifi_config_init(void);

/* True if usable credentials are present (non-empty SSID). */
bool wifi_config_present(void);

/* Copy the current SSID/pass/channel into the caller's buffers.
 * channel==0 means "auto-detect on join". Returns false if no creds stored. */
bool wifi_config_get(char ssid[FTMCS_MAX_SSID_LEN],
                     char pass[FTMCS_MAX_PASS_LEN],
                     uint8_t *channel);

/* Persist new credentials. channel 0 = auto. Returns true on success. */
bool wifi_config_set(const char *ssid, const char *pass, uint8_t channel);

/* Print the current credentials to stdout (password masked). */
void wifi_config_print(void);

/* Register the `wifi` console command. */
void wifi_config_register_command(void);

#ifdef __cplusplus
}
#endif
#endif /* WIFI_CONFIG_H */
