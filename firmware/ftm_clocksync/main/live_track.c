/*
 * live_track.c -- native-luminance on-node centroid tracking.
 *
 * Tracking deliberately does not share the UVC/JPEG pipeline.  The OV5640
 * emits one Y8 byte per pixel. Uncapped mode uses a qualified two-buffer latest
 * queue; synchronized mode uses one FREX-triggered framebuffer. The core-1
 * detector leases one completed framebuffer at a time. Only compact IRP1
 * centroid telemetry leaves the node.
 * This avoids JPEG work, compression-dependent displacement, and the former
 * full-frame PSRAM-to-PSRAM copy on every capture.
 */
#include "live_track.h"

#include <inttypes.h>
#include <string.h>

#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sdkconfig.h"

#include "camera_capture.h"
#include "camera_frex_sync.h"
#include "centroid_packet.h"
#include "intrinsic_store.h"
#include "clock_model.h"
#include "node_config.h"
#include "task_cores.h"
#include "wifi_setup.h"

static const char *TAG = "live_track";

static TaskHandle_t   s_task = NULL;
static volatile bool  s_running = false;
static uint32_t       s_fps = 0;
static cam_res_t      s_res = CAM_RES_QVGA;
static centroid_cfg_t s_cfg;
static intrinsic_runtime_t s_intrinsic;
/* Core 1 owns the hot-path copy and publishes coherent snapshots for the
 * core-0 command server. A short critical section around one struct copy is
 * cheaper and more truthful than exposing torn 64-bit fields as volatile. */
static live_track_stats_t s_stats;
static portMUX_TYPE s_stats_lock = portMUX_INITIALIZER_UNLOCKED;

static void stats_publish(const live_track_stats_t *stats)
{
    portENTER_CRITICAL(&s_stats_lock);
    s_stats = *stats;
    portEXIT_CRITICAL(&s_stats_lock);
}

static live_track_stats_t stats_snapshot(void)
{
    live_track_stats_t stats;
    portENTER_CRITICAL(&s_stats_lock);
    stats = s_stats;
    portEXIT_CRITICAL(&s_stats_lock);
    return stats;
}

/* A stopped task can remain blocked in esp_camera_fb_get() for several
 * seconds. A session token prevents that old task from mutating the next run
 * after s_running becomes true again. Mode control also waits for task exit
 * before allowing camera deinit/reconfiguration. */
static volatile uint32_t s_run_generation;

/* 1 microsecond is 1,000,000 picoseconds. Keep the scheduler and the FTM
 * affine model in the same units. */
static inline uint64_t us_to_ps(uint64_t us) { return us * 1000000ULL; }
static inline uint64_t ps_to_us(uint64_t ps) { return ps / 1000000ULL; }
static inline uint64_t model_to_hub(const clock_model_t *model, uint64_t local_ps)
{
    return (uint64_t)(model->slope * (double)local_ps + model->offset_ps);
}
static inline uint64_t model_to_node(const clock_model_t *model, uint64_t hub_ps)
{
    return (uint64_t)(((double)hub_ps - model->offset_ps) / model->slope);
}
static inline uint16_t clamp_u16(uint64_t value)
{
    return (uint16_t)(value > UINT16_MAX ? UINT16_MAX : value);
}

/* Wait for the next absolute hub-clock slot.  Recomputing the slot from
 * "now" after every capture/process/send cycle means an overrun advances to
 * the next viable cadence boundary instead of immediately issuing a late
 * capture. */
static bool session_is_current(uint32_t generation)
{
    return s_running && generation == s_run_generation;
}

static bool wait_next_slot(uint64_t period_ps, uint64_t *last_slot_index,
                           uint64_t *slot_local_out,
                           uint32_t generation, live_track_stats_t *stats)
{
    while (session_is_current(generation)) {
        bool is_master = wifi_is_master();
        uint64_t now_local_us = (uint64_t)esp_timer_get_time();
        uint64_t now_hub_ps;
        clock_model_t model = {0};
        if (is_master) {
            now_hub_ps = us_to_ps(now_local_us);
        } else {
            model = clock_model_get();
            if (!model.valid) {
                vTaskDelay(pdMS_TO_TICKS(25));
                continue;
            }
            now_hub_ps = model_to_hub(&model, us_to_ps(now_local_us));
        }

        uint64_t slot_index = now_hub_ps / period_ps + 1ULL;
        uint64_t slot_hub_ps = slot_index * period_ps;
        uint64_t slot_local_us = is_master
            ? ps_to_us(slot_hub_ps)
            : ps_to_us(model_to_node(&model, slot_hub_ps));
        int64_t wait_us = (int64_t)slot_local_us - esp_timer_get_time();
        uint64_t period_us = ps_to_us(period_ps);
        if (wait_us <= 0 || wait_us > (int64_t)(period_us * 2ULL + 1000000ULL)) {
            vTaskDelay(pdMS_TO_TICKS(1));
            continue;
        }

        if (*last_slot_index && slot_index > *last_slot_index + 1ULL) {
            stats->cadence_skipped +=
                (uint32_t)(slot_index - *last_slot_index - 1ULL);
        }
        *last_slot_index = slot_index;
        if (wait_us > 2000) {
            vTaskDelay(pdMS_TO_TICKS((wait_us - 1500) / 1000));
        }
        while (session_is_current(generation) &&
               (int64_t)slot_local_us - esp_timer_get_time() > 0) { }
        if (!session_is_current(generation)) return false;
        stats->cadence_slots++;
        *slot_local_out = slot_local_us;
        return true;
    }
    return false;
}

static void loop_task(void *arg)
{
    const uint32_t generation = (uint32_t)(uintptr_t)arg;
    TaskHandle_t self = xTaskGetCurrentTaskHandle();
    uint16_t width = 0, height = 0;
    camera_get_framesize(&width, &height);
    centroid_t centroids[IRP1_MAX_MARKERS];
    const uint64_t period_ps = s_fps ? 1000000000000ULL / s_fps : 0;
    uint64_t last_slot_index = 0;
    uint64_t slot_local_us = 0;
    uint64_t last_capture_us = 0;
    live_track_stats_t stats = stats_snapshot();

    ESP_LOGI(TAG,
             "native Y8 loop: %ux%u threshold=%u cadence=%s core=%d",
             width, height, s_cfg.threshold,
             s_fps ? "shared-clock" : "maximum", FTMCS_CAMERA_CORE);

    while (session_is_current(generation)) {
        if (period_ps &&
            !wait_next_slot(period_ps, &last_slot_index, &slot_local_us,
                            generation, &stats)) break;
        if (!session_is_current(generation)) break;

        /* A paced request is a synchronized-exposure contract, not merely a
         * synchronized dequeue. Trigger OV5640 FREX at the shared-clock slot;
         * the pulse emitted by frex_sync_trigger() now represents commanded
         * exposure instead of the later framebuffer handoff. */
        if (period_ps && !frex_sync_trigger()) {
            stats.trigger_failures++;
            if (stats.trigger_failures == 1 ||
                (stats.trigger_failures & 7U) == 0U) stats_publish(&stats);
            continue;
        }

        uint64_t grab_start_us = (uint64_t)esp_timer_get_time();
        size_t gray_len = 0;
        int y_stride = 0;
        int64_t capture_us = 0;
        /* camera_grab_gray() pulses for each frame dequeued by this consumer.
         * The authoritative physical VSYNC remains the sensor VSYNC signal;
         * GRAB_LATEST may overwrite frames before this task can observe them.
         * The driver captures into its other framebuffer while this task scans
         * the leased immutable one. */
        const uint8_t *gray = NULL;
        for (int attempt = 0; attempt < (period_ps ? 3 : 1); attempt++) {
            gray = camera_grab_gray(&gray_len, &y_stride, &capture_us);
            if (!gray || gray_len != (size_t)width * height || y_stride != 1) break;
            if (!period_ps ||
                (capture_us >= (int64_t)slot_local_us &&
                 capture_us - (int64_t)slot_local_us <= 20000)) break;
            /* Reject a free-running/stale framebuffer rather than labelling it
             * synchronized. One-buffer GRAB_WHEN_EMPTY plus three attempts
             * covers the queued old image and the triggered exposure. */
            camera_release(gray);
            gray = NULL;
            gray_len = 0;
            y_stride = 0;
        }
        uint64_t frame_ready_us = (uint64_t)esp_timer_get_time();
        uint32_t capture_wait = (uint32_t)(frame_ready_us - grab_start_us);
        if (!gray || gray_len != (size_t)width * height || y_stride != 1) {
            if (gray) camera_release(gray);
            stats.capture_failures++;
            if (stats.capture_failures == 1 ||
                (stats.capture_failures & 7U) == 0U) stats_publish(&stats);
            if (session_is_current(generation)) vTaskDelay(pdMS_TO_TICKS(1));
            continue;
        }
        stats.frames_acquired++;
        if (capture_us > 0) {
            uint64_t current_capture_us = (uint64_t)capture_us;
            if (last_capture_us && current_capture_us > last_capture_us) {
                uint64_t interval64 = current_capture_us - last_capture_us;
                uint32_t interval = interval64 > UINT32_MAX
                    ? UINT32_MAX : (uint32_t)interval64;
                stats.source_intervals++;
                stats.source_interval_total_us += interval64;
                stats.source_interval_us = interval;
                if (!stats.source_interval_min_us ||
                    interval < stats.source_interval_min_us)
                    stats.source_interval_min_us = interval;
                if (interval > stats.source_interval_max_us)
                    stats.source_interval_max_us = interval;
            }
            last_capture_us = current_capture_us;
            if (period_ps && slot_local_us) {
                uint64_t phase64 = current_capture_us > slot_local_us
                    ? current_capture_us - slot_local_us
                    : slot_local_us - current_capture_us;
                stats.cadence_phase_us = phase64 > UINT32_MAX
                    ? UINT32_MAX : (uint32_t)phase64;
                if (stats.cadence_phase_us > stats.cadence_phase_max_us)
                    stats.cadence_phase_max_us = stats.cadence_phase_us;
            }
        }
        if (!session_is_current(generation)) {
            camera_release(gray);
            break;
        }

        /* Measure detector work only. In paced mode the selected completed
         * frame can wait in the ring until its cadence slot; that queue age is
         * not centroid processing time. */
        uint64_t detect_start_us = (uint64_t)esp_timer_get_time();
        int count = centroid_detect(gray, width, height, &s_cfg,
                                    centroids, IRP1_MAX_MARKERS);
        uint64_t scan_end_us = (uint64_t)esp_timer_get_time();
        /* Release as soon as the pixel scan is complete so camera DMA is free
         * to rotate this buffer while calibration math and UDP send proceed. */
        camera_release(gray);
        if (centroid_detector_last_overflow()) {
            /* Incomplete component analysis is not a valid zero-marker
             * observation. Drop it so sequence gaps expose overload to the
             * host instead of silently poisoning tracking accuracy. */
            stats.detector_overflows++;
            stats_publish(&stats);
            if (stats.detector_overflows == 1 ||
                (stats.detector_overflows % 60U) == 0U) {
                ESP_LOGW(TAG, "centroid run workspace overflow; adjust exposure/threshold");
            }
            taskYIELD();
            continue;
        }
        if (s_intrinsic.valid) {
            int calibrated_count = 0;
            for (int i = 0; i < count; i++) {
                if (intrinsic_undistort_q4(&s_intrinsic,
                                           &centroids[i].x_q4,
                                           &centroids[i].y_q4)) {
                    centroids[i].flags |= 0x02; /* calibrated coordinate */
                    if (calibrated_count != i) centroids[calibrated_count] = centroids[i];
                    calibrated_count++;
                }
            }
            count = calibrated_count;
        }
        uint64_t correction_end_us = (uint64_t)esp_timer_get_time();

        bool reference_clock = wifi_is_master();
        clock_model_t model = reference_clock ? (clock_model_t) {0}
                                              : clock_model_get();
        bool clock_valid = reference_clock || model.valid;
        uint64_t send_start_us = (uint64_t)esp_timer_get_time();
        bool sent = centroid_packet_send(
            centroids, count, clock_valid ? IRP1_FLAG_CLOCK_VALID : 0,
            (uint64_t)capture_us,
            clamp_u16(frame_ready_us > (uint64_t)capture_us
                          ? frame_ready_us - (uint64_t)capture_us : 0),
            clamp_u16(correction_end_us - scan_end_us),
            clamp_u16(scan_end_us - detect_start_us),
            reference_clock ? 0 : model.model_rev,
            reference_clock ? 0 : clamp_u16((model.resid_ns_std + 999U) / 1000U));
        if (!sent) stats.transport_drops++;
        uint64_t send_end_us = (uint64_t)esp_timer_get_time();

        uint32_t detect_time = (uint32_t)(scan_end_us - detect_start_us);
        uint32_t correction_time = (uint32_t)(correction_end_us - scan_end_us);
        uint32_t send_time = (uint32_t)(send_end_us - send_start_us);
        stats.frames++;
        stats.markers_total += (uint32_t)count;
        stats.capture_wait_us = capture_wait;
        stats.detection_us = detect_time;
        stats.correction_us = correction_time;
        stats.send_us = send_time;
        if (capture_wait > stats.capture_wait_max_us)
            stats.capture_wait_max_us = capture_wait;
        if (detect_time > stats.detection_max_us)
            stats.detection_max_us = detect_time;
        if (correction_time > stats.correction_max_us)
            stats.correction_max_us = correction_time;
        if (send_time > stats.send_max_us)
            stats.send_max_us = send_time;
        /* Keep exact counters local to the detector task. Cross-core command
         * readers need a coherent snapshot, but copying it under a spinlock on
         * every frame steals hot-path cycles. Eight-frame publication bounds
         * observability staleness while reducing that cost by 87.5%. */
        if ((stats.frames & 7U) == 0U) stats_publish(&stats);

        /* Maximum mode follows the camera driver's continuous latest queue. */
        if (!period_ps) taskYIELD();
    }

    if (generation == s_run_generation) {
        s_running = false;
        stats.running = false;
        stats_publish(&stats);
    }
    if (s_task == self) s_task = NULL;
    vTaskDelete(NULL);
}

bool live_track_start(uint32_t target_fps, cam_res_t res,
                      const centroid_cfg_t *cfg)
{
    if (s_running || s_task) {
        if (s_running && target_fps == s_fps && res == s_res) return true;
        if (!live_track_stop()) {
            ESP_LOGE(TAG, "previous native-Y8 task did not stop cleanly");
            return false;
        }
    }
    if (target_fps > 1000) target_fps = 1000;

    if (!camera_start_grayscale(res)) {
        ESP_LOGE(TAG, "native Y8 camera start failed; LIVE_TRACK not started");
        return false;
    }
    /* Uncapped throughput uses the qualified two-buffer/latest experiment.
     * Paced tracking instead uses a single GRAB_WHEN_EMPTY buffer so a FREX
     * trigger can be tied to one exact exposure rather than an older queued
     * free-running frame. */
#if CONFIG_FTMCS_TRACKING_CONTINUOUS_Y8
    bool continuous = !target_fps;
#else
    bool continuous = false;
#endif
    bool buffering_ok = continuous ? camera_config_continuous_mode()
                                   : camera_config_sync_mode();
    if (!buffering_ok) {
        ESP_LOGE(TAG, "%s Y8 buffering configuration failed",
                 target_fps ? "synchronized" :
                 continuous ? "continuous" : "single-buffer");
        camera_stop();
        return false;
    }
    if (continuous) {
        ESP_LOGW(TAG, "experimental two-buffer raw-Y8 capture enabled");
    }
    if (res == CAM_RES_QVGA && !camera_enable_fast_tracking()) {
        ESP_LOGW(TAG, "native-Y8 DVP profile unavailable; using stock timing");
    }
    /* The fast QVGA profile rewrites OV5640 timing and exposure bounds.
     * Reapply the persisted profile afterward so manual tracking exposure and
     * gain remain authoritative. Color-only controls are harmless in Y8. */
    if (!camera_apply_tuning()) {
        ESP_LOGE(TAG, "failed to apply tracking sensor tuning");
        camera_stop();
        return false;
    }
    if (target_fps && !frex_sync_enable(0)) {
        ESP_LOGE(TAG, "FREX unavailable; refusing paced tracking start");
        camera_stop();
        return false;
    }

    uint16_t detector_width = 0;
    camera_get_framesize(&detector_width, NULL);
    if (!centroid_detector_prepare(detector_width)) {
        ESP_LOGE(TAG, "failed to allocate centroid workspace for width=%u",
                 detector_width);
        frex_sync_disable();
        camera_stop();
        return false;
    }

    s_fps = target_fps;
    s_res = res;
    s_cfg = cfg ? *cfg : (centroid_cfg_t)CENTROID_CFG_DEFAULT();
    bool effective_hmirror = false, effective_vflip = false;
    const uint16_t profile_id = res == CAM_RES_QVGA ?
        INTR_PROFILE_TRACKING_QVGA_V1 : INTR_PROFILE_STOCK_V1;
    if (!camera_get_effective_orientation(&effective_hmirror, &effective_vflip) ||
        !intrinsic_runtime_load(res, camera_sensor_pid(), profile_id,
                                effective_hmirror, effective_vflip,
                                &s_intrinsic)) {
        s_intrinsic = (intrinsic_runtime_t) {0};
        ESP_LOGW(TAG, "no valid intrinsic for this resolution; sending distorted centroids");
    } else {
        ESP_LOGI(TAG, "applying stored intrinsic to outgoing centroid coordinates");
    }
    live_track_stats_t initial_stats = {0};
    initial_stats.running = true;
    initial_stats.target_fps = target_fps;
    initial_stats.started_us = (uint64_t)esp_timer_get_time();
    stats_publish(&initial_stats);
    uint32_t generation = ++s_run_generation;
    s_running = true;

    BaseType_t ok = xTaskCreatePinnedToCore(
        loop_task, "live_track", 8192, (void *)(uintptr_t)generation, 6,
        &s_task, FTMCS_CAMERA_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create native Y8 tracking task");
        s_running = false;
        initial_stats.running = false;
        stats_publish(&initial_stats);
        frex_sync_disable();
        camera_stop();
        return false;
    }
    return true;
}

bool live_track_stop(void)
{
    s_running = false;
    ++s_run_generation;
    /* A raw capture timeout can be several seconds. Do not let a subsequent
     * camera reconfiguration overlap the old DMA consumer. */
    for (int i = 0; i < 120 && s_task; i++) {
        vTaskDelay(pdMS_TO_TICKS(50));
    }
    if (s_task) {
        ESP_LOGE(TAG, "stop timed out; camera framebuffer may still be leased");
        return false;
    }
    frex_sync_disable();
    live_track_stats_t stats = stats_snapshot();
    stats.running = false;
    stats_publish(&stats);
    ESP_LOGI(TAG, "stopped (frames=%" PRIu32 " markers=%" PRIu32 ")",
             stats.frames, stats.markers_total);
    return true;
}

/* A timed-out stop leaves s_running false while the task may still own an
 * esp32-camera framebuffer. Report that lifecycle state as running so every
 * later mode transition retries the join instead of reconfiguring underneath
 * the old consumer. */
bool live_track_running(void) { return s_running || s_task != NULL; }

live_track_stats_t live_track_get_stats(void)
{
    /* `running` is published with the session counters. In particular it
     * remains true while a stopped task is still joining, so a stats read can
     * never combine old counters with a new lifecycle flag. */
    return stats_snapshot();
}

void live_track_print_stats(void)
{
    live_track_stats_t stats = live_track_get_stats();
    uint64_t now_us = (uint64_t)esp_timer_get_time();
    uint64_t elapsed_us = stats.started_us && now_us > stats.started_us
        ? now_us - stats.started_us : 0;
    double measured_fps = elapsed_us
        ? (double)stats.frames * 1000000.0 / (double)elapsed_us : 0.0;
    double source_fps = stats.source_interval_total_us
        ? (double)stats.source_intervals * 1000000.0 /
          (double)stats.source_interval_total_us : 0.0;
    printf("track: running=%d format=Y8 target=%" PRIu32
           " measured=%.2f frames=%" PRIu32 " acquired=%" PRIu32
           " markers=%" PRIu32
           " capture_fail=%" PRIu32 " slots=%" PRIu32
           " skipped=%" PRIu32 " trigger_fail=%" PRIu32
           " detector_overflow=%" PRIu32 " tx_drop=%" PRIu32 "\n",
           stats.running, stats.target_fps, measured_fps, stats.frames,
           stats.frames_acquired, stats.markers_total, stats.capture_failures, stats.cadence_slots,
           stats.cadence_skipped, stats.trigger_failures,
           stats.detector_overflows, stats.transport_drops);
    printf("track source: fps=%.2f interval=%" PRIu32 "/%" PRIu32 "/%" PRIu32
           " cadence_phase=%" PRIu32 "/%" PRIu32
           " us (last/min/max; phase last/max; timestamp is driver-complete, not VSYNC)\n",
           source_fps, stats.source_interval_us, stats.source_interval_min_us,
           stats.source_interval_max_us, stats.cadence_phase_us,
           stats.cadence_phase_max_us);
    printf("track timing us: grab=%" PRIu32 "/%" PRIu32
           " detect=%" PRIu32 "/%" PRIu32
           " correct=%" PRIu32 "/%" PRIu32
           " send=%" PRIu32 "/%" PRIu32 " (last/max)\n",
           stats.capture_wait_us, stats.capture_wait_max_us,
           stats.detection_us, stats.detection_max_us,
           stats.correction_us, stats.correction_max_us,
           stats.send_us, stats.send_max_us);
}
