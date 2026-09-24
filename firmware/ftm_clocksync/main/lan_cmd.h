/* Runtime mode/config propagation over the open LAN coordination protocol. */
#ifndef LAN_CMD_H
#define LAN_CMD_H

#include <stdbool.h>
#include <stdint.h>

typedef enum {
    LAN_CMD_MODE = 1,
    LAN_CMD_THRESH = 2,
    LAN_CMD_WIDTH = 3,
    /* An initiator whose FTM rounds keep failing asks the responder to
     * re-arm (value = sender's consecutive failures). */
    LAN_CMD_FTM_KICK = 4,
} lan_cmd_kind_t;

typedef struct {
    uint8_t kind;
    uint8_t mode;
    uint16_t value;
    uint32_t seq;
    uint32_t boot_nonce;
    uint8_t sender_node_id;
} lan_command_t;

bool lan_cmd_init(void);
void lan_cmd_on_recv(const lan_command_t *command);
bool lan_cmd_broadcast(lan_cmd_kind_t kind, uint8_t mode, uint16_t value);

#endif /* LAN_CMD_H */
