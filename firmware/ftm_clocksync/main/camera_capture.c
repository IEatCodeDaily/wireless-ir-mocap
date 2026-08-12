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

// Camera subsystem always enabled on the thesis ESP32-S3 boards (see
// camera_cmd.c for why the Kconfig guard was removed).
#include <string.h>

#include "esp_camera.h"
#include "esp_log.h"
#include "esp_heap_caps.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sensor.h"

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
static bool           s_is_gray = false;   /* YUV422 (true) vs JPEG (false) */
/* The most recently grabbed frame buffer. Kept here so camera_release() can
 * return it to esp32-camera after the TCP server has sent the JPEG bytes.
 * (Single-client, single-threaded server, so one slot is enough.) */
static camera_fb_t   *s_last_fb = NULL;

/* Map cam_res_t -> esp32-camera framesize + w/h. */
static framesize_t res_to_framesize(cam_res_t r, uint16_t *w, uint16_t *h)
{
    switch (r) {
        case CAM_RES_SXGA: *w = 1280; *h = 1024; return FRAMESIZE_SXGA;
        case CAM_RES_VGA:
        default:           *w = 640;  *h = 480;  return FRAMESIZE_VGA;
    }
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

    /* If already inited, deinit first so the probe is clean. */
    if (s_inited) {
        esp_camera_deinit();
        s_inited = false;
        s_preset = 0;
    }

    int forced = CONFIG_FTMCS_CAM_PINSET;
    int first = (forced >= 1 && forced <= PRESET_COUNT) ? forced : 1;
    int last  = (forced >= 1 && forced <= PRESET_COUNT) ? forced : PRESET_COUNT;

    static char detected_name[32];   /* persists for the returned result pointer */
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
            strncpy(detected_name, name, sizeof(detected_name) - 1);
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
    if (s_inited && r == s_res) {
        /* already running at this resolution */
        return true;
    }
    /* If inited but resolution differs, re-init with the new framesize. */
    if (s_inited) {
        sensor_t *s = esp_camera_sensor_get();
        if (s) {
            uint16_t w, h;
            framesize_t fs = res_to_framesize(r, &w, &h);
            s->set_framesize(s, fs);
            s_res = r;
            s_w = w; s_h = h;
            ESP_LOGI(TAG, "switched framesize to %ux%u", w, h);
            return true;
        }
    }
    /* Not inited: detect first (uses Kconfig forced preset or scans all). */
    cam_detect_result_t d = camera_detect();
    if (!d.ok) {
        ESP_LOGE(TAG, "camera_start: no sensor detected");
        return false;
    }
    /* set the requested framesize via the sensor handle */
    sensor_t *s = esp_camera_sensor_get();
    if (!s) {
        ESP_LOGE(TAG, "camera_start: no sensor handle");
        return false;
    }
    uint16_t w, h;
    framesize_t fs = res_to_framesize(r, &w, &h);
    s->set_framesize(s, fs);
    s_res = r;
    s_w = w; s_h = h;
    ESP_LOGI(TAG, "camera running: %s %ux%u jpeg q%d", d.sensor_name, w, h, 10);
    return true;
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
    strobe_gpio_fire();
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
    /* Ensure inited + at the requested framesize first. */
    if (!s_inited) {
        if (!camera_start(res)) return false;
    } else if (res != s_res) {
        sensor_t *s = esp_camera_sensor_get();
        if (s) {
            uint16_t w, h;
            s->set_framesize(s, res_to_framesize(res, &w, &h));
            s_res = res; s_w = w; s_h = h;
        }
    }
    sensor_t *s = esp_camera_sensor_get();
    if (!s || !s->set_pixformat) {
        ESP_LOGE(TAG, "cannot switch pixel format");
        return false;
    }
    /* Switch to YUV422. The detector reads only Y bytes (every other byte). */
    if (s->set_pixformat(s, PIXFORMAT_YUV422) != 0) {
        ESP_LOGE(TAG, "set_pixformat(YUV422) failed");
        return false;
    }
    s_is_gray = true;
    /* Release any JPEG frame held from before the switch. */
    if (s_last_fb) { esp_camera_fb_return(s_last_fb); s_last_fb = NULL; }
    ESP_LOGI(TAG, "grayscale (YUV422) %ux%u", s_w, s_h);
    return true;
}

const uint8_t *camera_grab_gray(size_t *out_len, int *out_y_stride,
                                int64_t *out_capture_us)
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
    s_last_fb = fb;
    if (out_len) *out_len = fb->len;
    /* YUV422 packs Y,U,Y,V so consecutive Y samples are 2 bytes apart. */
    if (out_y_stride) *out_y_stride = 2;
    if (out_capture_us) {
        *out_capture_us = (int64_t)fb->timestamp.tv_sec * 1000000LL
                        + (int64_t)fb->timestamp.tv_usec;
    }
    /* Fire the strobe so the LA sees the grab instant. */
    strobe_gpio_fire();
    return fb->buf;
}

bool camera_is_grayscale(void) { return s_is_gray; }

bool camera_config_sync_mode(void)
{
    if (!s_inited) return false;
    /* esp32-camera doesn't expose runtime grab_mode/fb_count changes directly,
     * so we deinit + reinit with the sync-optimized config. The pin preset is
     * already known (s_preset); we rebuild the camera_config_t with fb_count=1
     * and GRAB_WHEN_EMPTY. */
    int preset = s_preset;
    cam_res_t res = s_res;
    if (preset < 1 || preset > PRESET_COUNT) return false;

    esp_camera_deinit();
    s_inited = false;
    s_last_fb = NULL;

    /* Clone the preset config but override fb_count + grab_mode. */
    camera_config_t cfg = PRESETS[preset]->cfg;
    uint16_t w, h;
    cfg.frame_size = res_to_framesize(res, &w, &h);
    cfg.fb_count = 1;
    cfg.grab_mode = CAMERA_GRAB_WHEN_EMPTY;
    cfg.pixel_format = PIXFORMAT_JPEG;
    s_is_gray = false;

    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "sync-mode reinit failed: %s", esp_err_to_name(err));
        return false;
    }
    s_inited = true;
    s_preset = preset;
    s_res = res;
    s_w = w; s_h = h;
    ESP_LOGI(TAG, "sync mode: %ux%u fb_count=1 GRAB_WHEN_EMPTY", w, h);
    return true;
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
