/*
 * sync_capture.h -- time-synchronized capture scheduler.
 *
 * Every node captures at the SAME predicted global timestamp, on a periodic
 * "sync tick" grid. The tick instants are computed in the hub (master) clock
 * domain and mapped back to each node's local clock via the affine FTM model,
 * so all nodes fire their grabs at instants that agree to within esp_timer
 * jitter (~10-50 us) -- far below a monitor refresh.
 *
 * The OV5640 runs freely off XCLK; we cannot start an exposure at an arbitrary
 * instant. So "synced capture" = schedule a grab at a model-aligned boundary,
 * grab the most recent frame, and record its fb->timestamp (VSYNC-aligned) as
 * the authoritative capture time for the host estimator.
 *
 * Validated empirically by pointing the cameras at a high-refresh-rate monitor
 * showing a vsync-locked counter: synced nodes read the same counter value.
 */
#ifndef SYNC_CAPTURE_H
#define SYNC_CAPTURE_H

#include <stdbool.h>
#include <stdint.h>

#include "camera_capture.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Start synchronized capture.
 *   period_ms  : the sync-tick period in milliseconds (e.g. 100 = 10 Hz).
 *   res        : capture resolution (VGA / SXGA).
 * The first tick is the next period-aligned global instant after start.
 * Frames are delivered through the camera_server TCP stream, each carrying its
 * model-corrected capture timestamp. Returns true on success. */
bool sync_capture_start(uint32_t period_ms, cam_res_t res);

/* Stop synchronized capture. */
void sync_capture_stop(void);

/* Whether the scheduler is currently running. */
bool sync_capture_running(void);

#ifdef __cplusplus
}
#endif
#endif /* SYNC_CAPTURE_H */
