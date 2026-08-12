/*
 * wifi_setup.h -- Wi-Fi bring-up for the unified node image.
 *
 * Every node joins the PC's AP as a STA. The FTM master (node_id 0) additionally
 * brings up a SoftAP (APSTA mode) on the same channel so it can be the FTM
 * responder; its SoftAP BSSID is advertised over ESP-NOW (mesh_link).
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

/* True if this node is the FTM master (node_id == 0). Convenience for callers. */
bool wifi_is_master(void);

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
