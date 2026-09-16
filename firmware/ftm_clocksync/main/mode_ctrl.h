/*
 * mode_ctrl.h -- the single switch that the `mode` console command and the
 *                mesh command both call.
 *
 * mode_ctrl_apply(mode, value):
 *   LIVE_TRACK : value = target fps (0 = default 30)
 *   FRAME_SYNC : value = period_ms (0 = default)
 *   1HZ / OFF  : value ignored
 *
 * Switching stops the previous mode's task + camera format, starts the new one.
 */
#ifndef MODE_CTRL_H
#define MODE_CTRL_H

#include <stdbool.h>
#include <stdint.h>

#include "strobe_gpio.h"
#include "camera_capture.h"

#ifdef __cplusplus
extern "C" {
#endif

/* STROBE_UVC value packs the width plus an explicit MJPEG wire-format bit.
 * Without the flag, UVC is native one-byte-per-pixel Y8. */
#define MODE_UVC_JPEG_FLAG 0x8000U

/* STROBE_FRAME_SYNC values with this bit select lossy synchronized UDP MJPEG.
 * Resolution uses cam_res_t in bits 10:8 and capture FPS uses bits 7:0. */
#define MODE_FRAME_UDP_FLAG       0x8000U
#define MODE_FRAME_UDP_FREE_FLAG  0x4000U
#define MODE_FRAME_UDP_GRAY_FLAG  0x2000U
#define MODE_FRAME_UDP_RES_SHIFT  8U
#define MODE_FRAME_UDP_RES_MASK   0x0700U
#define MODE_FRAME_UDP_FPS_MASK   0x00ffU

/* Create the control-plane serialization primitive before command transports
 * start. */
bool mode_ctrl_init(void);

/* Apply a mode locally (no mesh broadcast). Called by the console handler and
 * by lan_cmd on receive. Returns true on success. */
bool mode_ctrl_apply(strobe_mode_t mode, uint16_t value);

/* Apply one complete UVC configuration atomically. Repeating the active
 * descriptor/sync configuration is idempotent and does not reset USB. */
bool mode_ctrl_apply_uvc(uint16_t width, bool jpeg, uint32_t sync_fps);

/* Compatibility preview entry points serialized by the same ownership mutex
 * as UVC, tracking, and frame sync. */
bool mode_ctrl_start_tcp_preview(cam_res_t resolution);
bool mode_ctrl_start_sync_preview(uint32_t period_ms, cam_res_t resolution);

/* Monotonic successful/attempted command generation. Boot-time defaults use
 * this to avoid overwriting a Studio command that arrived while clocks warmed. */
uint32_t mode_ctrl_generation(void);

/* Runtime-tunable centroid threshold (used by LIVE_TRACK). */
void mode_ctrl_set_threshold(uint8_t threshold);
uint8_t mode_ctrl_get_threshold(void);

/* Minimum blob size in pixels for a detection (default 2). */
bool mode_ctrl_set_min_area(unsigned area);
unsigned mode_ctrl_get_min_area(void);

/* Edge margin in pixels; blobs touching it are rejected (default 4). */
bool mode_ctrl_set_border(unsigned border);
unsigned mode_ctrl_get_border(void);

/* Select the full-resolution LIVE_TRACK geometry used by the next start. */
void mode_ctrl_set_live_resolution(cam_res_t resolution);

/* Qualified tracking-profile experiments. These take the same mode mutex as
 * every start/stop and refuse to mutate sensor timing while any mode owns it. */
/* OFF-only diagnostic controls, serialized with camera ownership. */
bool mode_ctrl_set_raw_eof_trace(bool enabled);
bool mode_ctrl_print_raw_eof_trace(void);

bool mode_ctrl_set_tracking_pclk(uint32_t requested_mhz, uint32_t *actual_mhz);
bool mode_ctrl_set_tracking_subsample(uint8_t factor);

/* Run the detector/PIE differential self-test while holding exclusive camera
 * mode ownership so a concurrent transport cannot reuse its static workspace. */
bool mode_ctrl_run_centroid_selftest(void);
bool mode_ctrl_run_raw_pattern_check(cam_res_t resolution);

/* Serialize sensor test-pattern changes with camera mode start/stop. */
typedef enum {
    MODE_TEST_PATTERN_OFF,
    MODE_TEST_PATTERN_ON,
    MODE_TEST_PATTERN_STATIONARY_COLOR_SQUARES,
} mode_test_pattern_t;
bool mode_ctrl_set_test_pattern(mode_test_pattern_t pattern);
bool mode_ctrl_print_sensor_registers(void);



bool mode_ctrl_run_deferred_eof(unsigned wait_us);
bool mode_ctrl_run_deferred_content(unsigned wait_us);

bool mode_ctrl_cip_command(camera_cip_action_t action);

bool mode_ctrl_set_startup_vsync_only(bool enabled);
bool mode_ctrl_get_startup_vsync_only(bool *enabled);
bool mode_ctrl_set_jpeg_mode(unsigned mode);
bool mode_ctrl_get_jpeg_mode(unsigned *mode, uint64_t *generation, bool *ready);
bool mode_ctrl_set_raw_preview_demand(bool enabled);
bool mode_ctrl_get_raw_preview_demand(bool *enabled);
bool mode_ctrl_set_raw_preview_no_replace(bool enabled);
bool mode_ctrl_get_raw_preview_no_replace(bool *enabled);
bool mode_ctrl_set_raw_preview_max(bool enabled);
bool mode_ctrl_get_raw_preview_max(bool *enabled);

#ifdef __cplusplus
}
#endif
#endif /* MODE_CTRL_H */
