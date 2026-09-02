/*
 * wifi_setup.h -- Wi-Fi bring-up for the unified node image.
 *
 * Every node joins the PC's AP as a STA. lan_coord elects the lowest live node
 * id over ordinary UDP, then promotes it to APSTA/FTM-responder at runtime.
 *
 * Role is runtime (from node_config NVS), not compile-time.
 */
#ifndef WIFI_SETUP_H
#define WIFI_SETUP_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* True if this node is the currently elected FTM master. */
bool wifi_is_master(void);

/* Promote/demote this node without rebooting. Called by LAN leader election. */
bool wifi_set_master(bool master);

/* Initialise NVS, netif, default event loop, and bring Wi-Fi up in the runtime
 * role (APSTA+responder for master, STA for initiators). Blocks until the node
 * has joined the PC AP (and, for the master, the SoftAP is up). */
bool wifi_start(void);

/* BSSID + channel of the PC AP this node joined (STA side). Valid after join. */
void wifi_get_joined(uint8_t bssid_out[6], uint8_t *channel_out);

/* The master's own SoftAP BSSID (only meaningful on the master). Filled when
 * the SoftAP starts. */
void wifi_get_master_ap_bssid(uint8_t bssid_out[6]);

#ifdef __cplusplus
}
#endif
#endif /* WIFI_SETUP_H */
