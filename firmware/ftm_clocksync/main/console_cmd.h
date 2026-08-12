/*
 * console_cmd.h -- interactive command console (config + diagnostics).
 *
 * Spawns the esp_console REPL on UART0 alongside the FTM task. Used to assign
 * node ids at runtime and to query status without reflashing.
 */
#ifndef CONSOLE_CMD_H
#define CONSOLE_CMD_H

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Create the REPL, register all commands (help + node_config commands), and
 * start it. Returns true on success. The REPL runs in its own task. */
bool console_cmd_start(void);

#ifdef __cplusplus
}
#endif
#endif /* CONSOLE_CMD_H */
