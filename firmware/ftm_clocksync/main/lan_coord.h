/*
 * lan_coord.h -- open Wi-Fi/IP coordination protocol for FTM camera nodes.
 *
 * Nodes exchange small versioned UDP packets on the PC/router LAN. The lowest
 * live node id is elected as the FTM responder and advertises its SoftAP BSSID
 * and channel. Studio may relay packets unchanged when an AP isolates clients.
 * Camera/tracking payloads do not use this port.
 */
#ifndef LAN_COORD_H
#define LAN_COORD_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t  master_bssid[6];
    uint8_t  channel;
    uint8_t  master_captures;
    uint8_t  master_node_id;
    uint32_t seq;
} lan_announce_t;

bool lan_coord_start(void);
bool lan_coord_get_master(lan_announce_t *out);
void lan_coord_build_announce(lan_announce_t *out);
uint8_t lan_coord_leader_id(void);

/* Used by lan_cmd; encoded into the same validated UDP envelope. */
bool lan_coord_broadcast_command(uint8_t kind, uint8_t mode, uint16_t value);

#ifdef __cplusplus
}
#endif
#endif /* LAN_COORD_H */
