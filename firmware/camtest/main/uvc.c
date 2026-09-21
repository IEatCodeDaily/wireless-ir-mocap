/*
 * uvc.c -- present the camera as a plain USB webcam on the OTG port.
 *
 * The host sees a standard UVC device, so cv2.VideoCapture() / OBS / the
 * Windows Camera app read it with no custom protocol. The sensor is already
 * running by the time the host opens the stream: doing esp_camera_init() from
 * inside TinyUSB's COMMIT callback is slow enough that Windows gives up
 * building the DirectShow graph, so bring-up happens at boot instead.
 */

#include "uvc.h"

#include <string.h>

#include "cam.h"
#include "esp_camera.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "usb_device_uvc.h"

static const char *TAG = "uvc";

/* One VGA JPEG is a few tens of kB; 128 kB leaves headroom for a busy frame
 * without a second PSRAM allocation per transfer. */
#define UVC_BUFFER_SIZE (128 * 1024)

static uint8_t   *s_buffer;
static uvc_fb_t   s_fb;
static camera_fb_t *s_current;
static bool       s_started;

static esp_err_t start_cb(uvc_format_t format, int width, int height, int rate,
                          void *ctx)
{
    (void)format; (void)ctx;
    ESP_LOGI(TAG, "host opened stream: %dx%d @ %d fps", width, height, rate);
    /* The sensor is already running from boot. Honour a resolution the host
     * negotiates only if it differs, since re-init drops frames. */
    cam_settings_t s;
    if (cam_settings(&s) == ESP_OK && s.width == width && s.height == height) {
        return ESP_OK;
    }
    return cam_restart((uint16_t)width, (uint16_t)height, 12);
}

static uvc_fb_t *fb_get_cb(void *ctx)
{
    (void)ctx;
    /* Goes through camtest_frame_get so a `cam res` cannot deinit the driver
     * while this frame is in flight. The lock is released in fb_return_cb. */
    if (camtest_frame_get(&s_current) != ESP_OK || !s_current) {
        s_current = NULL;
        cam_count_grab_failure();
        return NULL;
    }
    s_fb.buf       = s_current->buf;
    s_fb.len       = s_current->len;
    s_fb.width     = s_current->width;
    s_fb.height    = s_current->height;
    s_fb.format    = UVC_FORMAT_JPEG;
    s_fb.timestamp = s_current->timestamp;
    cam_count_frame(s_current->len);
    return &s_fb;
}

static void fb_return_cb(uvc_fb_t *fb, void *ctx)
{
    (void)fb; (void)ctx;
    if (s_current) {
        camtest_frame_return(s_current);
        s_current = NULL;
    }
}

static void stop_cb(void *ctx)
{
    (void)ctx;
    ESP_LOGI(TAG, "host closed stream");
    /* Leave the sensor running: the console knobs stay useful between host
     * sessions, and re-init on every reconnect is what makes a webcam feel
     * broken. */
}

esp_err_t uvc_start(void)
{
    if (s_started) return ESP_OK;

    s_buffer = heap_caps_malloc(UVC_BUFFER_SIZE, MALLOC_CAP_SPIRAM);
    if (!s_buffer) {
        ESP_LOGE(TAG, "cannot allocate %d byte UVC buffer", UVC_BUFFER_SIZE);
        return ESP_ERR_NO_MEM;
    }

    uvc_device_config_t cfg = {
        .format = UVC_FORMAT_JPEG,
        .uvc_buffer = s_buffer,
        .uvc_buffer_size = UVC_BUFFER_SIZE,
        .start_cb = start_cb,
        .fb_get_cb = fb_get_cb,
        .fb_return_cb = fb_return_cb,
        .stop_cb = stop_cb,
        .cb_ctx = NULL,
    };
    esp_err_t err = uvc_device_config(0, &cfg);
    if (err != ESP_OK) return err;

    err = uvc_device_init();
    if (err != ESP_OK) return err;

    s_started = true;
    ESP_LOGI(TAG, "UVC device up; host should see a webcam");
    return ESP_OK;
}

bool uvc_started(void) { return s_started; }

void uvc_print_stats(void)
{
    uvc_device_stats_t u = {0};
    uvc_device_get_stats(&u);
    cam_counters_t c;
    cam_counters(&c);
    printf("uvc:  started=%d commits=%" PRIu32 " stream_starts=%" PRIu32
           " transfers=%" PRIu32 "/%" PRIu32 " rejects=%" PRIu32
           " pkt_err=%" PRIu32 "\n",
           s_started, u.commits, u.stream_starts,
           u.transfer_completions, u.transfer_starts,
           u.transfer_rejects, u.packet_errors);
    printf("cam:  frames=%" PRIu32 " grab_fail=%" PRIu32
           " last=%" PRIu32 "B total=%llu B\n",
           c.frames, c.grab_failures, c.last_bytes,
           (unsigned long long)c.bytes);
}
