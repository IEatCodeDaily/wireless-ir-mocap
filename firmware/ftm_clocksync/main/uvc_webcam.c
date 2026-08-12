/*
 * uvc_webcam.c -- see uvc_webcam.h.
 *
 * Wraps esp_camera_fb_get/return as UVC callbacks. The usb_device_uvc
 * component handles all USB protocol details; we just provide frames.
 */
#include "uvc_webcam.h"

#include <string.h>

#include "esp_camera.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "sensor.h"

#include "camera_capture.h"
#include "usb_device_uvc.h"

static const char *TAG = "uvc_webcam";
#define UVC_BUFFER_SIZE (64 * 1024)   /* > one VGA JPEG (~10-30 KB) */

static bool         s_running = false;
static bool         s_arm_camera = true;  /* false = CDC-only (frame_sync owns the camera) */
static uint8_t     *s_uvc_buf = NULL;
static uvc_fb_t     s_last_fb;
static camera_fb_t *s_current_fb = NULL;  /* tracked across get/return */

/* ---- UVC callbacks ---- */

static esp_err_t on_start(uvc_format_t fmt, int w, int h, int rate, void *ctx)
{
    ESP_LOGI(TAG, "host opened: %dx%d @%d fmt=%d (arm_camera=%d)", w, h, rate, fmt, s_arm_camera);
    if (!s_arm_camera) {
        /* CDC-only mode (frame_sync owns the camera). Don't touch it; the UVC
         * stream simply produces no frames. No host should open it in this mode. */
        return ESP_OK;
    }
    cam_res_t res = CAM_RES_VGA;
    if (!camera_start(res)) {
        ESP_LOGE(TAG, "camera_start failed");
        return ESP_FAIL;
    }
    /* Force JPEG pixel format (LIVE_TRACK may have left YUV422). */
    sensor_t *s = esp_camera_sensor_get();
    if (s && s->set_pixformat) s->set_pixformat(s, PIXFORMAT_JPEG);
    return ESP_OK;
}

static uvc_fb_t *on_fb_get(void *ctx)
{
    if (!s_arm_camera) return NULL;   /* CDC-only: don't compete for the camera */
    if (s_current_fb) { esp_camera_fb_return(s_current_fb); s_current_fb = NULL; }
    s_current_fb = esp_camera_fb_get();
    if (!s_current_fb) return NULL;
    s_last_fb.buf       = s_current_fb->buf;
    s_last_fb.len       = s_current_fb->len;
    s_last_fb.width     = s_current_fb->width;
    s_last_fb.height    = s_current_fb->height;
    s_last_fb.format    = UVC_FORMAT_JPEG;
    s_last_fb.timestamp = s_current_fb->timestamp;
    return &s_last_fb;
}

static void on_fb_return(uvc_fb_t *fb, void *ctx)
{
    (void)fb;
    if (s_current_fb) { esp_camera_fb_return(s_current_fb); s_current_fb = NULL; }
}

static void on_stop(void *ctx)
{
    ESP_LOGI(TAG, "host closed webcam");
    if (s_current_fb) { esp_camera_fb_return(s_current_fb); s_current_fb = NULL; }
}

/* ---- public API ---- */

bool uvc_webcam_start(bool arm_camera)
{
    if (s_running) return true;

    s_arm_camera = arm_camera;
    s_uvc_buf = heap_caps_malloc(UVC_BUFFER_SIZE, MALLOC_CAP_SPIRAM);
    if (!s_uvc_buf) {
        ESP_LOGE(TAG, "alloc %d-byte UVC buffer failed", UVC_BUFFER_SIZE);
        return false;
    }

    uvc_device_config_t config = {
        .uvc_buffer = s_uvc_buf,
        .uvc_buffer_size = UVC_BUFFER_SIZE,
        .start_cb    = on_start,
        .fb_get_cb   = on_fb_get,
        .fb_return_cb= on_fb_return,
        .stop_cb     = on_stop,
        .cb_ctx      = NULL,
    };
    esp_err_t err = uvc_device_config(0, &config);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "uvc_device_config: %s", esp_err_to_name(err));
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    err = uvc_device_init();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "uvc_device_init: %s", esp_err_to_name(err));
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    s_running = true;
    ESP_LOGI(TAG, "UVC webcam active — PC sees a new webcam device");
    return true;
}

bool uvc_webcam_running(void) { return s_running; }

void uvc_webcam_stop(void)
{
    s_running = false;
    ESP_LOGI(TAG, "stopped");
}
