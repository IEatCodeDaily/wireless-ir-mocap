/*
 * live_track.c -- see live_track.h.
 *
 * The detector needs a contiguous grayscale buffer, but YUV422 packs Y,U,Y,V.
 * We de-interleave Y into a scratch buffer once per frame (one pass, cheap),
 * then run the RLE detector on it. At VGA that's 640*480 = 307200 bytes -- we
 * allocate it once in PSRAM and reuse it.
 */
#include "live_track.h"

#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "camera_capture.h"
#include "centroid_packet.h"
#include "clock_model.h"
#include "node_config.h"
#include "strobe_gpio.h"

static const char *TAG = "live_track";

static TaskHandle_t   s_task = NULL;
static volatile bool  s_running = false;
static uint32_t       s_fps = 30;
static cam_res_t      s_res = CAM_RES_VGA;
static centroid_cfg_t s_cfg;
static uint8_t       *s_gray_buf = NULL;   /* PSRAM-backed Y scratch buffer */
static size_t         s_gray_buf_cap = 0;

/* Stats counters for periodic logging. */
static uint32_t s_frames = 0, s_markers_total = 0;

static void deinterleave_y(const uint8_t *yuv, size_t len, int y_stride,
                           uint8_t *out, size_t out_cap)
{
    /* Copy every y_stride-th byte (the Y samples) into out[]. */
    size_t n = len / (size_t)y_stride;
    if (n > out_cap) n = out_cap;
    for (size_t i = 0; i < n; i++) {
        out[i] = yuv[i * (size_t)y_stride];
    }
}

static void loop_task(void *arg)
{
    uint16_t w = 0, h = 0;
    camera_get_framesize(&w, &h);
    size_t need = (size_t)w * h;
    if (need > s_gray_buf_cap) {
        /* (re)allocate the Y scratch buffer in PSRAM. */
        if (s_gray_buf) free(s_gray_buf);
        s_gray_buf = heap_caps_malloc(need, MALLOC_CAP_SPIRAM);
        s_gray_buf_cap = need;
    }
    if (!s_gray_buf) {
        ESP_LOGE(TAG, "no PSRAM for %zu-byte Y buffer; stopping", need);
        s_running = false; s_task = NULL; vTaskDelete(NULL); return;
    }

    ESP_LOGI(TAG, "loop started: %ux%u thresh=%u fps_target=%lu",
             w, h, s_cfg.threshold, (unsigned long)s_fps);

    /* Pre-allocate the centroid output array (fixed max). */
    centroid_t cents[IRP1_MAX_MARKERS];

    while (s_running) {
        size_t plen = 0;
        int y_stride = 2;
        int64_t cap_us = 0;
        const uint8_t *yuv = camera_grab_gray(&plen, &y_stride, &cap_us);
        if (!yuv || plen == 0) {
            vTaskDelay(pdMS_TO_TICKS(20));
            continue;
        }
        uint64_t t_ready = (uint64_t)esp_timer_get_time();

        /* De-interleave Y into the scratch buffer (one pass). */
        deinterleave_y(yuv, plen, y_stride, s_gray_buf, s_gray_buf_cap);
        camera_release(yuv);

        /* Run the RLE centroid detector. */
        uint64_t t_det0 = (uint64_t)esp_timer_get_time();
        int n = centroid_detect(s_gray_buf, w, h, &s_cfg,
                                cents, IRP1_MAX_MARKERS);
        uint64_t t_det1 = (uint64_t)esp_timer_get_time();

        /* Emit the IRP1 packet. */
        clock_model_t m = clock_model_get();
        centroid_packet_send(cents, n, (uint64_t)cap_us,
                             (uint16_t)(t_ready > (uint64_t)cap_us ? t_ready - (uint64_t)cap_us : 0),
                             (uint16_t)(t_det1 - t_det0),
                             m.model_rev, (uint16_t)(m.resid_ns_std / 2));

        s_frames++;
        s_markers_total += (uint32_t)n;
        if ((s_frames % 30) == 0) {
            ESP_LOGI(TAG, "frames=%lu markers=%lu (avg %.1f/frame) "
                     "detect=%lluus",
                     (unsigned long)s_frames, (unsigned long)s_markers_total,
                     (double)s_markers_total / s_frames,
                     (unsigned long long)(t_det1 - t_det0));
        }

        /* Pace to the target FPS. The grab already blocks for the next frame,
         * so this is mostly a ceiling on processing contention. */
        TickType_t delay = pdMS_TO_TICKS(1000 / (s_fps ? s_fps : 30));
        if (delay < 1) delay = 1;
        vTaskDelay(delay);
    }

    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

bool live_track_start(uint32_t target_fps, cam_res_t res, const centroid_cfg_t *cfg)
{
    if (s_running) {
        if (target_fps == s_fps && res == s_res) return true;
        live_track_stop();
    }
    if (!camera_start_grayscale(res)) {
        ESP_LOGE(TAG, "camera_start_grayscale failed; LIVE_TRACK not started");
        return false;
    }
    s_fps = (target_fps == 0) ? 30 : target_fps;
    s_res = res;
    s_cfg = cfg ? *cfg : (centroid_cfg_t)CENTROID_CFG_DEFAULT();
    s_running = true;
    BaseType_t ok = xTaskCreate(loop_task, "live_track", 8192, NULL, 5, &s_task);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create live_track task");
        s_running = false;
        return false;
    }
    return true;
}

void live_track_stop(void)
{
    s_running = false;
    for (int i = 0; i < 20 && s_task; i++) {
        vTaskDelay(pdMS_TO_TICKS(50));
    }
    ESP_LOGI(TAG, "stopped (frames=%lu markers=%lu)",
             (unsigned long)s_frames, (unsigned long)s_markers_total);
}

bool live_track_running(void) { return s_running; }
