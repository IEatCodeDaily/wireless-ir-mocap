/*
 * mesh_cmd.h -- propagate operating-mode changes to all nodes via ESP-NOW.
 *
 * Connect UART to ONE node. Type `mode frame 100`. That node broadcasts a
 * mesh_command_t over ESP-NOW; every node that receives it applies the same
 * mode switch locally. So a single UART command reconfigures the whole rig.
 *
 * Also forwards other runtime config (threshold, strobe width) the same way.
 */
#ifndef MESH_CMD_H
#define MESH_CMD_H

#include <stdbool.h>
#include <stdint.h>

#include "strobe_gpio.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Commands that can be propagated over the mesh. */
typedef enum {
    MESH_CMD_MODE = 1,     /* switch strobe/mode on all nodes */
    MESH_CMD_THRESH = 2,   /* set centroid threshold */
    MESH_CMD_WIDTH = 3,    /* set strobe pulse width */
} mesh_cmd_kind_t;

typedef struct __attribute__((packed)) {
    uint32_t magic;            /* MESH_CMD_MAGIC */
    uint8_t  kind;             /* mesh_cmd_kind_t */
    uint8_t  mode;             /* strobe_mode_t (for MESH_CMD_MODE) */
    uint16_t value;            /* threshold / width_us / period_ms / fps */
    uint16_t seq;              /* increments per command (dedup) */
} mesh_command_t;

#define MESH_CMD_MAGIC 0x4D434D44u   /* 'MCMD' */

/* Init the mesh-command receive path (registers the ESP-NOW callback hook).
 * Call after mesh_link_start(). */
void mesh_cmd_init(void);

/* Broadcast a command to all nodes. Returns true if the ESP-NOW send succeeded. */
bool mesh_cmd_broadcast(mesh_cmd_kind_t kind, uint8_t mode, uint16_t value);

#ifdef __cplusplus
}
#endif
#endif /* MESH_CMD_H */
