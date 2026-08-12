/*
 * mesh_link.h -- thin ESP-NOW config beacon between nodes.
 *
 * NOT ESP-WIFI-MESH. A one-hop broadcast beacon for a small set of nodes all in
 * mutual Wi-Fi range. The FTM master (node_id 0) broadcasts its SoftAP BSSID +
 * channel + capture params every ~1 s; initiator nodes listen and re-target
 * their FTM sessions at the learned master BSSID.
 *
 * ESP-NOW rides the current Wi-Fi channel (channel=0 in the peer info), so it
 * automatically shares the PC-AP's fixed channel.
 */
#ifndef MESH_LINK_H
#define MESH_LINK_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The master's announcement. Fixed-size so broadcast framing is simple.
 * Carries the PC-AP credentials so an unconfigured initiator can auto-join. */
#define MESH_SSID_LEN 32
#define MESH_PASS_LEN 64
typedef struct __attribute__((packed)) {
    uint32_t magic;          /* MESH_ANNOUNCE_MAGIC so we ignore stray frames */
    uint8_t  master_bssid[6];/* master SoftAP BSSID to FTM against            */
    uint8_t  channel;        /* master SoftAP channel (== PC AP channel)      */
    uint8_t  master_captures;/* whether the master also runs the camera       */
    uint16_t seq;            /* increments each announce                      */
    char     sta_ssid[MESH_SSID_LEN];  /* PC-AP SSID for initiators to join   */
    char     sta_pass[MESH_PASS_LEN];  /* PC-AP password                     */
} mesh_announce_t;

#define MESH_ANNOUNCE_MAGIC 0x4D455348u   /* 'MESH' */

/* Initialise the ESP-NOW layer. Master starts broadcasting; initiator starts
 * listening. Call AFTER wifi_start() has brought Wi-Fi up. */
bool mesh_link_start(void);

/* Initiator: copy out the latest known master announce. Returns false if no
 * announce has been received yet (caller should scan/fallback). */
bool mesh_link_get_master(mesh_announce_t *out);

/* Master: populate an announce struct from current state (BSSID from wifi_setup). */
void mesh_link_build_announce(mesh_announce_t *a);

#ifdef __cplusplus
}
#endif
#endif /* MESH_LINK_H */
