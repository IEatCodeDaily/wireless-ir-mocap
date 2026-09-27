/*
 * cmd_server.h -- TCP command server (the network equivalent of the UART console).
 *
 * Listens on TCP CONFIG_FTMCS_CMD_PORT (default 8081). Reads line-by-line and
 * dispatches each line through esp_console_run() -- the SAME command dispatcher
 * the UART console uses -- so every registered command (status, node_id, cam,
 * intrinsic, wifi, restart, ...) works identically over the network.
 *
 * Protocol:
 *   client connects to node_ip:8081
 *   client sends text lines terminated by '\n'
 *   for each line, the node runs the command and streams stdout back, then
 *   prints "ftmcs>\n" as a prompt/delimiter
 *
 * One client at a time. Adequate for the laptop-driven calibration/control flow.
 *
 * This enables UART-free operation: after the one-time master wifi setup over
 * USB, the laptop talks to every node over Wi-Fi through this port.
 */
#ifndef CMD_SERVER_H
#define CMD_SERVER_H

#include <stdbool.h>
#include "service_state.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Start the TCP command server task. Safe to call once after console_cmd_start(). */
bool cmd_server_start(void);

/* Stop the server (e.g. before a firmware OTA). */
void cmd_server_stop(void);

/* Whether the server task is currently running. */
bool cmd_server_running(void);
/* A client is being served: the single-client listener cannot answer a probe. */
bool cmd_server_client_active(void);
service_state_t cmd_server_state(void);

#ifdef __cplusplus
}
#endif
#endif /* CMD_SERVER_H */
