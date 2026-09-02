/*
 * camera_server.h -- TCP raw-grayscale stream server.
 *
 * Two modes:
 *   ASYNC (default): the server grabs frames itself via camera_grab_jpeg().
 *   SYNC:            an external grabber (sync_capture) pushes frames via
 *                    camera_server_queue_frame(); the server just sends.
 *
 * Framing per frame:
 *   [marker][tick_us LE64][cap_us LE64][payload_len BE32][payload]
 * Only marker 'G' is emitted. JPEG is restricted to USB UVC.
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

/* Compatibility setter. TCP is always grayscale; false is ignored. */
void camera_server_set_raw_gray(bool enable);

/* Start the server in SYNC mode (no self-grab; frames arrive via queue). */
bool camera_server_start_sync(cam_res_t res);

/* Copy a packed Y8 frame into the fixed two-slot latest-frame pool (SYNC mode
 * only). The caller retains/releases its camera framebuffer. tick_us is the
 * scheduled instant; 0 means unknown. */
bool camera_server_queue_frame(const uint8_t *jpeg, size_t len,
                               int64_t tick_us, int64_t cap_us);

/* Stop and join the TCP worker before releasing its queue/camera ownership.
 * Returns false if a blocked camera grab did not exit within the bounded join;
 * callers must then preserve the driver and abort the mode transition. */
bool camera_server_stop(void);
bool camera_server_running(void);

/* Delivery accounting for synchronized TCP. A queued replacement is an
 * intentional latency-preserving frame drop, distinct from a send failure. */
typedef struct {
    uint32_t sent;
    uint32_t replaced;
    uint32_t failed;
    uint32_t discarded;
    uint32_t pending;
    uint32_t inflight;
} camera_server_sync_stats_t;

void camera_server_get_sync_stats(camera_server_sync_stats_t *out);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_SERVER_H */
