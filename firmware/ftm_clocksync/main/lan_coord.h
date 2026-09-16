/*
 * lan_coord.h -- server-hosted MLAN coordination (v1 wire format unchanged).
 *
 * There is no node master anymore: the FTM responder lives at the server.
 * Nodes still exchange presence/announce/command packets on UDP 7779:
 *   - presence keeps the fleet roster (and Studio's relay) working;
 *   - announce now just echoes the server responder BSSID/channel that every
 *     node already learned from its own STA association;
 *   - command still propagates mode changes fleet-wide.
 * Leader id in the header is reserved (0xFF) in this mode.
 */
#ifndef LAN_COORD_H
#define LAN_COORD_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t master_bssid[6];
    uint8_t channel;
    uint8_t master_captures;
    uint8_t master_node_id;
    uint32_t seq;
} lan_announce_t;

void lan_coord_init_ids(void);

/* Bring up the UDP coordination socket and task. */
bool lan_coord_start(void);

/* Latest valid announce within its freshness window (echo of the server
 * responder). Prefer wifi_get_joined(); this is the cross-check path. */
bool lan_coord_get_master(lan_announce_t *out);
/* Coarse epoch only: disambiguates 48-bit FTM rollover, never estimates offset. */
bool lan_coord_get_clock_epoch(const uint8_t bssid[6], uint64_t *mac_us, uint32_t *boot_nonce);
/* Same freshness decision, plus coherent age of a matching peer epoch. */
bool lan_coord_get_clock_epoch_diagnostic(const uint8_t bssid[6], uint64_t *mac_us,
    uint32_t *boot_nonce, int64_t *age_us, bool *age_valid);

/* Fill an announce for transmission (server responder echo). */
void lan_coord_build_announce(lan_announce_t *out);

/* Reserved in server-hosted mode; always 0xFF. */
uint8_t lan_coord_leader_id(void);

/* Broadcast a runtime command to the fleet. */
bool lan_coord_broadcast_command(uint8_t kind, uint8_t mode, uint16_t value);

#endif /* LAN_COORD_H */
