/*
 * camera_cmd.h -- console commands for camera + intrinsic store.
 */
#ifndef CAMERA_CMD_H
#define CAMERA_CMD_H

#ifdef __cplusplus
extern "C" {
#endif

/* Register the 'cam' and 'intrinsic' console commands. No-op (compiles to
 * nothing) when CONFIG_FTMCS_CAMERA_ENABLE is off. */
void camera_cmd_register_commands(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_CMD_H */
