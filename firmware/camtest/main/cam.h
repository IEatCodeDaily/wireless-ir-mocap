/*
 * cam.h -- sensor bring-up and the knobs the console exposes.
 *
 * Two deliberate choices:
 *
 * 1. The pinout is DETECTED, not configured. Every ESP32-S3 camera board wires
 *    the DVP bus differently, and asking the operator which board they have is
 *    a question the firmware can answer itself by probing SCCB for a sensor ID.
 *    Same approach the tracker firmware uses, for the same reason.
 *
 * 2. Everything reads state back OUT of the sensor rather than caching what was
 *    requested. A driver that clamps a value and reports success is the most
 *    misleading thing a camera test rig can do, so cam_settings() re-reads
 *    registers each call.
 */
#ifndef CAMTEST_CAM_H
#define CAMTEST_CAM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_camera.h"   /* camera_fb_t for the frame borrow API */

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* A board's DVP wiring. Tried in order until a sensor answers on SCCB. */
typedef struct {
    const char *name;
    int8_t pwdn, reset, xclk, sda, scl;
    int8_t d7, d6, d5, d4, d3, d2, d1, d0;
    int8_t vsync, href, pclk;
} cam_pins_t;

size_t cam_pins_count(void);
const cam_pins_t *cam_pins_at(size_t index);

/* Index of the preset a sensor answered on, or -1 before a successful probe. */
int cam_detected_preset(void);

/* Probe each pin preset until a sensor responds, leaving the camera running at
 * the requested geometry. Returns ESP_ERR_NOT_FOUND when no preset answers. */
esp_err_t cam_detect_and_start(uint16_t width, uint16_t height, int jpeg_quality);

/* Live sensor state, read back from registers at call time. */
typedef struct {
    bool     running;
    uint16_t width, height;
    int      pid;            /* sensor PID: 0x26 = OV2640, 0x56 = OV5640 */
    const char *sensor;
    const char *preset;
    int      quality;        /* JPEG quality, LOWER is better */
    int      exposure;       /* rows, -1 when AEC owns it */
    int      gain;           /* -1 when AGC owns it */
    int      wb;             /* -1 when AWB owns it */
    bool     aec, agc, awb;
    uint32_t xclk_hz;
} cam_settings_t;

esp_err_t cam_restart(uint16_t width, uint16_t height, int jpeg_quality);
void      camtest_stop(void);
bool      cam_running(void);
esp_err_t cam_settings(cam_settings_t *out);

/* Knobs. Each returns ESP_ERR_INVALID_ARG on an out-of-range value rather than
 * silently clamping - a clamped knob looks like a broken sensor. */
esp_err_t cam_set_quality(int quality);
esp_err_t cam_set_exposure(int rows);   /* negative -> AEC */
esp_err_t cam_set_gain(int gain);       /* negative -> AGC */
esp_err_t cam_set_wb(int mode);         /* negative -> AWB */

/* Frames delivered to the host, for `cam stats`. */
typedef struct {
    uint32_t frames;
    uint32_t grab_failures;
    uint64_t bytes;
    uint32_t last_bytes;
} cam_counters_t;

/* Capture one frame and hand it to `fn`. Lets the console validate the sensor
 * over UART alone, without a host attached to the OTG port. */
esp_err_t camtest_grab(void (*fn)(const uint8_t *jpeg, size_t len, void *ctx),
                       void *ctx);

/* Borrow a frame buffer, holding the camera lock until it is returned.
 *
 * Every esp_camera_* caller must go through this pair. A reconfigure that runs
 * while a frame is in flight frees the DMA buffers underneath it and drops the
 * whole USB device off the bus.
 */
esp_err_t camtest_frame_get(camera_fb_t **out);
void      camtest_frame_return(camera_fb_t *fb);

void cam_counters(cam_counters_t *out);
void cam_count_frame(size_t bytes);
void cam_count_grab_failure(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMTEST_CAM_H */
