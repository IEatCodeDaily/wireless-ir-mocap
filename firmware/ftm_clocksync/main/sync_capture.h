/*
 * sync_capture.h -- time-synchronized capture scheduler.
 *
 * Every node captures at the SAME predicted global timestamp, on a periodic
 * "sync tick" grid maintained by the shared Wi-Fi hotspot TSF clock. FTM still
 * reports relative clock quality, while TSF supplies the common scheduling
 * epoch used by every Wi-Fi camera node.
 *
 * The scheduler rounds the hotspot TSF clock to a shared cadence and issues an
 * OV5640 FREX software exposure trigger on that boundary. A failed FREX arm or
 * trigger is rejected; free-running images are never labeled synchronized.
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

/* Start the same globally aligned capture scheduler with native JPEG capture
 * and drop-tolerant SCF1 UDP delivery. fps=0 selects the qualified 20 Hz
 * synchronized JPEG ceiling. */
bool sync_capture_start_udp(uint32_t fps, cam_res_t res);
/* Free-running native JPEG with bounded, paced UDP delivery. No exposure-sync claim. */
bool sync_capture_start_udp_preview(uint32_t fps, cam_res_t res, bool gray);

/* Stop synchronized capture after the owning task releases the driver.
 * Returns false rather than allowing a new mode to race a stuck owner. */
bool sync_capture_stop(void);

/* Whether the scheduler is currently running. */
bool sync_capture_running(void);

/* QVGA high-rate stream profile: off by default because it produces an
 * all-black JPEG on the installed OV5640 modules. `cam hirate on` re-enables
 * it for throughput experiments. */
bool sync_capture_set_high_rate_qvga(bool enable);

/* Synchronized capture without FREX.
 *
 * FREX latches the whole array at the trigger instant, so exposure start is
 * identical on every row. Disabling it means the trigger still fires on the
 * shared FTM tick -- inter-node cadence is unchanged -- but rows expose
 * sequentially, so a frame carries the usual rolling skew of
 * (line_time * active_rows). For a short-exposure IR marker that is normally
 * irrelevant; for anything needing a true global shutter it is not.
 *
 * Default is true (FREX on) to preserve existing behaviour. */
bool sync_capture_set_frex_enabled(bool enable);
bool sync_capture_frex_enabled(void);
bool sync_capture_high_rate_qvga(void);

/* Per-frame timing CSV is an explicit diagnostic because formatting and a
 * 115200-baud UART write can otherwise block the camera task for milliseconds. */
void sync_capture_set_frame_log(bool enabled);
bool sync_capture_frame_log_enabled(void);

/* Lock-free diagnostic snapshot. Counters are reset for every start and are
 * intentionally 32-bit so reads from the console task are atomic on S3. */
typedef struct {
    bool running;
    bool udp;
    bool frex;
    uint32_t period_us;
    uint32_t clock_failures;
    uint32_t clock_generation;
    uint32_t invalid_waits;
    uint32_t trigger_failures;
    uint32_t trigger_slots;
    uint32_t grab_attempts;
    uint32_t grab_failures;
    uint32_t stale_rejects;
    uint32_t recoveries;
    uint32_t recovery_failures;
    uint32_t frames_published;
    uint32_t transport_drops;
    uint32_t transport_sent;
    uint32_t transport_replaced;
    uint32_t transport_pending;
    uint32_t transport_inflight;
    int32_t last_latency_us;
    uint32_t epoch_rejects;
} sync_capture_stats_t;

void sync_capture_get_stats(sync_capture_stats_t *out);

bool sync_capture_set_raw_preview_max(bool enabled);
bool sync_capture_get_raw_preview_max(void);

#ifdef __cplusplus
}
#endif
#endif /* SYNC_CAPTURE_H */
