/*
 * wifi_setup.c -- Wi-Fi bring-up for the unified node image (server-hosted).
 *
 * Every node is a plain STA joined to the server's AP. There is no node
 * master: FTM ranging needs a responder, which is now provided by a dedicated
 * FTM-responder radio attached to the server (the server is the timing
 * authority). lan_coord still announces, but the responder BSSID it advertises
 * is the server responder's.
 */
#ifndef WIFI_SETUP_H
#define WIFI_SETUP_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Kept for the mode_ctrl / ftm_sync call sites: always false now. */
bool wifi_is_master(void);

/* No-op kept for API compatibility: returns true without changing anything. */
bool wifi_set_master(bool master);

/* Initialise NVS, netif, default event loop, and bring Wi-Fi up as a plain
 * STA joined to the server AP. Waits up to 30 seconds for association.
 * False can mean ordinary AP timeout OR fatal initialization failure; use
 * wifi_startup_ready() to distinguish them. Init may be attempted once/boot. */
bool wifi_start(void);
/* Netif plus event-loop initialization completed; may be true on later failure. */
bool wifi_network_stack_ready(void);
/* All required startup stages completed, independent of association/IP state.
 * False requires console recovery and restart before network consumers start. */
bool wifi_startup_ready(void);
typedef struct {
    bool associated;
    bool ip_ready;
    uint8_t channel;
    uint32_t generation; /* Any connectivity transition; includes brief outages. */
    uint32_t association_generation;
} wifi_connectivity_t;
wifi_connectivity_t wifi_get_connectivity(void);
/* Main-task-only reconciliation; reuses the existing AP interface. */
bool wifi_reconcile_responder(void);
/* Responder only: toggle the AP FTM responder off/on (rate-limited 30 s). */
void wifi_rearm_responder(uint8_t requester);
uint32_t wifi_rearm_count(void);
bool wifi_responder_ready(void);
bool wifi_get_responder_info(uint8_t bssid_out[6], uint8_t *channel_out);

/* BSSID + channel of the server AP this node joined (STA side). Valid after
 * join. Used as the FTM responder target when the server's responder radio
 * is the same AP. */
void wifi_get_joined(uint8_t bssid_out[6], uint8_t *channel_out);
void wifi_get_responder_bssid(uint8_t bssid_out[6]);

#ifdef __cplusplus
}
#endif
#endif /* WIFI_SETUP_H */
