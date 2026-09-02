/*
 * uvc_webcam.c -- see uvc_webcam.h.
 *
 * Wraps esp_camera_fb_get/return as UVC callbacks. The usb_device_uvc
 * component handles all USB protocol details; we just provide frames.
 */
#include "uvc_webcam.h"

#include <stdio.h>
#include <string.h>

#include "esp_camera.h"
#include "esp_crc.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "jpeg_decoder.h"
#include "sensor.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

#include "camera_capture.h"
#include "camera_frex_sync.h"
#include "node_config.h"
#include "strobe_gpio.h"
#include "usb_cdc_console.h"
#include "task_cores.h"
#include "usb_device_uvc.h"

static const char *TAG = "uvc_webcam";
#define UVC_BUFFER_SIZE (512 * 1024)  /* accommodates compressed FHD frames */
#define UVC_JPEG_QUALITY_FAST 50      /* small, robust frames for >30 FPS sync tests */
#define UVC_JPEG_QUALITY_CALIB 15     /* preserve corners for intrinsic calibration */

static volatile bool s_running = false;
static volatile bool s_stopping = false;
static cam_res_t   s_resolution = CAM_RES_VGA;
static uvc_format_t s_wire_format = UVC_FORMAT_JPEG;
static uint8_t     *s_uvc_buf = NULL;
static uvc_fb_t     s_last_fb;
static camera_fb_t *s_current_fb = NULL;  /* tracked across get/return */
static uint32_t      s_sync_period_us = 0;
static uint32_t      s_sync_fps = 0;
static volatile bool s_sync_task_running = false;
static TaskHandle_t  s_sync_task = NULL;
static SemaphoreHandle_t s_sync_tick = NULL;
static volatile bool s_stream_active = false;
static volatile bool s_reconfiguring = false;
static uint8_t s_qvga_high_rate_tier = 0;
static volatile bool s_need_first_frame = true;
static SemaphoreHandle_t s_camera_lock = NULL;
static bool s_camera_lock_held = false;
static volatile bool s_sync_inflight = false;
static uint32_t s_sync_slots = 0;
static uint32_t s_sync_triggers = 0;
static uint32_t s_sync_busy_skips = 0;
static uint32_t s_sync_idle_skips = 0;
static uint32_t s_sync_clock_failures = 0;
static uint32_t s_sync_clock_generation = 0;
static int64_t s_sync_trigger_us = 0;
static uint64_t s_sync_target_hub_us = 0;
static uint64_t s_sync_capture_hub_us = 0;
static uint32_t s_frame_sequence = 0;
static uint64_t s_sync_ready_latency_sum_us = 0;
static uint32_t s_sync_ready_latency_last_us = 0;
static uint32_t s_sync_ready_latency_max_us = 0;
static uint32_t s_sync_ready_latency_samples = 0;
static portMUX_TYPE s_sync_stats_lock = portMUX_INITIALIZER_UNLOCKED;
#define UVC_CRC_HISTORY 64
typedef struct { uint32_t sequence, length, crc32; } uvc_crc_entry_t;
static uvc_crc_entry_t s_crc_history[UVC_CRC_HISTORY];
static uint32_t s_crc_sequence = 0;
static uint8_t s_crc_head = 0;
static uint8_t s_crc_count = 0;
static volatile bool s_crc_enabled = false;
static volatile bool s_crc_reset_requested = false;

/* UVC COMMIT runs in TinyUSB's control task. Reinitializing esp-camera there
 * can take hundreds of milliseconds and makes Windows abort the graph. Let
 * COMMIT publish the requested standard UVC profile immediately, then perform
 * the sensor change on the camera core while the video task waits. */
#define UVC_CONFIG_DONE_BIT BIT0
static SemaphoreHandle_t s_config_request = NULL;
static EventGroupHandle_t s_config_events = NULL;
static TaskHandle_t s_config_task = NULL;
static volatile bool s_config_task_running = false;
static volatile bool s_config_ok = false;
static volatile cam_res_t s_requested_resolution = CAM_RES_VGA;
static volatile int s_requested_rate = 30;
static volatile int s_configured_rate = 0;
static volatile int s_effective_sensor_rate = 0;
static volatile uint32_t s_config_request_generation = 0;
static volatile uint32_t s_config_completed_generation = 0;
static portMUX_TYPE s_config_lock = portMUX_INITIALIZER_UNLOCKED;

static inline uint64_t us_to_ps(uint64_t us) { return us * 1000000ULL; }
static inline uint64_t ps_to_us(uint64_t ps) { return ps / 1000000ULL; }

/* The station TSF is maintained in the Studio hotspot's clock domain and is
 * therefore directly comparable across all nodes. Pair it with the midpoint
 * of two local timer reads so precise waits can still use esp_timer. */
static bool sample_shared_clock(int64_t *shared_us, int64_t *local_us)
{
    int64_t before = esp_timer_get_time();
    int64_t tsf = esp_wifi_get_tsf_time(WIFI_IF_STA);
    int64_t after = esp_timer_get_time();
    if (tsf <= 0) return false;
    if (shared_us) *shared_us = tsf;
    if (local_us) *local_us = before + (after - before) / 2;
    return true;
}

static const char *resolution_name(cam_res_t resolution)
{
    switch (resolution) {
        case CAM_RES_QVGA: return "QVGA";
        case CAM_RES_HD: return "HD";
        case CAM_RES_FHD: return "FHD";
        default: return "VGA";
    }
}

static uint8_t qvga_high_rate_tier(int requested_rate)
{
    if (requested_rate <= 30) return 0;
    if (requested_rate <= 50) return 1;
    if (requested_rate <= 60) return 2;
    if (requested_rate <= 90) return 3;
    if (requested_rate < 120) return 4;
    return 5;
}

static bool configure_sensor_once(cam_res_t resolution, int requested_rate)
{
    bool jpeg = s_wire_format == UVC_FORMAT_JPEG;
    const bool high_rate = jpeg &&
        (s_sync_period_us > 0 || requested_rate > 30 ||
         (resolution == CAM_RES_FHD && requested_rate >= 30));
    const bool wants_qvga_high_rate =
        jpeg && resolution == CAM_RES_QVGA && high_rate;
    const int sensor_rate_request = wants_qvga_high_rate &&
        s_sync_period_us > 0 && requested_rate > 30
        ? 120 : requested_rate;
    const uint8_t wanted_qvga_tier = wants_qvga_high_rate
        ? qvga_high_rate_tier(sensor_rate_request) : 0;
    /* Pixel format belongs to esp-camera's DMA/parser configuration. Sensor
     * resolution alone is not enough to decide whether the live driver can be
     * reused across a JPEG <-> native-Y8 descriptor transition. */
    uint16_t active_width = 0, active_height = 0;
    camera_get_framesize(&active_width, &active_height);
    uint16_t wanted_width = resolution == CAM_RES_QVGA ? 320 :
        resolution == CAM_RES_HD ? 1280 :
        resolution == CAM_RES_FHD ? 1920 : 640;
    uint16_t wanted_height = resolution == CAM_RES_QVGA ? 240 :
        resolution == CAM_RES_HD ? 720 :
        resolution == CAM_RES_FHD ? 1080 : 480;
    const bool same_capture = camera_running() && active_width == wanted_width &&
        active_height == wanted_height && camera_is_grayscale() == !jpeg &&
        (resolution != CAM_RES_QVGA || !jpeg ||
         s_qvga_high_rate_tier == wanted_qvga_tier);
    if (!same_capture) {
        if (!(jpeg ? camera_start(resolution)
                   : camera_start_grayscale(resolution))) {
            return false;
        }
        s_qvga_high_rate_tier = 0;
    }
    /* Buffering mode reinitializes esp-camera when it changes, so it must run
     * before sensor quality/PLL tuning rather than silently wiping that tuning. */
    if (s_sync_period_us > 0) {
        if (!camera_config_sync_mode()) return false;
    } else if (!camera_config_continuous_mode()) {
        return false;
    }
    if (!jpeg && resolution == CAM_RES_QVGA && !camera_enable_fast_tracking()) {
        ESP_LOGE(TAG, "could not install tracking-identical QVGA calibration geometry");
        return false;
    }
    sensor_t *sensor = esp_camera_sensor_get();
    if (jpeg && sensor) {
        /* Only the >30 FPS experiment needs the custom QVGA crop/PLL. At
         * ordinary calibration rates, retain esp-camera's qualified sensor
         * timing; applying the experimental profile to every COMMIT made a
         * nominal 30 FPS stream either corrupt or stop after preflight. */
        /* Install the qualified QVGA crop/PLL timing once while the producer
         * is quiesced under s_camera_lock. QVGA's stock OV5640 JPEG timing
         * does not yield a framebuffer on these modules. Larger modes do:
         * applying the experimental 57.6-MHz QVGA clock to HD/FHD produced
         * one frame and then wedged the sensor, so they retain esp-camera's
         * resolution-specific timing. Later COMMITs may change JPEG quality,
         * but never live timing. */
        if (wants_qvga_high_rate && s_qvga_high_rate_tier != wanted_qvga_tier) {
            if (camera_enable_high_rate_stream((uint32_t)sensor_rate_request)) {
                s_qvga_high_rate_tier = wanted_qvga_tier;
            } else {
                ESP_LOGW(TAG, "max-rate JPEG timing profile unavailable");
            }
        }
        /* Quality/exposure/color are explicit user tuning controls. Reapply
         * them after timing registers instead of silently choosing a very
         * lossy quality from the requested FPS. */
        if (!camera_apply_tuning()) return false;
        ESP_LOGI(TAG, "JPEG timing profile: %s requested=%d FPS",
                 high_rate ? "max-fps" : "calibration", requested_rate);
    }
    return true;
}

/* Windows should never see an enumerated camera whose esp-camera producer is
 * already dead. This probe runs only before TinyUSB starts, so a bounded
 * rebuild cannot race an active COMMIT or a USB transfer. */
static bool camera_jpeg_preflight_sink(void *user, const uint8_t *pixels,
                                       uint16_t left, uint16_t top,
                                       uint16_t right, uint16_t bottom,
                                       uint16_t image_width)
{
    (void)user;
    (void)pixels;
    (void)left;
    (void)top;
    (void)right;
    (void)bottom;
    (void)image_width;
    return true;
}

static bool preflight_capture(bool jpeg)
{
    camera_fb_t *fb = esp_camera_fb_get_timeout(4000);
    if (!fb) {
        ESP_LOGW(TAG, "camera preflight timed out");
        return false;
    }
    bool valid = fb->width > 0 && fb->height > 0 && fb->len > 0;
    if (jpeg) {
        valid = valid && fb->format == PIXFORMAT_JPEG && fb->len >= 4 &&
            fb->buf[0] == 0xff && fb->buf[1] == 0xd8 &&
            fb->buf[fb->len - 2] == 0xff && fb->buf[fb->len - 1] == 0xd9;
        if (valid) {
            /* SOI/EOI alone cannot detect dropped or malformed entropy data.
             * Decode at 1/8 scale into the component's block callback before
             * USB enumerates. This catches the bad-VLC failure observed on a
             * marginal OV5640 JPEG encoder without allocating a full frame. */
            esp_jpeg_image_cfg_t cfg = {
                .indata = fb->buf,
                .indata_size = fb->len,
                .outbuf = NULL,
                .outbuf_size = 0,
                .out_format = JPEG_IMAGE_FORMAT_GRAY,
                .out_scale = JPEG_IMAGE_SCALE_1_8,
                .output_callback = camera_jpeg_preflight_sink,
                .output_callback_user = NULL,
            };
            esp_jpeg_image_output_t decoded = {0};
            valid = esp_jpeg_decode(&cfg, &decoded) == ESP_OK &&
                decoded.width == fb->width / 8 &&
                decoded.height == fb->height / 8;
            if (!valid) {
                ESP_LOGE(TAG, "camera preflight: JPEG entropy decode failed");
            }
        }
    } else {
        valid = valid && fb->format == PIXFORMAT_GRAYSCALE &&
            fb->len == (size_t)fb->width * fb->height;
    }
    ESP_LOGI(TAG, "camera preflight: %s %ux%u bytes=%u",
             valid ? "ok" : "invalid", fb->width, fb->height,
             (unsigned)fb->len);
    esp_camera_fb_return(fb);
    return valid;
}

static bool preflight_capture_sequence(bool jpeg, unsigned count)
{
    for (unsigned i = 0; i < count; ++i) {
        if (!preflight_capture(jpeg)) return false;
    }
    return true;
}

static bool prearm_camera(cam_res_t resolution, bool jpeg)
{
    if (configure_sensor_once(resolution, 30) && preflight_capture(jpeg)) {
        return true;
    }
    ESP_LOGW(TAG, "camera preflight failed; rebuilding once before USB enumeration");
    camera_stop();
    return configure_sensor_once(resolution, 30) && preflight_capture(jpeg);
}

static void uvc_config_worker(void *arg)
{
    (void)arg;
    while (s_config_task_running) {
        if (xSemaphoreTake(s_config_request, portMAX_DELAY) != pdTRUE) continue;
        if (!s_config_task_running) break;

        taskENTER_CRITICAL(&s_config_lock);
        cam_res_t resolution = s_requested_resolution;
        int rate = s_requested_rate;
        uint32_t generation = s_config_request_generation;
        taskEXIT_CRITICAL(&s_config_lock);

        ESP_LOGI(TAG, "UVC host profile: %s @%d", resolution_name(resolution), rate);
        bool ok = false;
        int effective_rate = (s_wire_format == UVC_FORMAT_JPEG &&
                              resolution == CAM_RES_QVGA &&
                              s_sync_period_us > 0) ? 120 : rate;
        if (xSemaphoreTake(s_camera_lock, pdMS_TO_TICKS(1500)) == pdTRUE) {
            /* COMMIT is bounded: recovery probes/rebuilds happen only before
             * enumeration. Runtime configuration never waits behind the
             * camera driver's four-second default fb timeout. */
            ok = configure_sensor_once(resolution, rate);
            if (ok && s_wire_format == UVC_FORMAT_JPEG &&
                resolution == CAM_RES_QVGA &&
                (rate >= 120 || s_sync_period_us > 0)) {
                /* Max is qualified per physical module. Some installed
                 * OV5640s sustain the 0x60 PLL tier, while a marginal module
                 * emits structurally complete but invalid JPEG entropy at
                 * that clock. Decode three frames before exposing the new
                 * profile. If any fail, retain the same UVC cadence contract
                 * but fall back to the clean 0x50 tier; synchronized capture
                 * will naturally skip busy cadence slots. */
                if (!preflight_capture_sequence(true, 3)) {
                    ESP_LOGW(TAG,
                             "max JPEG tier failed entropy qualification; "
                             "falling back to conservative tier");
                    ok = camera_enable_high_rate_stream(100) &&
                        camera_apply_tuning() &&
                        preflight_capture_sequence(true, 3);
                    if (ok) {
                        effective_rate = 100;
                        s_qvga_high_rate_tier = qvga_high_rate_tier(100);
                    } else {
                        /* A module that rejects both overclock tiers still gets
                         * the smaller 4x timing envelope at the conservative
                         * 60-FPS PLL. Keep the requested cadence: busy slots are
                         * skipped, never backlogged or falsely timestamped. */
                        ESP_LOGW(TAG,
                                 "100-FPS JPEG tier also failed; falling back to 60 tier");
                        ok = camera_enable_high_rate_stream(60) &&
                            camera_apply_tuning() &&
                            preflight_capture_sequence(true, 3);
                        if (ok) {
                            effective_rate = 60;
                            s_qvga_high_rate_tier = qvga_high_rate_tier(60);
                        }
                    }
                }
            }
            xSemaphoreGive(s_camera_lock);
        }
        taskENTER_CRITICAL(&s_config_lock);
        const bool still_current = generation == s_config_request_generation;
        if (still_current) {
            if (ok) {
                s_resolution = resolution;
                s_configured_rate = rate;
                s_effective_sensor_rate = effective_rate;
                s_stream_active = true;
                s_need_first_frame = true;
            }
            s_config_ok = ok;
            s_config_completed_generation = generation;
            s_reconfiguring = false;
        }
        taskEXIT_CRITICAL(&s_config_lock);
        if (still_current) {
            xEventGroupSetBits(s_config_events, UVC_CONFIG_DONE_BIT);
        } else {
            /* A newer COMMIT arrived during sensor reconfiguration. The
             * binary semaphore coalesces requests, so make sure the worker
             * immediately services the newest generation. */
            xSemaphoreGive(s_config_request);
        }
        if (!ok) ESP_LOGE(TAG, "UVC host profile configuration failed");
    }
    s_config_task = NULL;
    vTaskDelete(NULL);
}

static void uvc_sync_scheduler(void *arg)
{
    (void)arg;
    uint64_t period_us = s_sync_period_us;
    /* Keep the cadence as a rational rate. Rounding 60 Hz to a repeated
     * 16,667 us period drifts 20 us/s; the picosecond grid naturally alternates
     * 16,666 and 16,667 us ticks while all nodes choose the same TSF epoch. */
    uint64_t period_ps = s_sync_fps
        ? 1000000000000ULL / s_sync_fps
        : period_us * 1000000ULL;
    uint8_t clock_bssid[6] = {0};
    bool have_clock_bssid = false;
    int64_t last_shared_us = 0;
    while (s_sync_task_running) {
        int64_t now_shared_us = 0;
        int64_t sampled_local_us = 0;
        wifi_ap_record_t ap = {0};
        if (esp_wifi_sta_get_ap_info(&ap) != ESP_OK) {
            s_sync_clock_failures++;
            vTaskDelay(pdMS_TO_TICKS(100));
            continue;
        }
        if (!have_clock_bssid ||
            memcmp(clock_bssid, ap.bssid, sizeof(clock_bssid)) != 0) {
            if (have_clock_bssid) {
                s_sync_clock_generation++;
                ESP_LOGW(TAG, "hotspot BSSID changed; resetting USB sync epoch");
            }
            memcpy(clock_bssid, ap.bssid, sizeof(clock_bssid));
            have_clock_bssid = true;
            last_shared_us = 0;
        }
        if (!sample_shared_clock(&now_shared_us, &sampled_local_us)) {
            s_sync_clock_failures++;
            vTaskDelay(pdMS_TO_TICKS(100));
            continue;
        }
        if (last_shared_us > 0 && now_shared_us <= last_shared_us) {
            s_sync_clock_generation++;
            s_sync_clock_failures++;
            last_shared_us = 0;
            vTaskDelay(pdMS_TO_TICKS(100));
            continue;
        }
        last_shared_us = now_shared_us;
        uint64_t next_hub_ps =
            ((us_to_ps((uint64_t)now_shared_us) / period_ps) + 1ULL) * period_ps;
        uint64_t next_shared_us = ps_to_us(next_hub_ps);
        int64_t next_local_us = sampled_local_us +
                                ((int64_t)next_shared_us - now_shared_us);
        int64_t wait_us = (int64_t)next_local_us - esp_timer_get_time();
        if (wait_us <= 0 || wait_us > (int64_t)(period_us * 2 + 1000000)) {
            vTaskDelay(pdMS_TO_TICKS(1));
            continue;
        }
        if (wait_us > 2000) vTaskDelay(pdMS_TO_TICKS((wait_us - 1500) / 1000));
        while (s_sync_task_running &&
               (int64_t)next_local_us - esp_timer_get_time() > 0) { }
        if (!s_sync_task_running) break;
        s_sync_slots++;
        /* A cadence slot is an absolute opportunity, not a delay after the
         * previous frame. If capture/USB send is still in flight, skip this
         * slot and wait for the next globally aligned one. This prevents a
         * late frame from causing an immediate unsynchronised retry. */
        if (!s_stream_active) {
            s_sync_idle_skips++;
            continue;
        }
        if (s_sync_inflight) {
            s_sync_busy_skips++;
            continue;
        }
        s_sync_inflight = true;
        const int64_t trigger_us = esp_timer_get_time();
        if (frex_sync_trigger()) {
            const int64_t capture_shared_us =
                (int64_t)next_shared_us + (trigger_us - next_local_us);
            taskENTER_CRITICAL(&s_sync_stats_lock);
            s_sync_trigger_us = trigger_us;
            s_sync_target_hub_us = next_shared_us;
            s_sync_capture_hub_us = capture_shared_us > 0
                ? (uint64_t)capture_shared_us : 0;
            taskEXIT_CRITICAL(&s_sync_stats_lock);
            s_sync_triggers++;
            xSemaphoreGive(s_sync_tick);
        } else {
            s_sync_inflight = false;
        }
    }
    s_sync_task = NULL;
    vTaskDelete(NULL);
}

/* Override the component's weak USB string provider. Stable node-specific
 * names let the desktop app open the correct UVC device without guessing a
 * DirectShow camera index. */
const char *uvc_device_dynamic_string(uint8_t index)
{
    static char product[32];
    static char serial[24];
    static char camera[32];
    unsigned id = (unsigned)node_config_get_id();
    switch (index) {
        case 2:
            snprintf(product, sizeof(product), "FTMCS Node %u", id);
            return product;
        case 3:
            snprintf(serial, sizeof(serial), "FTMCS-%u", id);
            return serial;
        case 4:
            snprintf(camera, sizeof(camera), "FTMCS Camera %u", id);
            return camera;
        default:
            return NULL;
    }
}

/* ---- UVC callbacks ---- */

static esp_err_t on_start(uvc_format_t fmt, int w, int h, int rate, void *ctx)
{
    ESP_LOGI(TAG, "host opened: %dx%d @%d fmt=%d", w, h, rate, fmt);
    /* Latency belongs to this host graph. A graph that closed after a trigger
     * can leave one intentionally abandoned timestamp; carrying it into the
     * next graph made average/max look hundreds of seconds slow even though
     * every live sample was about 50 ms. */
    taskENTER_CRITICAL(&s_sync_stats_lock);
    s_sync_trigger_us = 0;
    s_sync_ready_latency_sum_us = 0;
    s_sync_ready_latency_last_us = 0;
    s_sync_ready_latency_max_us = 0;
    s_sync_ready_latency_samples = 0;
    taskEXIT_CRITICAL(&s_sync_stats_lock);
    cam_res_t res;
    if (w == 320 && h == 240) {
        res = CAM_RES_QVGA;
    } else if (w == 640 && h == 480) {
        res = CAM_RES_VGA;
    } else if (w == 1280 && h == 720) {
        res = CAM_RES_HD;
    } else if (w == 1920 && h == 1080) {
        res = CAM_RES_FHD;
    } else {
        ESP_LOGE(TAG, "unsupported UVC geometry: %dx%d", w, h);
        return ESP_ERR_NOT_SUPPORTED;
    }
    if (fmt != s_wire_format) return ESP_ERR_NOT_SUPPORTED;
    /* Resolution and frame interval are ordinary UVC host controls. Do not
     * tear down USB and route them back through CDC/Wi-Fi. */
    taskENTER_CRITICAL(&s_config_lock);
    s_reconfiguring = true;
    s_requested_resolution = res;
    s_requested_rate = rate;
    uint32_t generation = ++s_config_request_generation;
    const bool already_configured = res == s_resolution &&
        rate == s_configured_rate && camera_running() &&
        camera_is_grayscale() == (s_wire_format == UVC_FORMAT_GRAY);
    if (already_configured) {
        s_config_ok = true;
        s_stream_active = true;
        s_config_completed_generation = generation;
        s_reconfiguring = false;
    }
    taskEXIT_CRITICAL(&s_config_lock);
    if (already_configured) {
        xEventGroupSetBits(s_config_events, UVC_CONFIG_DONE_BIT);
        return ESP_OK;
    }
    s_stream_active = false;
    s_config_ok = false;
    xEventGroupClearBits(s_config_events, UVC_CONFIG_DONE_BIT);
    xSemaphoreGive(s_config_request);
    return ESP_OK;
}

static uvc_fb_t *on_fb_get(void *ctx)
{
    if (s_stopping || s_reconfiguring) return NULL;
    uint32_t required_generation;
    taskENTER_CRITICAL(&s_config_lock);
    required_generation = s_config_request_generation;
    taskEXIT_CRITICAL(&s_config_lock);
    const TickType_t deadline = xTaskGetTickCount() + pdMS_TO_TICKS(5000);
    while (s_config_completed_generation < required_generation) {
        if (s_stopping || s_reconfiguring) return NULL;
        TickType_t now = xTaskGetTickCount();
        if ((int32_t)(deadline - now) <= 0) return NULL;
        xEventGroupWaitBits(s_config_events, UVC_CONFIG_DONE_BIT, pdFALSE,
                            pdTRUE, deadline - now);
    }
    if (s_stopping || s_reconfiguring || !s_config_ok) return NULL;
    if (xSemaphoreTake(s_camera_lock, pdMS_TO_TICKS(750)) != pdTRUE) return NULL;
    if (s_stopping || s_reconfiguring || !s_config_ok) {
        xSemaphoreGive(s_camera_lock);
        return NULL;
    }
    s_camera_lock_held = true;
    if (s_current_fb) { esp_camera_fb_return(s_current_fb); s_current_fb = NULL; }
    if (s_sync_period_us > 0) {
        uint32_t timeout_ms = (s_sync_period_us * 3U + 250000U + 999U) / 1000U;
        TickType_t timeout = pdMS_TO_TICKS(timeout_ms);
        if (!s_sync_tick || xSemaphoreTake(s_sync_tick, timeout) != pdTRUE) {
            s_camera_lock_held = false;
            xSemaphoreGive(s_camera_lock);
            return NULL;
        }
        if (s_stopping) {
            s_camera_lock_held = false;
            xSemaphoreGive(s_camera_lock);
            return NULL;
        }
    }
    if (s_stopping) {
        s_camera_lock_held = false;
        xSemaphoreGive(s_camera_lock);
        return NULL;
    }
    s_current_fb = esp_camera_fb_get_timeout(s_need_first_frame ? 4000 : 750);
    if (!s_current_fb) {
        s_sync_inflight = false;
        s_camera_lock_held = false;
        xSemaphoreGive(s_camera_lock);
        return NULL;
    }
    if (s_sync_period_us > 0) {
        const int64_t ready_us = esp_timer_get_time();
        taskENTER_CRITICAL(&s_sync_stats_lock);
        if (s_sync_trigger_us > 0 && ready_us >= s_sync_trigger_us) {
            const uint64_t latency64 = (uint64_t)(ready_us - s_sync_trigger_us);
            const uint32_t latency = latency64 > UINT32_MAX
                ? UINT32_MAX : (uint32_t)latency64;
            s_sync_ready_latency_last_us = latency;
            if (latency > s_sync_ready_latency_max_us) {
                s_sync_ready_latency_max_us = latency;
            }
            s_sync_ready_latency_sum_us += latency;
            s_sync_ready_latency_samples++;
        }
        taskEXIT_CRITICAL(&s_sync_stats_lock);
    }
    /* The USB control task may request a COMMIT/stop while this task is
     * blocked inside esp_camera_fb_get_timeout(). Only the video task owns
     * this framebuffer and camera mutex, so observe the transition here and
     * release both from the acquiring task before returning. */
    if (s_stopping || s_reconfiguring) {
        esp_camera_fb_return(s_current_fb);
        s_current_fb = NULL;
        s_sync_inflight = false;
        s_camera_lock_held = false;
        xSemaphoreGive(s_camera_lock);
        return NULL;
    }
    s_need_first_frame = false;
    if (s_wire_format == UVC_FORMAT_JPEG && s_crc_enabled) {
        if (s_crc_reset_requested) {
            s_crc_sequence = 0;
            s_crc_head = 0;
            s_crc_count = 0;
            s_crc_reset_requested = false;
        }
        uvc_crc_entry_t *entry = &s_crc_history[s_crc_head];
        entry->sequence = ++s_crc_sequence;
        entry->length = (uint32_t)s_current_fb->len;
        entry->crc32 = esp_crc32_le(0, s_current_fb->buf,
                                    (uint32_t)s_current_fb->len);
        s_crc_head = (uint8_t)((s_crc_head + 1) % UVC_CRC_HISTORY);
        if (s_crc_count < UVC_CRC_HISTORY) ++s_crc_count;
    }
    /* Free-running UVC pulses when the framebuffer arrives. Synchronized UVC
     * already pulsed at FREX exposure trigger, so never emit a double edge. */
    if (s_sync_period_us == 0) strobe_gpio_fire();
    if (s_wire_format == UVC_FORMAT_GRAY) {
        /* Standard Windows UVC supports YUY2, while the sensor-side fast path
         * is one-byte Y8. Add neutral chroma only here at the transport edge. */
        size_t pixels = s_current_fb->len;
        if (!s_uvc_buf || pixels * 2U > UVC_BUFFER_SIZE) {
            esp_camera_fb_return(s_current_fb); s_current_fb = NULL;
            s_sync_inflight = false;
            s_camera_lock_held = false;
            xSemaphoreGive(s_camera_lock);
            return NULL;
        }
        for (size_t i = 0; i + 1 < pixels; i += 2) {
            size_t o = i * 2U;
            s_uvc_buf[o] = s_current_fb->buf[i];
            s_uvc_buf[o + 1] = 128;
            s_uvc_buf[o + 2] = s_current_fb->buf[i + 1];
            s_uvc_buf[o + 3] = 128;
        }
        /* The component transfer buffer is already immutable until the
         * previous USB frame completes. Expanding directly into it avoids a
         * second full 153,600-byte PSRAM copy for every QVGA gray frame. */
        s_last_fb.buf = s_uvc_buf;
        s_last_fb.len = pixels * 2U;
    } else {
        s_last_fb.buf = s_current_fb->buf;
        s_last_fb.len = s_current_fb->len;
    }
    s_last_fb.width     = s_current_fb->width;
    s_last_fb.height    = s_current_fb->height;
    s_last_fb.format    = s_wire_format;
    s_last_fb.timestamp = s_current_fb->timestamp;
    s_last_fb.sequence = ++s_frame_sequence;
    if (s_sync_period_us > 0) {
        taskENTER_CRITICAL(&s_sync_stats_lock);
        s_last_fb.cadence_tick_us = s_sync_target_hub_us;
        s_last_fb.capture_us = s_sync_capture_hub_us;
        taskEXIT_CRITICAL(&s_sync_stats_lock);
    } else {
        s_last_fb.cadence_tick_us = 0;
        s_last_fb.capture_us = 0;
    }
    return &s_last_fb;
}

static void on_fb_return(uvc_fb_t *fb, void *ctx)
{
    (void)fb;
    if (s_current_fb) { esp_camera_fb_return(s_current_fb); s_current_fb = NULL; }
    if (s_camera_lock_held) {
        s_camera_lock_held = false;
        xSemaphoreGive(s_camera_lock);
    }
    s_sync_inflight = false;
}

static void on_stop(void *ctx)
{
    ESP_LOGI(TAG, "host closed webcam");
    s_stream_active = false;
    /* This callback runs in TinyUSB's control task. It must never return a
     * framebuffer or give s_camera_lock acquired by the video task. Mark the
     * transition and let on_fb_get()/on_fb_return() unwind their own
     * resources. A following COMMIT's on_start() and config worker clear the
     * flag after the new profile is ready. */
    s_reconfiguring = true;
    s_need_first_frame = true;
}

/* ---- public API ---- */

bool uvc_webcam_start(cam_res_t resolution, bool jpeg)
{
    if (s_running) {
        ESP_LOGE(TAG, "UVC start requested without teardown");
        return false;
    }

    /* Do all slow sensor work before TinyUSB is visible to the host. The UVC
     * COMMIT callback must remain fast or Windows reports the device busy. */
    if (!jpeg && resolution != CAM_RES_QVGA) {
        ESP_LOGE(TAG, "native USB Y8 supports QVGA only");
        return false;
    }
    s_stopping = false;
    s_reconfiguring = false;
    s_qvga_high_rate_tier = 0;
    s_wire_format = jpeg ? UVC_FORMAT_JPEG : UVC_FORMAT_GRAY;
    s_stream_active = false;
    s_sync_inflight = false;
    s_sync_slots = 0;
    s_sync_triggers = 0;
    s_sync_busy_skips = 0;
    s_sync_idle_skips = 0;
    s_sync_clock_failures = 0;
    s_sync_clock_generation = 0;
    taskENTER_CRITICAL(&s_sync_stats_lock);
    s_sync_trigger_us = 0;
    s_sync_ready_latency_sum_us = 0;
    s_sync_ready_latency_last_us = 0;
    s_sync_ready_latency_max_us = 0;
    s_sync_ready_latency_samples = 0;
    taskEXIT_CRITICAL(&s_sync_stats_lock);
    s_crc_sequence = 0;
    s_frame_sequence = 0;
    s_crc_head = 0;
    s_crc_count = 0;
    s_config_request_generation = 0;
    s_config_completed_generation = 0;
    if (!s_camera_lock) s_camera_lock = xSemaphoreCreateMutex();
    if (!s_camera_lock) {
        ESP_LOGE(TAG, "camera ownership mutex allocation failed");
        return false;
    }
    /* Pre-arm at calibration quality. The host COMMIT that follows selects
     * the requested max-FPS or calibration profile without re-enumeration. */
    if (!prearm_camera(resolution, jpeg)) {
        ESP_LOGE(TAG, "camera prearm failed");
        return false;
    }
    s_resolution = resolution;
    s_configured_rate = 30;
    s_effective_sensor_rate = 30;

    s_uvc_buf = heap_caps_malloc(UVC_BUFFER_SIZE, MALLOC_CAP_SPIRAM);
    if (!s_uvc_buf) {
        ESP_LOGE(TAG, "alloc %d-byte UVC buffer failed", UVC_BUFFER_SIZE);
        return false;
    }
    s_config_request = xSemaphoreCreateBinary();
    s_config_events = xEventGroupCreate();
    if (!s_config_request || !s_config_events) {
        if (s_config_request) vSemaphoreDelete(s_config_request);
        if (s_config_events) vEventGroupDelete(s_config_events);
        s_config_request = NULL;
        s_config_events = NULL;
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    s_config_ok = true;
    xEventGroupSetBits(s_config_events, UVC_CONFIG_DONE_BIT);
    s_config_task_running = true;
    if (xTaskCreatePinnedToCore(uvc_config_worker, "uvc_config", 4096,
                                NULL, 7, &s_config_task,
                                FTMCS_CAMERA_CORE) != pdPASS) {
        s_config_task_running = false;
        vSemaphoreDelete(s_config_request); s_config_request = NULL;
        vEventGroupDelete(s_config_events); s_config_events = NULL;
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }

    uvc_device_config_t config = {
        .format        = s_wire_format,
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
        s_config_task_running = false;
        xSemaphoreGive(s_config_request);
        for (int i = 0; i < 100 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
        vSemaphoreDelete(s_config_request); s_config_request = NULL;
        vEventGroupDelete(s_config_events); s_config_events = NULL;
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    err = uvc_device_init();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "uvc_device_init: %s", esp_err_to_name(err));
        s_config_task_running = false;
        xSemaphoreGive(s_config_request);
        for (int i = 0; i < 100 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
        vSemaphoreDelete(s_config_request); s_config_request = NULL;
        vEventGroupDelete(s_config_events); s_config_events = NULL;
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    /* The USB descriptors expose a composite CDC ACM interface alongside
     * UVC. TinyUSB is only alive after uvc_device_init(), so start its command
     * console here; otherwise Windows enumerates a COM port that accepts opens
     * but can never answer `status`. */
    if (!usb_cdc_console_start()) {
        ESP_LOGE(TAG, "composite CDC console start failed");
        uvc_device_deinit();
        s_config_task_running = false;
        xSemaphoreGive(s_config_request);
        for (int i = 0; i < 100 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
        vSemaphoreDelete(s_config_request); s_config_request = NULL;
        vEventGroupDelete(s_config_events); s_config_events = NULL;
        free(s_uvc_buf); s_uvc_buf = NULL;
        return false;
    }
    if (s_sync_period_us > 0) {
        s_sync_tick = xSemaphoreCreateBinary();
        camera_tuning_t tuning;
        camera_get_tuning(&tuning);
        /* FREX owns the physical shutter in synchronized mode. Use the same
         * explicit exposure selected in Studio rather than silently replacing
         * it with a second hidden value. Older clients that still request auto
         * retain a conservative fallback, but Studio now requires and sends a
         * deterministic exposure/gain/white-balance profile. */
        const uint16_t exposure_lines = tuning.exposure_lines > 0
            ? (uint16_t)tuning.exposure_lines
            : (s_sync_period_us <= 16667U ? 64U : 128U);
        if (tuning.exposure_lines < 0 || tuning.gain < 0 || tuning.white_balance == 0) {
            ESP_LOGW(TAG,
                     "synchronized capture has an automatic image control "
                     "(exp=%d gain=%d wb=%u); brightness/color may pump",
                     tuning.exposure_lines, tuning.gain, tuning.white_balance);
        }
        if (!s_sync_tick || !frex_sync_enable(exposure_lines)) {
            ESP_LOGE(TAG, "synchronized UVC trigger setup failed");
            if (s_sync_tick) { vSemaphoreDelete(s_sync_tick); s_sync_tick = NULL; }
            usb_cdc_console_stop();
            uvc_device_deinit();
            s_config_task_running = false;
            xSemaphoreGive(s_config_request);
            for (int i = 0; i < 100 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
            vSemaphoreDelete(s_config_request); s_config_request = NULL;
            vEventGroupDelete(s_config_events); s_config_events = NULL;
            free(s_uvc_buf); s_uvc_buf = NULL;
            return false;
        }
        s_sync_task_running = true;
        if (xTaskCreatePinnedToCore(uvc_sync_scheduler, "uvc_sync", 4096,
                                    NULL, 6, &s_sync_task,
                                    FTMCS_CAMERA_CORE) != pdPASS) {
            s_sync_task_running = false;
            frex_sync_disable();
            vSemaphoreDelete(s_sync_tick); s_sync_tick = NULL;
            usb_cdc_console_stop();
            uvc_device_deinit();
            s_config_task_running = false;
            xSemaphoreGive(s_config_request);
            for (int i = 0; i < 100 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
            vSemaphoreDelete(s_config_request); s_config_request = NULL;
            vEventGroupDelete(s_config_events); s_config_events = NULL;
            free(s_uvc_buf); s_uvc_buf = NULL;
            return false;
        }
    }
    s_running = true;
    ESP_LOGI(TAG, "UVC webcam active — PC sees a new webcam device");
    return true;
}

bool uvc_webcam_running(void) { return s_running; }

void uvc_webcam_set_crc_diagnostics(bool enabled)
{
    if (enabled && !s_crc_enabled) s_crc_reset_requested = true;
    s_crc_enabled = enabled;
}

bool uvc_webcam_crc_diagnostics_enabled(void) { return s_crc_enabled; }

void uvc_webcam_print_stats(void)
{
    uvc_device_stats_t stats = {0};
    uvc_device_get_stats(&stats);
    uint64_t latency_sum;
    uint32_t latency_last, latency_max, latency_samples;
    taskENTER_CRITICAL(&s_sync_stats_lock);
    latency_sum = s_sync_ready_latency_sum_us;
    latency_last = s_sync_ready_latency_last_us;
    latency_max = s_sync_ready_latency_max_us;
    latency_samples = s_sync_ready_latency_samples;
    taskEXIT_CRITICAL(&s_sync_stats_lock);
    printf("uvc: running=%d config_ok=%d res=%s configured_rate=%d sensor_tier=%d "
           "commits=%lu last_frame=%u interval_100ns=%lu stream_starts=%lu "
           "capture=%lu/%lu xfer=%lu/%lu rejected=%lu source_bad=%lu packet_bad=%lu last_bytes=%lu "
           "sync_slots=%lu triggers=%lu busy_skip=%lu idle_skip=%lu inflight=%d "
           "clock_fail=%lu clock_gen=%lu "
           "ready_us=%lu avg_ready_us=%lu max_ready_us=%lu ready_samples=%lu\n",
           s_running, s_config_ok, resolution_name(s_resolution),
           s_configured_rate, s_effective_sensor_rate,
           (unsigned long)stats.commits, stats.last_frame_index,
           (unsigned long)stats.last_interval_100ns,
           (unsigned long)stats.stream_starts,
           (unsigned long)stats.captured_frames,
           (unsigned long)stats.capture_attempts,
           (unsigned long)stats.transfer_completions,
           (unsigned long)stats.transfer_starts,
           (unsigned long)stats.transfer_rejects,
           (unsigned long)stats.source_rejects,
           (unsigned long)stats.packet_errors,
           (unsigned long)stats.last_frame_bytes,
           (unsigned long)s_sync_slots,
           (unsigned long)s_sync_triggers,
           (unsigned long)s_sync_busy_skips,
           (unsigned long)s_sync_idle_skips,
           s_sync_inflight,
           (unsigned long)s_sync_clock_failures,
           (unsigned long)s_sync_clock_generation,
           (unsigned long)latency_last,
           (unsigned long)(latency_samples ? latency_sum / latency_samples : 0),
           (unsigned long)latency_max,
           (unsigned long)latency_samples);
    printf("uvc crc (%s):", s_crc_enabled ? "on" : "off");
    uint8_t oldest = (uint8_t)((s_crc_head + UVC_CRC_HISTORY - s_crc_count) %
                               UVC_CRC_HISTORY);
    for (uint8_t i = 0; i < s_crc_count; ++i) {
        const uvc_crc_entry_t *entry =
            &s_crc_history[(oldest + i) % UVC_CRC_HISTORY];
        printf(" %lu:%lu:%08lx", (unsigned long)entry->sequence,
               (unsigned long)entry->length, (unsigned long)entry->crc32);
    }
    printf("\n");
}

void uvc_webcam_stop(void)
{
    if (!s_running) return;
    /* Cancel frame waits first. The video task is allowed six seconds to exit;
     * without this flag on_fb_get could consume almost that entire budget
     * waiting for a sensor reconfiguration generation that can never finish. */
    s_stopping = true;
    s_running = false;
    s_stream_active = false;
    s_reconfiguring = false;
    s_sync_inflight = false;
    s_sync_task_running = false;
    if (s_sync_tick) xSemaphoreGive(s_sync_tick);
    s_config_task_running = false;
    if (s_config_events) xEventGroupSetBits(s_config_events, UVC_CONFIG_DONE_BIT);
    if (s_config_request) xSemaphoreGive(s_config_request);
    for (int i = 0; i < 600 && s_config_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
    for (int i = 0; i < 100 && s_sync_task; i++) vTaskDelay(pdMS_TO_TICKS(10));
    if (s_config_task || s_sync_task) {
        ESP_LOGE(TAG, "UVC worker teardown timed out; rebooting USB stack safely");
        vTaskDelay(pdMS_TO_TICKS(50));
        esp_restart();
    }
    frex_sync_disable();
    /* Stop all TinyUSB CDC users before tearing down the shared USB device. */
    usb_cdc_console_stop();
    /* The UVC video task is the sole owner of s_current_fb and s_camera_lock.
     * uvc_device_deinit() requests that task's exit and joins it; its normal
     * fb-return callback releases both after any in-progress snapshot copy.
     * Returning the framebuffer here from mode-control would race that copy
     * and can double-return the same driver buffer. */
    esp_err_t err = uvc_device_deinit();
    if (err != ESP_OK) {
        /* The component may now be half-deinitialized. Continuing would leave
         * later `mode uvc` requests permanently rejected; a controlled reboot
         * is recoverable over Wi-Fi and avoids requiring a physical replug. */
        ESP_LOGE(TAG, "UVC deinit failed (%s); rebooting", esp_err_to_name(err));
        vTaskDelay(pdMS_TO_TICKS(50));
        esp_restart();
    }
    if (s_current_fb || s_camera_lock_held) {
        ESP_LOGE(TAG, "UVC video task exited with camera ownership; rebooting");
        vTaskDelay(pdMS_TO_TICKS(50));
        esp_restart();
    }
    if (s_sync_tick) { vSemaphoreDelete(s_sync_tick); s_sync_tick = NULL; }
    if (s_uvc_buf) {
        free(s_uvc_buf);
        s_uvc_buf = NULL;
    }
    if (s_config_request) {
        vSemaphoreDelete(s_config_request);
        s_config_request = NULL;
    }
    if (s_config_events) {
        vEventGroupDelete(s_config_events);
        s_config_events = NULL;
    }
    s_config_ok = false;
    s_stopping = false;
    ESP_LOGI(TAG, "UVC stopped and USB PHY released");
}

void uvc_webcam_set_sync_fps(uint32_t fps)
{
    if (fps > 120) fps = 120;
    s_sync_fps = fps;
    s_sync_period_us = fps ? (1000000U + fps / 2U) / fps : 0;
}
