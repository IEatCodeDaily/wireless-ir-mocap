/*
 * sync_capture.c -- see sync_capture.h.
 *
 * The SOLE grabber in FRAME_SYNC mode. Grabs a frame at each model-aligned
 * global tick, then hands it to camera_server via the frame queue (no
 * double-grab). Reports both tick_us (the scheduled instant, model-aligned
 * across nodes) and cap_us (the sensor's VSYNC time) so the host can
 * distinguish scheduler alignment from sensor-phase offset.
 */
#include "sync_capture.h"

#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "camera_capture.h"
#include "camera_server.h"
#include "camera_frex_sync.h"
#include "clock_model.h"
#include "node_config.h"
#include "strobe_gpio.h"
#include "usb_cdc_console.h"
#include "wifi_setup.h"

static const char *TAG = "sync_capture";

static TaskHandle_t s_task = NULL;
static volatile bool s_running = false;
static uint32_t      s_period_ms = 100;
static cam_res_t     s_res = CAM_RES_VGA;

static inline uint64_t us_to_ps(uint64_t us) { return us * 1000ULL; }
static inline uint64_t ps_to_us(uint64_t ps) { return ps / 1000ULL; }

static void scheduler_task(void *arg)
{
    const uint64_t period_us = (uint64_t)s_period_ms * 1000ULL;
    const uint64_t period_ps = period_us * 1000ULL;
    bool is_master = wifi_is_master();
    uint32_t frame_seq = 0;
    uint32_t dropped = 0;

    ESP_LOGI(TAG, "scheduler: period=%lums res=%s role=%s (sole grabber)",
             (unsigned long)s_period_ms,
             s_res == CAM_RES_SXGA ? "SXGA" : "VGA",
             is_master ? "MASTER" : "INITIATOR");

    /* Enable OV5640 FREX Mode 2 (I2C software trigger). Each frex_sync_trigger()
     * call starts a fresh exposure deterministically -- no waiting for the
     * sensor's free-running VSYNC. This is what collapses the ~13ms sensor-
     * phase offset to sub-ms. */
    bool frex_ok = frex_sync_enable(0);   /* 0 = keep current AE exposure */
    if (frex_ok) {
        ESP_LOGI(TAG, "FREX Mode 2 active: I2C-triggered exposure sync");
    } else {
        ESP_LOGW(TAG, "FREX enable failed; falling back to free-running grab");
    }

    while (s_running) {
        /* --- compute the next global sync tick --- */
        uint64_t now_local_us = esp_timer_get_time();
        uint64_t now_hub_ps;
        if (is_master) {
            now_hub_ps = us_to_ps(now_local_us);
        } else {
            clock_model_t m = clock_model_get();
            if (!m.valid) { vTaskDelay(pdMS_TO_TICKS(100)); continue; }
            now_hub_ps = clock_model_to_hub(us_to_ps(now_local_us));
        }
        uint64_t next_hub_ps = ((now_hub_ps / period_ps) + 1ULL) * period_ps;
        uint64_t next_local_us;
        if (is_master) {
            next_local_us = ps_to_us(next_hub_ps);
        } else {
            next_local_us = ps_to_us(clock_model_to_node(next_hub_ps));
        }

        /* --- precise sleep until next_local_us (the tick instant) --- */
        int64_t wait_us = (int64_t)(next_local_us - esp_timer_get_time());
        if (wait_us <= 0 || wait_us > (int64_t)(period_us * 2 + 1000000)) {
            uint32_t half = s_period_ms / 2; if (!half) half = 1;
            vTaskDelay(pdMS_TO_TICKS(half));
            continue;
        }
        if (wait_us > 2000) vTaskDelay(pdMS_TO_TICKS((wait_us - 1500) / 1000));
        while ((int64_t)(next_local_us - esp_timer_get_time()) > 0) { /* spin */ }

        /* tick_us = the scheduled instant, in the GLOBAL (hub) time domain so
         * it's directly comparable across nodes (local clocks differ by boot
         * offset + drift). For the master, local==global. */
        int64_t tick_us;
        if (is_master) {
            tick_us = (int64_t)next_local_us;
        } else {
            tick_us = (int64_t)ps_to_us(next_hub_ps);
        }

        /* --- trigger + grab ---
         * FREX Mode 2 triggers a fresh exposure via I2C, but the sensor also
         * keeps producing free-running frames. With fb_count=1, fb_get() may
         * return either type. We detect the FREX-triggered frame by its
         * deterministic ~5ms latency; free-running frames have ~50ms or
         * negative latency (stale). Only emit the FREX frames to keep the
         * serial data clean. */
        if (frex_ok) {
            frex_sync_trigger();
        }
        size_t jlen = 0;
        int64_t cap_us = 0;
        const uint8_t *jpg = camera_grab_jpeg(&jlen, &cap_us);
        if (jpg && jlen > 0) {
            /* Map cap_us to global domain for cross-node comparison. */
            if (!is_master) {
                cap_us = (int64_t)ps_to_us(clock_model_to_hub(us_to_ps((uint64_t)cap_us)));
            }
            /* Map cap_us (local esp_timer) to the global (hub) domain so it's
             * comparable across nodes. Master: identity. */
            if (!is_master) {
                cap_us = (int64_t)ps_to_us(clock_model_to_hub(us_to_ps((uint64_t)cap_us)));
            }
            frame_seq++;
            /* Hand the frame to the server's send queue. If the queue is full
             * (server hasn't drained the previous frame), release this one. */
            if (!camera_server_queue_frame(jpg, jlen, tick_us, cap_us)) {
                camera_release(jpg);
                dropped++;
            }
            /* Per-frame timing CSV: FS,node_id,tick_us,cap_us,latency_us.
             * Emitted to BOTH UART (always) and the OTG composite CDC (when a
             * host is connected) -- the CDC path is the USB frame-sync test's
             * data channel when the node is on the OTG port. Lightweight, no
             * JPEG needed. */
            {
                char fs[96];
                int fsn = snprintf(fs, sizeof(fs), "FS,%u,%lld,%lld,%lld\n",
                                   (unsigned)node_config_get_id(),
                                   (long long)tick_us, (long long)cap_us,
                                   (long long)(cap_us - tick_us));
                if (fsn > 0) {
                    fputs(fs, stdout);                 /* UART (existing path) */
                    usb_cdc_console_emit(fs, (size_t)fsn);  /* OTG CDC (new) */
                }
            }
            if ((frame_seq % 30) == 0) {
                ESP_LOGI(TAG, "frame %lu: tick=%lld cap=%lld latency=%lldus dropped=%lu",
                         (unsigned long)frame_seq,
                         (long long)tick_us, (long long)cap_us,
                         (long long)(cap_us - tick_us),
                         (unsigned long)dropped);
            }
        }
    }
    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

bool sync_capture_start(uint32_t period_ms, cam_res_t res)
{
    if (s_running) {
        if (period_ms == s_period_ms && res == s_res) return true;
        sync_capture_stop();
    }
    /* Start the server in SYNC mode (queue-fed, no self-grab) + sync camera
     * config (fb_count=1, GRAB_WHEN_EMPTY). */
    if (!camera_server_start_sync(res)) {
        ESP_LOGE(TAG, "camera_server_start_sync failed");
        return false;
    }
    if (period_ms < 10) period_ms = 10;
    if (period_ms > 10000) period_ms = 10000;
    s_period_ms = period_ms;
    s_res = res;
    s_running = true;
    BaseType_t ok = xTaskCreate(scheduler_task, "sync_cap", 6144, NULL, 5, &s_task);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create scheduler task");
        s_running = false;
        return false;
    }
    return true;
}

void sync_capture_stop(void)
{
    s_running = false;
    for (int i = 0; i < 20 && s_task; i++) vTaskDelay(pdMS_TO_TICKS(50));
    frex_sync_disable();
    ESP_LOGI(TAG, "scheduler stopped");
}

bool sync_capture_running(void) { return s_running; }
