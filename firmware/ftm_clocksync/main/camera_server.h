/*
 * camera_server.h -- TCP JPEG stream server.
 *
 * Two modes:
 *   ASYNC (default): the server grabs frames itself via camera_grab_jpeg().
 *   SYNC:            an external grabber (sync_capture) pushes frames via
 *                    camera_server_queue_frame(); the server just sends.
 *
 * Framing per frame:
 *   ['T'][tick_us LE64][cap_us LE64][jpeg_len BE32][jpeg bytes]   (25-byte hdr)
 * tick_us = the scheduled global-tick instant (0 in async mode).
 * cap_us  = the VSYNC-aligned capture timestamp.
 */
#ifndef CAMERA_SERVER_H
#define CAMERA_SERVER_H

#include <stdbool.h>
#include <stdint.h>

#include "camera_capture.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Start the server in ASYNC mode (self-grabbing). */
bool camera_server_start(cam_res_t res);

/* Start the server in SYNC mode (no self-grab; frames arrive via queue). */
bool camera_server_start_sync(cam_res_t res);

/* Push a frame for the server to send (SYNC mode only). The caller MUST have
 * obtained the frame via camera_grab_jpeg(); the server releases it after
 * sending. tick_us = the scheduled instant; 0 = unknown. Returns false if the
 * queue is full (frame is released by the caller in that case). */
bool camera_server_queue_frame(const uint8_t *jpeg, size_t len,
                               int64_t tick_us, int64_t cap_us);

void camera_server_stop(void);
bool camera_server_running(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_SERVER_H */
