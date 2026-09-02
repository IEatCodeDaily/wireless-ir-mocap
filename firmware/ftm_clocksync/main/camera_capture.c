/*
 * camera_capture.c -- see camera_capture.h.
 *
 * Pin presets are the four well-known ESP32-S3 DVP mappings (verified against
 * the esp32-camera examples and the board vendors). camera_detect() tries each
 * in turn: esp_camera_init() internally probes the SCCB bus and the sensor ID
 * registers, so a correct pinout yields a "Detected <sensor> camera" log and a
 * non-error return. We then read the sensor info to report the model name.
 */
#include "camera_capture.h"
#include "camera_frex_sync.h"

// Camera subsystem always enabled on the thesis ESP32-S3 boards (see
// camera_cmd.c for why the Kconfig guard was removed).
#include <string.h>

#include "esp_camera.h"
#include "esp_log.h"
#include "esp_heap_caps.h"
#include "nvs.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sensor.h"

#include "intrinsic_store.h"
#include "strobe_gpio.h"

static const char *TAG = "camera_capture";

/* ---- known ESP32-S3 DVP pin presets --------------------------------------
 * Index 0 is unused (presets are 1-based to match Kconfig FTMCS_CAM_PINSET).
 * Source: esp32-camera examples + arduino-esp32 CameraWebServer camera_pins.h.
 *         -1 means "not connected" (use software reset / no PWDN).
 */
typedef struct {
    const char *name;
    camera_config_t cfg;
} pin_preset_t;

#define PRESET(name, _pwdn,_reset,_xclk,_sda,_scl,_d7,_d6,_d5,_d4,_d3,_d2,_d1,_d0,_vs,_hr,_pl) \
    { name, { \
        .pin_pwdn=(_pwdn), .pin_reset=(_reset), .pin_xclk=(_xclk), \
        .pin_sccb_sda=(_sda), .pin_sccb_scl=(_scl), \
        .pin_d7=(_d7), .pin_d6=(_d6), .pin_d5=(_d5), .pin_d4=(_d4), \
        .pin_d3=(_d3), .pin_d2=(_d2), .pin_d1=(_d1), .pin_d0=(_d0), \
        .pin_vsync=(_vs), .pin_href=(_hr), .pin_pclk=(_pl), \
        .xclk_freq_hz = CONFIG_FTMCS_CAM_XCLK_MHZ * 1000000, \
        .ledc_timer = LEDC_TIMER_0, .ledc_channel = LEDC_CHANNEL_0, \
        .pixel_format = PIXFORMAT_JPEG, \
        .frame_size = FRAMESIZE_VGA, \
        .jpeg_quality = 10, \
        .fb_count = 2, \
        .fb_location = CAMERA_FB_IN_PSRAM, \
        .grab_mode = CAMERA_GRAB_LATEST, \
    } }

/* 1 = ESP32-S3-EYE / Freenove ESP32-S3-WROOM CAM (identical mapping) */
static const pin_preset_t PRESET_S3EYE = PRESET(
    "S3-EYE/Freenove",
    -1,-1, 15,  4, 5,
    16,17,18,12, 10, 8, 9,11,
    6, 7,13);

/* 2 = Seeed XIAO ESP32S3 Sense */
static const pin_preset_t PRESET_XIAO = PRESET(
    "XIAO Sense",
    -1,-1, 10, 40,39,
    48,11,12,14, 16,18,17,15,
    38,47,13);

/* 3 = LilyGO T-Camera S3 (ESP32-S3-KAMERA-BOARD) */
static const pin_preset_t PRESET_LILYGO = PRESET(
    "LilyGO T-Camera S3",
    -1,39, 38,  5, 4,
    9,10,11,13, 21,48,47,14,
    8,18,12);

/* 4 = generic BOARD_ESP32S3_WROOM (esp32-camera example; pwdn=38) */
static const pin_preset_t PRESET_WROOM = PRESET(
    "BOARD_ESP32S3_WROOM",
    38,-1, 15,  4, 5,
    16,17,18,12, 10, 8, 9,11,
    6, 7,13);

static const pin_preset_t *const PRESETS[] = {
    NULL,               /* index 0 unused (1-based) */
    &PRESET_S3EYE,
    &PRESET_XIAO,
    &PRESET_LILYGO,
    &PRESET_WROOM,
};
#define PRESET_COUNT 4

/* ---- runtime state ---- */
static bool           s_inited = false;
static int            s_preset = 0;        /* 1-based, 0 = not yet detected */
static cam_res_t      s_res = CAM_RES_VGA;
static uint16_t       s_w = 0, s_h = 0;
static bool           s_is_gray = false;   /* native Y8 (true) vs JPEG (false) */
static uint32_t       s_tracking_pclk_mhz = 40;
static bool           s_sync_configured = false;
/* The most recently grabbed frame buffer. Kept here so camera_release() can
 * return it to esp32-camera after the TCP server has sent the JPEG bytes.
 * (Single-client, single-threaded server, so one slot is enough.) */
static camera_fb_t   *s_last_fb = NULL;
static camera_tuning_t s_tuning = {
    .jpeg_quality = 20,
    .exposure_lines = -1,
    .gain = -1,
    .white_balance = 0,
    .brightness = 0,
    .contrast = 0,
    .saturation = 0,
    .sharpness = 0,
};
static bool s_tuning_loaded;
static bool s_orientation_override_valid;
static bool s_orientation_override_hmirror;
static bool s_orientation_override_vflip;

static bool tuning_valid(const camera_tuning_t *t)
{
    return t && t->jpeg_quality <= 63 &&
           (t->exposure_lines == -1 || (t->exposure_lines >= 1 && t->exposure_lines <= 1200)) &&
           (t->gain == -1 || (t->gain >= 0 && t->gain <= 64)) &&
           t->white_balance <= 5 &&
           t->brightness >= -3 && t->brightness <= 3 &&
           t->contrast >= -3 && t->contrast <= 3 &&
           t->saturation >= -4 && t->saturation <= 4 &&
           t->sharpness >= -3 && t->sharpness <= 3;
}

static void load_tuning(void)
{
    if (s_tuning_loaded) return;
    s_tuning_loaded = true;
    nvs_handle_t handle;
    if (nvs_open("cam_tune", NVS_READONLY, &handle) != ESP_OK) return;
    camera_tuning_t stored;
    size_t length = sizeof(stored);
    if (nvs_get_blob(handle, "profile", &stored, &length) == ESP_OK &&
        length == sizeof(stored) && tuning_valid(&stored)) {
        s_tuning = stored;
    }
    nvs_close(handle);
}

/* Cameras are mounted upside down to keep the USB cable accessible. Program
 * the sensor itself so JPEG and raw frames have the same orientation over
 * every transport (UVC and TCP) without host-side pixel transforms. */
static bool s_effective_orientation_valid = false;
static bool s_effective_hmirror = true;
static bool s_effective_vflip = true;

static bool apply_mount_orientation(cam_res_t res)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) {
        ESP_LOGW(TAG, "cannot apply mount orientation: sensor unavailable");
        s_effective_orientation_valid = false;
        return false;
    }

    bool hmirror = true;
    bool vflip = true;
    if (s_orientation_override_valid) {
        hmirror = s_orientation_override_hmirror;
        vflip = s_orientation_override_vflip;
    } else {
        intrinsic_t intrinsic;
        if (intrinsic_get(res, &intrinsic) && intrinsic.orientation_valid) {
            hmirror = intrinsic.hmirror != 0;
            vflip = intrinsic.vflip != 0;
        }
    }

    int mirror_result = s->set_hmirror ? s->set_hmirror(s, hmirror ? 1 : 0) : -1;
    int flip_result = s->set_vflip ? s->set_vflip(s, vflip ? 1 : 0) : -1;
    /* OV5640 night mode lengthens exposure by whole frame periods in dim
     * rooms. That made a nominal 30 FPS UVC stream physically deliver about
     * 5 FPS. Mocap uses illuminated markers and needs bounded frame timing,
     * so keep automatic exposure but forbid frame-rate reduction. */
    int night_result = s->set_aec2 ? s->set_aec2(s, 0) : 0;
    if (mirror_result != 0 || flip_result != 0) {
        s_effective_orientation_valid = false;
        ESP_LOGW(TAG, "sensor 180-degree rotation failed: hmirror=%d vflip=%d",
                 mirror_result, flip_result);
        return false;
    } else {
        s_effective_hmirror = hmirror;
        s_effective_vflip = vflip;
        s_effective_orientation_valid = true;
        ESP_LOGI(TAG, "sensor orientation: hmirror=%d vflip=%d%s; night_mode=%s",
                 hmirror, vflip,
                 hmirror && vflip ? " (180 degrees)" : "",
                 night_result == 0 ? "off" : "unsupported");
    }
    return true;
}

bool camera_set_orientation_override(bool hmirror, bool vflip)
{
    s_orientation_override_valid = true;
    s_orientation_override_hmirror = hmirror;
    s_orientation_override_vflip = vflip;
    return !s_inited || apply_mount_orientation(s_res);
}

void camera_clear_orientation_override(void)
{
    s_orientation_override_valid = false;
    if (s_inited) apply_mount_orientation(s_res);
}

uint16_t camera_sensor_pid(void)
{
    sensor_t *sensor = esp_camera_sensor_get();
    return sensor ? sensor->id.PID : 0;
}

bool camera_get_effective_orientation(bool *hmirror, bool *vflip)
{
    if (!s_effective_orientation_valid) return false;
    if (hmirror) *hmirror = s_effective_hmirror;
    if (vflip) *vflip = s_effective_vflip;
    return true;
}

/* Map cam_res_t -> esp32-camera framesize + w/h. */
static framesize_t res_to_framesize(cam_res_t r, uint16_t *w, uint16_t *h)
{
    switch (r) {
        case CAM_RES_QVGA: *w = 320;  *h = 240;  return FRAMESIZE_QVGA;
        case CAM_RES_SXGA: *w = 1280; *h = 1024; return FRAMESIZE_SXGA;
        case CAM_RES_HD:   *w = 1280; *h = 720;  return FRAMESIZE_HD;
        case CAM_RES_FHD:  *w = 1920; *h = 1080; return FRAMESIZE_FHD;
        case CAM_RES_VGA:
        default:           *w = 640;  *h = 480;  return FRAMESIZE_VGA;
    }
}

/* Pixel format is part of esp32-camera's driver configuration, not merely a
 * sensor register. Changing only sensor->set_pixformat() leaves the driver's
 * framebuffer/parser configured for the old format; in practice that made
 * JPEG-sized payloads get mislabeled as grayscale. Reinitialize the driver
 * whenever the transport changes between JPEG and native sensor Y8. */
static bool reinit_camera(cam_res_t res, pixformat_t format)
{
    if (s_preset < 1 || s_preset > PRESET_COUNT) {
        ESP_LOGE(TAG, "cannot reinitialize camera without a detected preset");
        return false;
    }

    int preset = s_preset;
    if (s_last_fb) {
        esp_camera_fb_return(s_last_fb);
        s_last_fb = NULL;
    }
    if (s_inited) {
        esp_camera_deinit();
        s_inited = false;
    }

    camera_config_t cfg = PRESETS[preset]->cfg;
    uint16_t w, h;
    cfg.frame_size = res_to_framesize(res, &w, &h);
    cfg.pixel_format = format;
    /* Initialize the sensor at the largest calibration profile. cam_hal's
     * JPEG buffer floor below is sized for it; max-FPS mode later raises the
     * numeric quality to 50, which only makes frames smaller. */
    if (format == PIXFORMAT_JPEG) {
        cfg.jpeg_quality = 15;
        /* Continuous QVGA MJPEG is the throughput profile. Four buffers keep
         * the OV5640/DMA producer running while the USB or UDP consumer copies
         * and packetises the previous image. At larger resolutions the JPEG
         * buffers are substantially bigger, so retain the qualified two-buffer
         * allocation. Synchronized mode explicitly rebuilds this as one buffer
         * below so a cadence tick can never inherit a queue of old frames. */
        if (res == CAM_RES_QVGA) cfg.fb_count = 4;
    }
    if (format == PIXFORMAT_GRAYSCALE) {
        /* Two QVGA Y8 buffers let the camera driver acquire the next frame on
         * core 0 while core 1 scans the previous exact-pixel frame. Direct
         * PSRAM DMA remains deliberately disabled in sdkconfig because it
         * stalled these boards; qualify it separately before any Y8-only A/B.
         * Paced/FREX mode reinitializes this to one buffer below. */
        cfg.fb_count = 2;
        cfg.grab_mode = CAMERA_GRAB_LATEST;
    }

    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "camera reinit format=%d failed: %s",
                 (int)format, esp_err_to_name(err));
        return false;
    }
    apply_mount_orientation(res);

    s_inited = true;
    s_preset = preset;
    s_res = res;
    s_w = w;
    s_h = h;
    s_is_gray = (format == PIXFORMAT_GRAYSCALE);
    s_sync_configured = false;
    load_tuning();
    if (!camera_apply_tuning()) {
        ESP_LOGW(TAG, "one or more persisted sensor tuning controls failed");
    }
    ESP_LOGI(TAG, "camera reinitialized: %ux%u %s", w, h,
             s_is_gray ? "Y8" : "JPEG");
    return true;
}

/* Try one preset. Returns true and fills out_name on a successful probe. */
static bool try_preset(const pin_preset_t *p, char *sensor_name, size_t nname,
                       uint16_t *pid_out)
{
    /* esp_camera_init probes SCCB + ID registers; a wrong pinout either
     * returns an error or finds no sensor. */
    esp_err_t err = esp_camera_init(&p->cfg);
    if (err != ESP_OK) {
        return false;
    }
    /* Read back the detected sensor info. */
    sensor_t *s = esp_camera_sensor_get();
    if (!s) {
        esp_camera_deinit();
        return false;
    }
    apply_mount_orientation(CAM_RES_VGA);
    camera_sensor_info_t *info = esp_camera_sensor_get_info(&s->id);
    if (info && info->name) {
        strncpy(sensor_name, info->name, nname - 1);
        sensor_name[nname - 1] = '\0';
    } else {
        snprintf(sensor_name, nname, "unknown(0x%04x)", s->id.PID);
    }
    *pid_out = s->id.PID;
    /* NOTE: we leave the camera initialised so a subsequent camera_start() is
     * a fast framesize change instead of a full re-probe. */
    return true;
}

cam_detect_result_t camera_detect(void)
{
    cam_detect_result_t res = { .ok = false, .preset = 0,
                                .preset_name = "none",
                                .sensor_name = "none", .pid = 0 };

    static char detected_name[32];   /* persists for the returned result pointer */

    /* Detection is an identity query once the driver is live. Re-probing used
     * to deinitialize the sensor underneath UVC, which immediately removed
     * the composite camera/CDC device from Windows. */
    if (s_inited && s_preset >= 1 && s_preset <= PRESET_COUNT) {
        sensor_t *sensor = esp_camera_sensor_get();
        if (sensor) {
            camera_sensor_info_t *info = esp_camera_sensor_get_info(&sensor->id);
            if (info && info->name) {
                strncpy(detected_name, info->name, sizeof(detected_name) - 1);
                detected_name[sizeof(detected_name) - 1] = '\0';
            } else {
                snprintf(detected_name, sizeof(detected_name),
                         "unknown(0x%04x)", sensor->id.PID);
            }
            res.ok = true;
            res.preset = s_preset;
            res.preset_name = PRESETS[s_preset]->name;
            res.sensor_name = detected_name;
            res.pid = sensor->id.PID;
            return res;
        }
    }

    /* If already inited, deinit first so the probe is clean. */
    if (s_inited) {
        esp_camera_deinit();
        s_inited = false;
        s_preset = 0;
    }

    int forced = CONFIG_FTMCS_CAM_PINSET;
    int first = (forced >= 1 && forced <= PRESET_COUNT) ? forced : 1;
    int last  = (forced >= 1 && forced <= PRESET_COUNT) ? forced : PRESET_COUNT;

    char name[32] = {0};
    for (int i = first; i <= last; i++) {
        const pin_preset_t *p = PRESETS[i];
        ESP_LOGI(TAG, "trying preset %d (%s)...", i, p->name);
        /* small delay so the log line flushes before a possible watchdog
         * during SCCB probing on a wrong pinout. */
        vTaskDelay(pdMS_TO_TICKS(50));
        uint16_t pid = 0;
        if (try_preset(p, name, sizeof(name), &pid)) {
            res.ok = true;
            res.preset = i;
            res.preset_name = p->name;
            strlcpy(detected_name, name, sizeof(detected_name));
            res.sensor_name = detected_name;
            res.pid = pid;
            s_inited = true;
            s_preset = i;
            ESP_LOGI(TAG, "DETECTED: sensor=%s pid=0x%04x preset=%d (%s)",
                     name, pid, i, p->name);
            break;
        } else {
            ESP_LOGI(TAG, "preset %d (%s): no sensor", i, p->name);
        }
    }

    if (!res.ok) {
        ESP_LOGW(TAG, "no camera detected on any preset (tried %d..%d)", first, last);
    }
    return res;
}

bool camera_start(cam_res_t r)
{
    if (s_inited && !s_is_gray && r == s_res) return true;

    /* A format or geometry change must rebuild the driver configuration. */
    if (s_inited) return reinit_camera(r, PIXFORMAT_JPEG);

    /* Not inited: detect first (uses Kconfig forced preset or scans all). */
    cam_detect_result_t d = camera_detect();
    if (!d.ok) {
        ESP_LOGE(TAG, "camera_start: no sensor detected");
        return false;
    }
    bool ok = reinit_camera(r, PIXFORMAT_JPEG);
    if (ok) ESP_LOGI(TAG, "camera running: %s jpeg buffer-profile q%u",
                     d.sensor_name, s_tuning.jpeg_quality);
    return ok;
}

void camera_stop(void)
{
    if (s_inited) {
        if (s_last_fb) {
            esp_camera_fb_return(s_last_fb);
            s_last_fb = NULL;
        }
        esp_camera_deinit();
        s_inited = false;
        s_preset = 0;
        s_w = s_h = 0;
        s_is_gray = false;
        s_sync_configured = false;
        s_effective_orientation_valid = false;
        ESP_LOGI(TAG, "camera stopped");
    }
}

bool camera_running(void) { return s_inited; }

void camera_get_framesize(uint16_t *w, uint16_t *h)
{
    if (w) *w = s_w;
    if (h) *h = s_h;
}

const uint8_t *camera_grab_jpeg(size_t *out_len, int64_t *out_capture_us)
{
    if (!s_inited) {
        if (out_len) *out_len = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    /* Return any previously-held frame before grabbing the next, so we never
     * leak a frame buffer if the caller forgot to release. */
    if (s_last_fb) {
        esp_camera_fb_return(s_last_fb);
        s_last_fb = NULL;
    }
    camera_fb_t *fb = esp_camera_fb_get();
    if (!fb) {
        if (out_len) *out_len = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    /* We asked for JPEG; sanity-check the format. */
    if (fb->format != PIXFORMAT_JPEG) {
        esp_camera_fb_return(fb);
        if (out_len) *out_len = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    s_last_fb = fb;
    if (out_len) *out_len = fb->len;
    /* fb->timestamp is the VSYNC-aligned capture time (struct timeval since
     * boot). Convert to a single microsecond value for the host estimator. */
    if (out_capture_us) {
        *out_capture_us = (int64_t)fb->timestamp.tv_sec * 1000000LL
                        + (int64_t)fb->timestamp.tv_usec;
    }
    /* Fire the strobe GPIO so a logic analyzer / future strobe sees the grab. */
    if (!frex_sync_active()) strobe_gpio_fire();
    /* Return the JPEG byte buffer, NOT the fb struct. camera_release() uses
     * the stored s_last_fb handle to return the buffer to esp32-camera. */
    return fb->buf;
}

void camera_release(const uint8_t *buf)
{
    /* buf is the JPEG byte buffer (fb->buf); the matching fb is in s_last_fb. */
    (void)buf;
    if (s_last_fb) {
        esp_camera_fb_return(s_last_fb);
        s_last_fb = NULL;
    }
}

bool camera_start_grayscale(cam_res_t res)
{
    if (s_inited && s_is_gray && res == s_res) return true;
    if (!s_inited) {
        cam_detect_result_t detected = camera_detect();
        if (!detected.ok) return false;
    }
    return reinit_camera(res, PIXFORMAT_GRAYSCALE);
}

static const uint8_t *camera_grab_gray_impl(size_t *out_len, int *out_y_stride,
                                            int64_t *out_capture_us,
                                            bool emit_strobe)
{
    if (!s_inited || !s_is_gray) {
        if (out_len) *out_len = 0;
        if (out_y_stride) *out_y_stride = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    if (s_last_fb) { esp_camera_fb_return(s_last_fb); s_last_fb = NULL; }
    camera_fb_t *fb = esp_camera_fb_get();
    if (!fb) {
        if (out_len) *out_len = 0;
        if (out_y_stride) *out_y_stride = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    size_t expected = (size_t)s_w * (size_t)s_h;
    if (fb->format != PIXFORMAT_GRAYSCALE || fb->len != expected) {
        ESP_LOGE(TAG, "invalid grayscale frame: format=%d len=%u expected=%u",
                 (int)fb->format, (unsigned)fb->len, (unsigned)expected);
        esp_camera_fb_return(fb);
        if (out_len) *out_len = 0;
        if (out_y_stride) *out_y_stride = 0;
        if (out_capture_us) *out_capture_us = 0;
        return NULL;
    }
    s_last_fb = fb;
    if (out_len) *out_len = fb->len;
    /* OV5640 native grayscale emits one luminance byte per pixel. */
    if (out_y_stride) *out_y_stride = 1;
    if (out_capture_us) {
        *out_capture_us = (int64_t)fb->timestamp.tv_sec * 1000000LL
                        + (int64_t)fb->timestamp.tv_usec;
    }
    /* Fire the strobe so the LA sees the grab instant. */
    if (emit_strobe && !frex_sync_active()) strobe_gpio_fire();
    return fb->buf;
}

const uint8_t *camera_grab_gray(size_t *out_len, int *out_y_stride,
                                int64_t *out_capture_us)
{
    return camera_grab_gray_impl(out_len, out_y_stride, out_capture_us, true);
}

const uint8_t *camera_grab_gray_quiet(size_t *out_len, int *out_y_stride,
                                      int64_t *out_capture_us)
{
    return camera_grab_gray_impl(out_len, out_y_stride, out_capture_us, false);
}

bool camera_is_grayscale(void) { return s_is_gray; }

static bool camera_config_buffering(bool synchronized)
{
    if (!s_inited) return false;
    if (s_sync_configured == synchronized) return true;
    /* esp32-camera doesn't expose runtime grab_mode/fb_count changes directly,
     * so we deinit + reinit with the sync-optimized config. Native-Y keeps a
     * single FIFO buffer. JPEG uses two latest-frame buffers: at 100+ Hz the
     * previous frame can still be queued when the next FREX edge is issued,
     * and consuming it first costs an entire additional sensor period. */
    int preset = s_preset;
    cam_res_t res = s_res;
    bool grayscale = s_is_gray;
    if (preset < 1 || preset > PRESET_COUNT) return false;

    esp_camera_deinit();
    s_inited = false;
    s_last_fb = NULL;

    /* Clone the preset config but override fb_count + grab_mode. */
    camera_config_t cfg = PRESETS[preset]->cfg;
    uint16_t w, h;
    cfg.frame_size = res_to_framesize(res, &w, &h);
    cfg.fb_count = synchronized
        ? (grayscale ? 1 : 2)
        : (!grayscale && res == CAM_RES_QVGA ? 4 : 2);
    cfg.grab_mode = synchronized && grayscale
        ? CAMERA_GRAB_WHEN_EMPTY : CAMERA_GRAB_LATEST;
    cfg.pixel_format = grayscale ? PIXFORMAT_GRAYSCALE : PIXFORMAT_JPEG;
    if (!grayscale) cfg.jpeg_quality = 15;

    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "sync-mode reinit failed: %s", esp_err_to_name(err));
        return false;
    }
    apply_mount_orientation(res);
    s_inited = true;
    s_is_gray = grayscale;
    s_preset = preset;
    s_res = res;
    s_w = w; s_h = h;
    s_sync_configured = synchronized;
    load_tuning();
    if (!camera_apply_tuning()) {
        ESP_LOGW(TAG, "one or more persisted sensor tuning controls failed");
    }
    ESP_LOGI(TAG, "%s mode: %ux%u %s fb_count=%d %s",
             synchronized ? "sync" : "continuous", w, h,
             grayscale ? "gray" : "jpeg", cfg.fb_count,
             cfg.grab_mode == CAMERA_GRAB_WHEN_EMPTY ? "GRAB_WHEN_EMPTY" : "GRAB_LATEST");
    return true;
}

bool camera_config_sync_mode(void)
{
    return camera_config_buffering(true);
}

bool camera_config_continuous_mode(void)
{
    return camera_config_buffering(false);
}

void camera_set_exposure(int level)
{
    if (!s_inited) return;
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return;
    if (level < 0) {
        /* restore auto exposure */
        if (s->set_exposure_ctrl) s->set_exposure_ctrl(s, 1);
        ESP_LOGI(TAG, "exposure: auto");
    } else {
        if (s->set_exposure_ctrl) s->set_exposure_ctrl(s, 0); /* disable AE */
        if (s->set_ae_level)     s->set_ae_level(s, level);   /* signed, sensor units */
        ESP_LOGI(TAG, "exposure: manual level=%d", level);
    }
}

bool camera_set_tracking_exposure(uint16_t lines)
{
    if (!s_inited) return false;
    sensor_t *s = esp_camera_sensor_get();
    if (!s || !s->set_exposure_ctrl || !s->set_aec_value) return false;
    int ctrl = s->set_exposure_ctrl(s, 0);
    int value = s->set_aec_value(s, lines);
    ESP_LOGI(TAG, "tracking exposure: fixed %u lines (%s)", lines,
             ctrl == 0 && value == 0 ? "ok" : "failed");
    return ctrl == 0 && value == 0;
}

bool camera_set_jpeg_quality(uint8_t quality)
{
    if (!s_inited || s_is_gray || quality > 63) return false;
    sensor_t *s = esp_camera_sensor_get();
    if (!s || !s->set_quality) return false;
    int ret = s->set_quality(s, quality);
    ESP_LOGI(TAG, "JPEG quality=%u (%s)", quality, ret == 0 ? "ok" : "failed");
    return ret == 0;
}

bool camera_apply_tuning(void)
{
    if (!s_inited) return true;
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return false;
    int ret = 0;
    if (!s_is_gray && s->set_quality) ret |= s->set_quality(s, s_tuning.jpeg_quality);
    if (s_tuning.exposure_lines < 0) {
        if (s->set_exposure_ctrl) ret |= s->set_exposure_ctrl(s, 1);
    } else {
        if (!s->set_exposure_ctrl || !s->set_aec_value) return false;
        ret |= s->set_exposure_ctrl(s, 0);
        ret |= s->set_aec_value(s, s_tuning.exposure_lines);
    }
    if (s_tuning.gain < 0) {
        if (s->set_gain_ctrl) ret |= s->set_gain_ctrl(s, 1);
    } else {
        if (!s->set_gain_ctrl || !s->set_agc_gain) return false;
        ret |= s->set_gain_ctrl(s, 0);
        ret |= s->set_agc_gain(s, s_tuning.gain);
    }
    if (s_tuning.white_balance == 5) {
        if (s->set_whitebal) ret |= s->set_whitebal(s, 0);
        if (s->set_awb_gain) ret |= s->set_awb_gain(s, 0);
    } else {
        if (s->set_whitebal) ret |= s->set_whitebal(s, 1);
        if (s->set_awb_gain) ret |= s->set_awb_gain(s, 1);
        if (s->set_wb_mode) ret |= s->set_wb_mode(s, s_tuning.white_balance);
    }
    if (s->set_brightness) ret |= s->set_brightness(s, s_tuning.brightness);
    if (s->set_contrast) ret |= s->set_contrast(s, s_tuning.contrast);
    if (s->set_saturation) ret |= s->set_saturation(s, s_tuning.saturation);
    if (s->set_sharpness) ret |= s->set_sharpness(s, s_tuning.sharpness);
    ESP_LOGI(TAG,
             "tuning: q=%u exp=%d gain=%d wb=%u bri=%d con=%d sat=%d sharp=%d (%s)",
             s_tuning.jpeg_quality, s_tuning.exposure_lines, s_tuning.gain,
             s_tuning.white_balance, s_tuning.brightness, s_tuning.contrast,
             s_tuning.saturation, s_tuning.sharpness, ret == 0 ? "ok" : "failed");
    return ret == 0;
}

bool camera_set_tuning(const camera_tuning_t *tuning, bool persist)
{
    if (!tuning_valid(tuning)) return false;
    s_tuning = *tuning;
    s_tuning_loaded = true;
    if (persist) {
        nvs_handle_t handle;
        if (nvs_open("cam_tune", NVS_READWRITE, &handle) != ESP_OK) return false;
        esp_err_t err = nvs_set_blob(handle, "profile", &s_tuning, sizeof(s_tuning));
        if (err == ESP_OK) err = nvs_commit(handle);
        nvs_close(handle);
        if (err != ESP_OK) return false;
    }
    return camera_apply_tuning();
}

void camera_get_tuning(camera_tuning_t *out)
{
    if (!out) return;
    load_tuning();
    *out = s_tuning;
}

bool camera_enable_fast_tracking(void)
{
    if (!s_inited || s_res != CAM_RES_QVGA) return false;
    sensor_t *s = esp_camera_sensor_get();
    if (!s || s->id.PID != 0x5640 || !s->set_res_raw || !s->set_reg) {
        return false;
    }

    if (s_is_gray) {
        /* Zephyr's maintained OV5640 DVP QVGA geometry: full 4:3 sensor field,
         * 2:1 sensor binning, then ISP scaling to exact 320x240 output. The
         * 1556x1000 timing envelope is substantially smaller than esp-camera's
         * stock 2060x984 envelope while retaining the same field of view.
         * Run at the ESP32-S3's documented 40 MHz DVP ceiling. */
        int ret = camera_set_tracking_subsample(2) ? 0 : -1;
        uint32_t actual_mhz = 0;
        if (ret != 0 ||
            !camera_set_tracking_pclk(s_tracking_pclk_mhz, &actual_mhz)) {
            ESP_LOGW(TAG, "OV5640 native-Y8 QVGA profile failed: %d", ret);
            return false;
        }
        ret |= s->set_reg(s, 0x3a02, 0xffff, 0x03e8);
        ret |= s->set_reg(s, 0x3a14, 0xffff, 0x03e8);
        if (ret != 0 || !apply_mount_orientation(s_res)) return false;
        ESP_LOGI(TAG,
                 "OV5640 native-Y8 QVGA DVP profile active (PCLK=%lu MHz)",
                 (unsigned long)actual_mhz);
        return true;
    }

    /* High-rate OV5640 JPEG QVGA profile. Unlike the previous experimental
     * reduced window, this keeps the documented full-array crop, 2:1 sensor
     * binning and ISP scaling, so field of view and image geometry remain
     * unchanged. Do not overwrite 0x3820/0x3821 here: those contain the
     * persisted hmirror/vflip orientation bits. */
    int ret = s->set_res_raw(s,
                             0, 4, 2623, 1947,
                             16, 6,
                             1896, 984,
                             320, 240,
                             true, true);
    ret |= s->set_reg(s, 0x3035, 0xff, 0x14);
    /* 0x60 is the highest sustained-stable clock measured on the installed
     * modules (~51.5 centroid frames/s). 0x68 and 0x70 initially ran faster
     * but then lost frames and aborted the control connection. */
    ret |= s->set_reg(s, 0x3036, 0xff, 0x60);
    ret |= s->set_reg(s, 0x3c07, 0xff, 0x08);
    ret |= s->set_reg(s, 0x3c09, 0xff, 0x1c);
    ret |= s->set_reg(s, 0x3c0a, 0xff, 0x9c);
    ret |= s->set_reg(s, 0x3c0b, 0xff, 0x40);
    ret |= s->set_reg(s, 0x3618, 0xff, 0x00);
    ret |= s->set_reg(s, 0x3612, 0xff, 0x29);
    ret |= s->set_reg(s, 0x3708, 0xff, 0x64);
    ret |= s->set_reg(s, 0x3709, 0xff, 0x52);
    ret |= s->set_reg(s, 0x370c, 0xff, 0x03);
    ret |= s->set_reg(s, 0x3a02, 0xffff, 0x03d8);
    ret |= s->set_reg(s, 0x3a14, 0xffff, 0x03d8);
    /* Ratio 2 is the highest stable cadence on these modules. Ratio 1 caused
     * severe Wi-Fi packet loss and intermittent control-plane starvation even
     * though the detector itself remained alive. */
    ret |= s->set_reg(s, 0x3824, 0xff, 0x02);
    if (!s_is_gray) {
        ret |= s->set_reg(s, 0x4001, 0xff, 0x02);
        ret |= s->set_reg(s, 0x4004, 0xff, 0x02);
        ret |= s->set_reg(s, 0x4713, 0xff, 0x03);
        ret |= s->set_reg(s, 0x4407, 0xff, 0x04);
        ret |= s->set_reg(s, 0x460b, 0xff, 0x35);
        ret |= s->set_reg(s, 0x460c, 0xff, 0x22);
        ret |= s->set_reg(s, 0x5001, 0xff, 0xa3);
    }
    if (ret != 0) {
        ESP_LOGW(TAG, "OV5640 high-rate QVGA profile failed: %d", ret);
        return false;
    }
    if (!apply_mount_orientation(s_res)) return false;
    ESP_LOGI(TAG, "OV5640 high-rate QVGA profile active (%s)",
             s_is_gray ? "Y8" : "JPEG");
    return true;
}

bool camera_set_tracking_pclk(uint32_t requested_mhz, uint32_t *actual_mhz)
{
    if (actual_mhz) *actual_mhz = 0;
    if (!s_inited || !s_is_gray || s_res != CAM_RES_QVGA) return false;
    sensor_t *s = esp_camera_sensor_get();
    if (!s || s->id.PID != 0x5640 || !s->set_pll) return false;

    if (requested_mhz < 12) requested_mhz = 12;
    if (requested_mhz > 40) requested_mhz = 40;
    /* Espressif's OV5640 clock equation for this exact profile is:
     *   PCLK = XCLK * multiplier / 20
     * (sys_div=1, no root_2x, PCLK root /2, manual PCLK /4).
     * Derive the integer multiplier from the configured XCLK and cap the
     * result at the S3's 40 MHz DVP limit. This remains truthful for the
     * supported 8..27 MHz Kconfig range instead of only at XCLK=20 MHz. */
    const uint32_t xclk_mhz = CONFIG_FTMCS_CAM_XCLK_MHZ;
    uint32_t multiplier;
    uint32_t pclk_div = 4U;
    bool fast_sysclk = false;
#ifdef CONFIG_FTMCS_TRACKING_FAST_SYSCLK
    if (requested_mhz >= 40U) {
        /* Sensor cadence is SYSCLK/(HTS*VTS), so simply holding PCLK at the
         * S3's 40 MHz ceiling leaves the full-field 1556x1000 profile at
         * about 51.4 FPS. Use the documented 8-bit PLL mode while retaining
         * the qualified root tree. At the qualified 20 MHz XCLK this is
         * multiplier=38 and pclk_div=5: VCO=760 MHz, SCLK=95 MHz, and
         * PCLK=38 MHz. The node-2 multiplier-19 canary measured 30.15 FPS,
         * proving cadence scales with this post-mode SCLK rather than the
         * proposed low-VCO equivalence. This profile remains below the
         * OV5640 800 MHz VCO and ESP32-S3 40 MHz DVP limits. */
        multiplier = (760U + xclk_mhz / 2U) / xclk_mhz;
        const uint32_t max_vco_multiplier = 800U / xclk_mhz;
        if (multiplier > max_vco_multiplier) multiplier = max_vco_multiplier;
        pclk_div = 5U;
        fast_sysclk = true;
    } else
#endif
    {
        const uint32_t max_multiplier = (40U * 20U) / xclk_mhz;
        multiplier = (requested_mhz * 20U + xclk_mhz / 2U) / xclk_mhz;
        if (multiplier > max_multiplier) multiplier = max_multiplier;
    }
    if (multiplier < 4U) multiplier = 4U;
    const uint32_t actual_khz = fast_sysclk
        ? (xclk_mhz * multiplier * 1000U) / (4U * pclk_div)
        : (xclk_mhz * multiplier * 1000U) / (5U * pclk_div);
    const uint32_t sysclk_khz = fast_sysclk
        ? (xclk_mhz * multiplier * 1000U) / 8U
        : (xclk_mhz * multiplier * 1000U) / 10U;
    const uint32_t programmed_mhz = (actual_khz + 500U) / 1000U;
    int ret;
    if (fast_sysclk) {
        /* Register-level topology: pre-divider /1 and the qualified roots.
         * The upstream set_pll parameter names
         * are swapped by the OV5640 wrapper, so keep this separate from the
         * qualified standard call and verify every resulting register. */
        ret = s->set_pll(s, 0, (int)multiplier, 1, 0, 1,
                         1, 1, (int)pclk_div);
    } else {
        ret = s->set_pll(s, 0, (int)multiplier, 1, 0, 1,
                         1, 1, (int)pclk_div);
    }
    if (ret == 0 && fast_sysclk) {
        /* Change only the bit-mode nibble while preserving the register's
         * upper control bits and the qualified root tree from set_pll. */
        ret = s->set_reg(s, 0x3034, 0x0f, 0x08);
    }
    if (ret == 0 && fast_sysclk && s->get_reg) {
        const int pll0 = s->get_reg(s, 0x3034, 0xff);
        const int pll1 = s->get_reg(s, 0x3035, 0xff);
        const int pll2 = s->get_reg(s, 0x3036, 0xff);
        const int pll3 = s->get_reg(s, 0x3037, 0xff);
        const int root = s->get_reg(s, 0x3108, 0xff);
        const int div = s->get_reg(s, 0x3824, 0xff);
        if (pll0 < 0 || (pll0 & 0x0f) != 0x08 ||
            pll1 != 0x11 || pll2 != (int)multiplier || pll3 != 0x01 ||
            root != 0x16 || div != (int)pclk_div) {
            ESP_LOGE(TAG,
                     "fast tracking PLL readback failed: 3034=%02x 3035=%02x 3036=%02x 3037=%02x 3108=%02x 3824=%02x",
                     pll0, pll1, pll2, pll3, root, div);
            ret = -1;
        }
    }
    if (ret != 0) {
        ESP_LOGW(TAG, "tracking PLL request %lu MHz failed: %d",
                 (unsigned long)requested_mhz, ret);
        if (fast_sysclk) {
            /* Fail closed and restore the already-qualified 40 MHz baseline.
             * set_pll rewrites both the root tree and 10-bit mode, so a failed
             * experimental readback cannot leave a half-applied clock tree. */
            const uint32_t baseline_multiplier = (40U * 20U) / xclk_mhz;
            const int rollback = s->set_pll(s, 0, (int)baseline_multiplier,
                                            1, 0, 1, 1, 1, 4);
            ESP_LOGW(TAG, "tracking PLL rollback %s",
                     rollback == 0 ? "restored baseline" : "FAILED");
        }
        return false;
    }
    if (actual_mhz) *actual_mhz = programmed_mhz;
    /* Retain the requested tier. The fast profile deliberately reports a
     * 38 MHz DVP clock for the 40 MHz tuning tier; storing the
     * value would silently fall back to the slower profile on the next mode
     * start. */
    s_tracking_pclk_mhz = requested_mhz;
    ESP_LOGI(TAG,
             "native-Y8 tracking clocks: requested_pclk=%lu multiplier=%lu pclk_div=%lu SYSCLK=%lu.%03lu PCLK=%lu.%03lu MHz profile=%s",
             (unsigned long)requested_mhz, (unsigned long)multiplier,
             (unsigned long)pclk_div,
             (unsigned long)(sysclk_khz / 1000U),
             (unsigned long)(sysclk_khz % 1000U),
             (unsigned long)(actual_khz / 1000U),
             (unsigned long)(actual_khz % 1000U),
             fast_sysclk ? "fast-sysclk" : "standard");
    return true;
}

bool camera_set_tracking_subsample(uint8_t factor)
{
    if (!s_inited || !s_is_gray || s_res != CAM_RES_QVGA ||
        (factor != 2 && factor != 4)) return false;
    sensor_t *s = esp_camera_sensor_get();
    if (!s || s->id.PID != 0x5640 || !s->set_res_raw || !s->set_reg) {
        return false;
    }

    uint16_t total_x = factor == 4 ? 800 : 1556;
    uint16_t total_y = factor == 4 ? 500 : 1000;
    int ret = s->set_res_raw(s,
                             8, 2, 2615, 1953,
                             4, 2,
                             total_x, total_y,
                             320, 240,
                             true, true);
    /* set_res_raw's binning flag selects 0x31 (2x). The OV5640 increment
     * encoding 0x71 samples one of every four photosites while maintaining
     * the full sensor window; the ISP still scales to exact QVGA. */
    if (factor == 4) {
        ret |= s->set_reg(s, 0x3814, 0xff, 0x71);
        ret |= s->set_reg(s, 0x3815, 0xff, 0x71);
    }
    ret |= s->set_reg(s, 0x3a02, 0xffff, total_y);
    ret |= s->set_reg(s, 0x3a14, 0xffff, total_y);
    if (ret != 0) {
        ESP_LOGW(TAG, "native-Y8 %ux subsample profile failed: %d", factor, ret);
        return false;
    }
    ESP_LOGI(TAG, "native-Y8 sampling=%ux timing=%ux%u output=320x240",
             factor, total_x, total_y);
    return true;
}

bool camera_enable_high_rate_stream(uint32_t requested_fps)
{
    if (!s_inited || s_is_gray) return false;
    if (s_res == CAM_RES_QVGA) {
        sensor_t *s = esp_camera_sensor_get();
        if (!s || s->id.PID != 0x5640 || !s->set_res_raw || !s->set_reg) {
            return false;
        }

        /* The old all-or-nothing max profile used multiplier 0x60
         * (~57.6 MHz PCLK). Two modules sustained it, but the third OV5640
         * produced invalid entropy. Expose discrete, conservative PLL tiers
         * so UVC COMMIT rate selection performs a real integrity sweep rather
         * than claiming 120 FPS from one overclock. */
        const uint8_t multiplier = requested_fps <= 50 ? 0x30 :
            requested_fps <= 60 ? 0x38 :
            requested_fps <= 90 ? 0x48 :
            requested_fps < 120 ? 0x50 : 0x60;
        /* Above 50 FPS, clocking the existing 1896x984 full-field timing
         * envelope harder is not enough: FREX still takes about 50 ms on the
         * installed modules. Turbo preview uses a centred 640x480 raw ROI with
         * the OV5640 driver's maintained 2x-binning mode, yielding native
         * 320x240 and a 1600x500 timing envelope. Linux's maintained OV5640
         * DVP modes retain HTS=1600 even at QVGA; an 800-clock experiment
         * produced no framebuffers on the installed modules. This deliberately trades
         * field of view for sensor cadence; <=50 FPS retains the full field for
         * calibration. A prior 0x71 full-field 4x-subsampling experiment was
         * rejected because these modules produced no DVP framebuffers. */
        const bool turbo_roi = requested_fps > 50;
        const uint16_t total_x = turbo_roi ? 1600 : 1896;
        /* The 2x-binned ROI has 240 active output rows. Keeping the earlier
         * 500-row VTS capped measured output near 60 FPS regardless of the
         * 100/120 PLL tier. Use 300 rows above 90 Hz: enough vertical blanking
         * for the OV5640 while allowing about 100 physical frames/s. */
        const uint16_t total_y = turbo_roi
            ? (requested_fps > 90 ? 300 : 500)
            : 984;
        int ret = s->set_res_raw(s,
                                 turbo_roi ? 992 : 0,
                                 turbo_roi ? 736 : 4,
                                 turbo_roi ? 1631 : 2623,
                                 turbo_roi ? 1215 : 1947,
                                 turbo_roi ? 0 : 16,
                                 turbo_roi ? 0 : 6,
                                 total_x, total_y,
                                 320, 240,
                                 !turbo_roi, true);
        ret |= s->set_reg(s, 0x3035, 0xff, 0x14);
        ret |= s->set_reg(s, 0x3036, 0xff, multiplier);
        ret |= s->set_reg(s, 0x3c07, 0xff, 0x08);
        ret |= s->set_reg(s, 0x3c09, 0xff, 0x1c);
        ret |= s->set_reg(s, 0x3c0a, 0xff, 0x9c);
        ret |= s->set_reg(s, 0x3c0b, 0xff, 0x40);
        ret |= s->set_reg(s, 0x3618, 0xff, 0x00);
        ret |= s->set_reg(s, 0x3612, 0xff, 0x29);
        ret |= s->set_reg(s, 0x3708, 0xff, 0x64);
        ret |= s->set_reg(s, 0x3709, 0xff, 0x52);
        ret |= s->set_reg(s, 0x370c, 0xff, 0x03);
        ret |= s->set_reg(s, 0x3a02, 0xffff, total_y);
        ret |= s->set_reg(s, 0x3a14, 0xffff, total_y);
        /* 0x60 would otherwise drive the JPEG DVP output at roughly 48 MHz,
         * above the ESP32-S3 camera peripheral's qualified 40 MHz ceiling.
         * A /3 output divider keeps 120 Hz sensor timing independent while
         * presenting about 32 MHz to DVP. Lower tiers stay at /2. */
        ret |= s->set_reg(s, 0x3824, 0xff,
                          requested_fps >= 120 ? 0x03 : 0x02);
        ret |= s->set_reg(s, 0x4001, 0xff, 0x02);
        ret |= s->set_reg(s, 0x4004, 0xff, 0x02);
        ret |= s->set_reg(s, 0x4713, 0xff, 0x03);
        ret |= s->set_reg(s, 0x4407, 0xff, 0x04);
        ret |= s->set_reg(s, 0x460b, 0xff, 0x35);
        ret |= s->set_reg(s, 0x460c, 0xff, 0x22);
        ret |= s->set_reg(s, 0x5001, 0xff, 0xa3);
        if (ret != 0) {
            ESP_LOGW(TAG, "OV5640 preview PLL tier failed: %d", ret);
            return false;
        }
        ESP_LOGI(TAG,
                 "OV5640 QVGA preview tier: request=%lu multiplier=0x%02x geometry=%s timing=%ux%u",
                 (unsigned long)requested_fps, multiplier,
                 turbo_roi ? "central-ROI-2x" : "full-field-2x",
                 total_x, total_y);
        return true;
    }

    sensor_t *s = esp_camera_sensor_get();
    if (!s || s->id.PID != 0x5640 || !s->set_reg) return false;

    /* esp32-camera deliberately configures OV5640 JPEG modes near a 10 MHz
     * PCLK. The S3 has already sustained this 57.6 MHz profile at QVGA. Keep
     * the driver's resolution-specific crop/scaling registers and change only
     * the PLL/output divider path for a controlled larger-mode experiment. */
    int ret = s->set_reg(s, 0x3035, 0xff, 0x14);
    ret |= s->set_reg(s, 0x3036, 0xff, 0x60);
    ret |= s->set_reg(s, 0x3824, 0xff, 0x02);
    ret |= s->set_reg(s, 0x460b, 0xff, 0x35);
    ret |= s->set_reg(s, 0x460c, 0xff, 0x22);
    if (ret != 0) {
        ESP_LOGW(TAG, "OV5640 high-rate %ux%u PLL profile failed: %d",
                 s_w, s_h, ret);
        return false;
    }
    ESP_LOGI(TAG, "OV5640 high-rate %ux%u PLL profile active", s_w, s_h);
    return true;
}
