/*
 * camera_capture.h -- DVP camera bring-up and JPEG capture (node-only).
 *
 * Wraps esp32-camera for the intrinsic-calibration workflow:
 *   - a table of the known ESP32-S3 DVP pin presets;
 *   - camera_detect(): probe each preset until a sensor responds;
 *   - camera_start()/camera_stop() with a runtime frame size;
 *   - camera_grab_jpeg(): fetch one JPEG framebuffer.
 *
 * The hub build compiles this entire module out (camera is node-only).
 */
#ifndef CAMERA_CAPTURE_H
#define CAMERA_CAPTURE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Calibration resolutions we store intrinsics for. */
typedef enum {
    CAM_RES_VGA = 0,    /* 640 x 480  -- main tracking baseline  */
    CAM_RES_SXGA = 1,   /* 1280 x 1024 -- high-accuracy calib    */
    CAM_RES_COUNT
} cam_res_t;

/* Result of a detection attempt. */
typedef struct {
    bool        ok;            /* a sensor responded to at least one preset */
    int         preset;        /* 1-based preset index that worked (0 = none) */
    const char *preset_name;   /* "S3-EYE/Freenove", "XIAO Sense", ... */
    const char *sensor_name;   /* "OV5640", "OV2640", ... or "none" */
    uint16_t    pid;           /* sensor PID register */
} cam_detect_result_t;

/* Probe the configured (or all, if 0) pin presets and return which sensor
 * responds. Leaves the camera initialised on the working preset so a follow-up
 * camera_start() is fast. Safe to call repeatedly. */
cam_detect_result_t camera_detect(void);

/* Initialise the camera on the last-detected (or Kconfig-default) preset at the
 * given resolution. Returns true on success. Call after camera_detect() or as
 * the first camera call (it will detect if needed). */
bool camera_start(cam_res_t res);

/* Stop the camera and release its resources (frees PSRAM frame buffers). */
void camera_stop(void);

/* Whether the camera is currently running. */
bool camera_running(void);

/* Current frame size as width/height; valid while running. */
void camera_get_framesize(uint16_t *w, uint16_t *h);

/* Grab one JPEG frame. Returns a pointer to a buffer owned by the camera
 * driver (caller must NOT free); *out_len receives the byte length. Returns
 * NULL on failure or if not running. The caller MUST release the frame with
 * camera_release() before grabbing the next one.
 *
 * If out_capture_us is non-NULL, it receives the frame's VSYNC-aligned capture
 * timestamp (esp_timer microseconds since boot), as reported by the camera
 * driver. This is the authoritative capture time used for timestamp-aware
 * reconstruction -- never use packet-arrival time instead.
 *
 * Each successful grab also fires the capture-trigger GPIO (capture_trigger.h)
 * so a logic analyzer / future strobe sees the exact grab instant. */
const uint8_t *camera_grab_jpeg(size_t *out_len, int64_t *out_capture_us);

/* Release a frame returned by camera_grab_jpeg(). */
void camera_release(const uint8_t *buf);

/* Set manual exposure level (sensor-dependent units, smaller = darker).
 * Pass < 0 to restore auto-exposure. Tablet-screen calibration needs a locked
 * exposure to beat display refresh banding. */
void camera_set_exposure(int level);

/* Switch the camera to YUV422 pixel format (for LIVE_TRACK centroid detection).
 * The detector reads only the Y (luminance) bytes. After this, use
 * camera_grab_gray() instead of camera_grab_jpeg(). */
bool camera_start_grayscale(cam_res_t res);

/* Grab one grayscale (YUV422) frame and return a pointer to the Y plane.
 * In YUV422 the buffer is packed Y0,U0,Y1,V0,Y2,U1,... so Y is every other
 * byte starting at offset 0. *out_y_stride receives the byte stride between
 * consecutive Y samples (= 2 for packed YUV422). *out_capture_us receives the
 * VSYNC-aligned capture timestamp. The caller MUST release via camera_release().
 * Returns NULL on failure / not running. */
const uint8_t *camera_grab_gray(size_t *out_len, int *out_y_stride,
                                int64_t *out_capture_us);

/* Whether the camera is currently in YUV422 (grayscale) mode vs JPEG. */
bool camera_is_grayscale(void);

/* Reconfigure for synchronous capture: fb_count=1, GRAB_WHEN_EMPTY so fb_get()
 * blocks tightly on the next VSYNC. Call before FRAME_SYNC mode. Returns to
 * the default (fb_count=2, GRAB_LATEST) via camera_start(). */
bool camera_config_sync_mode(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_CAPTURE_H */
