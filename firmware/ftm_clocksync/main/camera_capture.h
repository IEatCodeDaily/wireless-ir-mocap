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
    CAM_RES_QVGA = 0,   /* 320 x 240  -- fastest preview          */
    CAM_RES_VGA = 1,    /* 640 x 480  -- main tracking baseline  */
    CAM_RES_SXGA = 2,   /* 1280 x 1024 -- high-accuracy calib    */
    CAM_RES_HD = 3,     /* 1280 x 720  -- widescreen preview      */
    CAM_RES_FHD = 4,    /* 1920 x 1080 -- maximum OV5640 video    */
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

/* Temporarily override the per-resolution persisted mount orientation. The
 * calibration workflow uses this before capture, then stores the same bits in
 * the solved intrinsic blob. Clearing the override restores NVS/default use. */
bool camera_set_orientation_override(bool hmirror, bool vflip);
void camera_clear_orientation_override(void);
uint16_t camera_sensor_pid(void);
bool camera_get_effective_orientation(bool *hmirror, bool *vflip);

/* Apply a short, fixed exposure for high-rate illuminated-marker tracking. */
bool camera_set_tracking_exposure(uint16_t lines);

/* Change OV5640 sensor-side JPEG compression while capture is running.
 * Larger values produce smaller/faster frames (valid range 0..63). */
bool camera_set_jpeg_quality(uint8_t quality);

/* Sensor tuning shared by preview, synchronized capture, and tracking.
 * exposure_lines/gain use -1 for automatic control. white_balance is
 * 0=auto, 1=sunny, 2=cloudy, 3=office, 4=home, 5=disabled. */
typedef struct {
    uint8_t jpeg_quality;
    int16_t exposure_lines;
    int8_t gain;
    uint8_t white_balance;
    int8_t brightness;
    int8_t contrast;
    int8_t saturation;
    int8_t sharpness;
} camera_tuning_t;

bool camera_set_tuning(const camera_tuning_t *tuning, bool persist);
void camera_get_tuning(camera_tuning_t *out);
bool camera_apply_tuning(void);

/* Apply the OV5640 vendor 30 FPS QVGA timing profile used by tracking. */
bool camera_enable_fast_tracking(void);

/* Change only the native-Y8 QVGA sensor DVP pixel clock while the tracking
 * profile is active. Values are clamped to the ESP32-S3's documented 40 MHz
 * camera-interface limit. Intended for qualified runtime throughput sweeps. */
bool camera_set_tracking_pclk(uint32_t requested_mhz, uint32_t *actual_mhz);

/* Select the OV5640 sensor sampling envelope for QVGA Y8. 2 preserves the
 * vendor 2x-binned/scaled path; 4 uses full-FOV 4x subsampling and a smaller
 * timing envelope while still outputting every 320x240 detector pixel. */
bool camera_set_tracking_subsample(uint8_t factor);

/* Raise the OV5640 JPEG pixel clock without changing geometry. QVGA uses the
 * fully tuned profile above; larger modes retain their driver crop/scaling. */
bool camera_enable_high_rate_stream(uint32_t requested_fps);


/* Switch the camera to native Y8 pixel format (for LIVE_TRACK and preview).
 * The sensor emits luminance only, avoiding JPEG and YUV chroma work. Use
 * camera_grab_gray() instead of camera_grab_jpeg(). */
bool camera_start_grayscale(cam_res_t res);

/* Grab one native grayscale frame. The buffer is tightly packed Y8 and
 * *out_y_stride is 1. *out_capture_us receives the
 * VSYNC-aligned capture timestamp. The caller MUST release via camera_release().
 * Returns NULL on failure / not running. */
const uint8_t *camera_grab_gray(size_t *out_len, int *out_y_stride,
                                int64_t *out_capture_us);

/* Producer variant used by LIVE_TRACK's RTOS ring. The consumer emits the
 * GPIO pulse only for frames actually selected for telemetry. */
const uint8_t *camera_grab_gray_quiet(size_t *out_len, int *out_y_stride,
                                      int64_t *out_capture_us);

/* Whether the camera is currently in native Y8 mode vs JPEG. */
bool camera_is_grayscale(void);

/* Reconfigure for synchronous capture: fb_count=1, GRAB_WHEN_EMPTY so fb_get()
 * blocks tightly on the next VSYNC. Call before FRAME_SYNC mode. Returns to
 * the default (fb_count=2, GRAB_LATEST) via camera_start(). */
bool camera_config_sync_mode(void);

/* Restore the normal two-buffer JPEG producer after a synchronized session.
 * Native grayscale remains one-buffer because continuous raw multi-buffer
 * capture is not reliable in esp32-camera. */
bool camera_config_continuous_mode(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_CAPTURE_H */
