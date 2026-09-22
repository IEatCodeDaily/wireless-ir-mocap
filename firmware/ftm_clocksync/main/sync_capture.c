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
#include "preview_cadence.h"
#include "raw_preview_limit.h"
static bool s_raw_preview_max;

#include <string.h>

#include "esp_log.h"
#include "esp_rom_sys.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "camera_capture.h"
#include "camera_server.h"
#include "camera_udp.h"
#include "camera_frex_sync.h"
#include "clock_model.h"
#include "node_config.h"
#include "strobe_gpio.h"
#include "task_cores.h"
#include "wifi_setup.h"
#include "recovery.h"

static const char *TAG = "sync_capture";

static TaskHandle_t s_task = NULL;
static TaskHandle_t s_trigger_task = NULL;
static volatile bool s_running = false;
static uint32_t      s_period_us = 100000;
static uint32_t      s_cadence_fps = 0; /* non-zero for exact-rate UDP cadence */
static cam_res_t     s_res = CAM_RES_VGA;
static bool          s_udp = false;
static bool          s_free_preview = false;
static volatile bool s_frame_log = false;
static volatile bool s_stats_frex;
static volatile uint32_t s_stats_clock_failures;
static volatile uint32_t s_stats_clock_generation;
static volatile uint32_t s_stats_invalid_waits;
static volatile uint32_t s_stats_trigger_failures;
static volatile uint32_t s_stats_trigger_slots;
static volatile uint32_t s_stats_grab_attempts;
static volatile uint32_t s_stats_grab_failures;
static volatile uint32_t s_stats_stale_rejects;
static volatile uint32_t s_stats_recoveries;
static volatile uint32_t s_stats_recovery_failures;
static volatile uint32_t s_stats_frames_published;
static volatile uint32_t s_stats_transport_drops;
static volatile uint32_t s_stats_transport_sent;
static volatile int32_t s_stats_last_latency_us;
static volatile uint32_t s_stats_epoch_rejects;

#define TRIGGER_HISTORY_LEN 16
static int64_t s_trigger_history[TRIGGER_HISTORY_LEN];
static uint8_t s_trigger_history_head;
static portMUX_TYPE s_trigger_lock = portMUX_INITIALIZER_UNLOCKED;

static void reset_stats(void)
{
    s_stats_frex = false;
    s_stats_clock_failures = 0;
    s_stats_clock_generation = 0;
    s_stats_invalid_waits = 0;
    s_stats_trigger_failures = 0;
    s_stats_trigger_slots = 0;
    s_stats_grab_attempts = 0;
    s_stats_grab_failures = 0;
    s_stats_stale_rejects = 0;
    s_stats_recoveries = 0;
    s_stats_recovery_failures = 0;
    s_stats_frames_published = 0;
    s_stats_transport_drops = 0;
    s_stats_transport_sent = 0;
    s_stats_last_latency_us = 0;
    s_stats_epoch_rejects = 0;
    taskENTER_CRITICAL(&s_trigger_lock);
    memset(s_trigger_history, 0, sizeof(s_trigger_history));
    s_trigger_history_head = 0;
    taskEXIT_CRITICAL(&s_trigger_lock);
}

static inline uint64_t us_to_ps(uint64_t us) { return us * 1000000ULL; }
static inline uint64_t ps_to_us(uint64_t ps) { return ps / 1000000ULL; }

/* Synchronized UDP capture applies the high-rate sensor envelope by default.
 *
 * Historically this defaulted to false because the high-rate profile produced
 * an all-black JPEG - every frame compressing to the same 2126-byte constant.
 * That was the preview-exposure bug, not this profile: the preview PLL ran
 * QVGA/VGA at VCO 800 MHz while only HD used 560, and OV5640 exposure is
 * counted in row periods, so the short row period starved the sensor of light.
 * Fixed by using one preview VCO for every resolution.
 *
 * With that fixed the profile is what synchronized throughput depends on.
 * Without it the trigger fires on time but the sensor has no frame ready:
 * measured grabs 141 in 12 s with zero drops anywhere downstream, i.e. ~15 fps
 * whatever cadence was requested. Enabling it took QVGA sync 15.0 -> 60.0 fps
 * at a requested 60.
 *
 * `cam hirate off` restores the stock envelope for comparison. */
static bool s_high_rate_qvga = true;

bool sync_capture_set_high_rate_qvga(bool enable)
{
    s_high_rate_qvga = enable;
    return true;
}

bool sync_capture_high_rate_qvga(void) { return s_high_rate_qvga; }

/* Rolling shutter is the default synchronized mode.
 *
 * Measured on the IR rig, same exposure/gain on all three nodes: rolling put
 * the LED on 3/3 nodes (peak 133/125/126, background 6.0), FREX on 2/3 - node
 * 0 came back dead (peak 6). A mode that silently drops a camera costs a
 * triangulation ray, which outweighs FREX's zero intra-frame skew.
 *
 * FREX's advantage is already neutralised in software: every IRP1 packet
 * carries row_period_ns and Irp1Packet::marker_capture_us() gives each marker
 * its own capture instant, so rolling skew is corrected analytically per
 * marker rather than asserted away by the sensor.
 *
 * FREX stays reachable with `cam syncfrex on` for skew-critical comparisons. */
static bool s_frex_enabled = false;

bool sync_capture_set_frex_enabled(bool enable)
{
    s_frex_enabled = enable;
    return true;
}

bool sync_capture_frex_enabled(void) { return s_frex_enabled; }

/* Exposure handed to FREX, in sensor row periods (Tlines).
 *
 * FREX takes over the shutter in synchronized mode, so this - not the sensor's
 * AEC/exposure registers - is what actually determines image brightness. It
 * must stay BELOW the frame's total row count (VTS) or the shutter is still
 * open when the next readout starts.
 *
 * VTS is 500 at QVGA and 744 at VGA/720p. Cap at 80% of the smaller value so
 * one number is safe at every resolution and still leaves vertical blanking.
 * ponytail: single clamp, not per-resolution, because the operator's tuning
 * value is already resolution-aware - split it only if a mode appears whose
 * VTS drops below 500.
 */
#define FREX_MAX_EXPOSURE_LINES 400U

static uint16_t frex_exposure_lines(void)
{
    camera_tuning_t tuning;
    camera_get_tuning(&tuning);
    /* Automatic (-1) has no meaning once FREX owns the shutter: there is no
     * AEC loop driving it. Use the cap, which is a correct mid-scale exposure
     * for this rig rather than the sensor's 1024-line reset default. */
    if (tuning.exposure_lines < 1) return FREX_MAX_EXPOSURE_LINES;
    if ((uint32_t)tuning.exposure_lines > FREX_MAX_EXPOSURE_LINES) {
        return FREX_MAX_EXPOSURE_LINES;
    }
    return (uint16_t)tuning.exposure_lines;
}

static bool configure_udp_sensor(cam_res_t res, uint32_t cadence_fps)
{
    if (!camera_start(res) || !camera_config_sync_mode()) return false;
    /* The high-rate envelope was gated to QVGA, so VGA and HD synchronized
     * previews ran stock sensor timing and stalled at ~13 fps however fast the
     * cadence asked. The envelope is a sensor timing profile, not a
     * QVGA-specific one; apply it at whatever resolution is synchronized. */
    if (s_high_rate_qvga) {
        /* The sensor envelope must outrun the trigger cadence, never match it.
         *
         * This used to be `cadence_fps <= 20 ? 60 : cadence_fps`, which gave
         * slow cadences headroom and gave everything else exactly none: asking
         * for 30 fps programmed the sensor for 30 too, so each trigger arrived
         * just before a frame was ready and the node captured every second slot.
         * Measured on all four nodes: requested 30 -> 15.9, requested 45 ->
         * 15.8, both exactly half, with a 66667 us period between the slots
         * actually used. Requested 60 -> 63.5, because 60 was the one value
         * that happened to sit under the sensor's real ceiling.
         *
         * Doubling restores the margin at every cadence and costs nothing: the
         * trigger still decides when a frame is taken, the sensor just always
         * has one ready. Clamped to the profile's ceiling, measured at ~65 fps
         * for QVGA, so a fast cadence does not ask for timing the sensor cannot
         * produce. */
        /* The sensor envelope must outrun the trigger AND avoid landing on an
         * integer multiple of it.
         *
         * Doubling alone is not enough. Measured at 720p/15 fps: 15*2=30,
         * floored to 60, gives slot/frame_period = 4.000 exactly, so every
         * trigger arrives at the same sensor phase and the node rejects more
         * frames than it keeps (stale=6274 against frames=6036). The earlier
         * beat analysis found rejection spikes whenever that ratio sits within
         * ~0.03 of an integer, which a pure doubling guarantees.
         *
         * Multiply by 2.5 instead: the ratio becomes x.5 for every cadence, the
         * furthest point from an integer, while still giving the sensor more
         * than enough headroom over the trigger.
         * ponytail: fixed 2.5x; make it adaptive only if a sensor profile
         * appears whose ceiling forces a ratio back onto an integer. */
        uint32_t sensor_rate = (cadence_fps * 5U) / 2U;
        if (sensor_rate < 60) sensor_rate = 60;
        if (sensor_rate > 120) sensor_rate = 120;
        /* No field-of-view clamp: the sensor profile now keeps the FULL field
         * at every rate (see camera_enable_high_rate_stream). This used to pin
         * sensor_rate to 50 to avoid a centred 640x480 ROI that cropped away
         * 15/16ths of the array; that ROI is gone, so the trigger headroom no
         * longer costs coverage and needs no clamp. */
        /* Re-check after clamping: the floor and ceiling can themselves land
         * on an integer ratio (60/15 = 4, 120/120 = 1). Nudge DOWNWARD off the
         * integer, but never below the cadence itself - subtracting half the
         * cadence at the 120 fps ceiling would leave the sensor slower than
         * the trigger, which starves capture entirely. */
        if (cadence_fps > 0 && sensor_rate % cadence_fps == 0) {
            uint32_t nudge = cadence_fps / 2;
            if (nudge == 0) nudge = 1;
            if (sensor_rate > cadence_fps + nudge) {
                sensor_rate -= nudge;
            } else if (sensor_rate + nudge <= 120) {
                sensor_rate += nudge;
            } else {
                /* Pinned at the ceiling with no room either way: accept the
                 * integer ratio rather than starve the trigger. */
                sensor_rate = 120;
            }
        }
        if (!camera_enable_high_rate_stream(sensor_rate)) return false;
    }
    /* Reapply the persisted/user-selected profile after ANY sensor timing
     * change. This used to sit inside the high-rate branch, so with the
     * envelope disabled the commanded exposure/gain never reached the sensor
     * and AEC kept driving it - observed as 885 rows / gain 15.5 on a node
     * commanded to 8 rows / gain 1, which is what made synchronized frames
     * look black on one node and blown out on another. JPEG quality and
     * exposure are tuning controls, not throughput knobs. */
    if (!camera_apply_tuning()) return false;
    return true;
}

/* Every node running a Wi-Fi preview is associated to the same Studio
 * hotspot. Its STA TSF is therefore a hardware-maintained shared microsecond
 * clock. FTM still measures relative clock quality, but its raw t1..t4 epoch
 * is not esp_timer's epoch; feeding esp_timer directly into that model made
 * different nodes report unrelated "global" ticks after a leader reboot.
 *
 * Pair one TSF read with the midpoint of two local timer reads. The pair lets
 * us sleep on esp_timer while scheduling and timestamping in the common TSF
 * domain. Sampling every cadence also follows AP/STA clock correction without
 * accumulating software drift.
 */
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

static void record_trigger(int64_t tick_us)
{
    taskENTER_CRITICAL(&s_trigger_lock);
    s_trigger_history[s_trigger_history_head] = tick_us;
    s_trigger_history_head = (uint8_t)((s_trigger_history_head + 1) %
                                       TRIGGER_HISTORY_LEN);
    taskEXIT_CRITICAL(&s_trigger_lock);
}

static bool match_trigger(int64_t cap_us, int64_t last_tick_us,
                          int64_t *tick_us, int32_t *latency_us)
{
    int64_t history[TRIGGER_HISTORY_LEN];
    taskENTER_CRITICAL(&s_trigger_lock);
    memcpy(history, s_trigger_history, sizeof(history));
    taskEXIT_CRITICAL(&s_trigger_lock);
    int64_t best_tick = 0;
    int64_t best_error = INT64_MAX;
    int64_t best_latency = 0;
    for (int i = 0; i < TRIGGER_HISTORY_LEN; ++i) {
        int64_t candidate = history[i];
        if (candidate <= last_tick_us) continue;
        int64_t latency = cap_us - candidate;
        if (latency < -1000 || latency > 12000) continue;
        int64_t error = latency - 4000;
        if (error < 0) error = -error;
        if (error < best_error) {
            best_error = error;
            best_tick = candidate;
            best_latency = latency;
        }
    }
    if (!best_tick) return false;
    *tick_us = best_tick;
    *latency_us = (int32_t)best_latency;
    return true;
}

/* High-rate exposure edges cannot share a blocking task with JPEG DMA: a
 * framebuffer may complete after the next 8.333 ms slot. This higher-priority
 * task issues every viable absolute TSF-grid trigger independently. */
static void high_rate_trigger_task(void *arg)
{
    (void)arg;
    const uint64_t period_ps = 1000000000000ULL / s_cadence_fps;
    uint64_t last_tick_ps = 0;
    while (s_running) {
        int64_t shared_us = 0, local_us = 0;
        if (!sample_shared_clock(&shared_us, &local_us)) {
            s_stats_clock_failures++;
            vTaskDelay(pdMS_TO_TICKS(10));
            continue;
        }
        uint64_t tick_ps = ((us_to_ps((uint64_t)shared_us) / period_ps) + 1) *
                           period_ps;
        /* shared_us has microsecond resolution while a 120 Hz period has a
         * repeating 1/3 us fraction. Immediately after a floored boundary,
         * recomputing from shared_us can select that same rational slot a
         * second time. Advance monotonically by cadence index. */
        if (tick_ps <= last_tick_ps) tick_ps = last_tick_ps + period_ps;
        int64_t tick_us = (int64_t)ps_to_us(tick_ps);
        int64_t local_tick_us = local_us + tick_us - shared_us;
        int64_t wait_us = local_tick_us - esp_timer_get_time();
        if (wait_us <= 0 || wait_us > 100000) {
            s_stats_invalid_waits++;
            taskYIELD();
            continue;
        }
        if (wait_us > 2000) {
            vTaskDelay(pdMS_TO_TICKS((wait_us - 1500) / 1000));
        }
        while (local_tick_us - esp_timer_get_time() > 0) { }
        s_stats_trigger_slots++;
        if (frex_sync_trigger()) {
            last_tick_ps = tick_ps;
            record_trigger(tick_us);
        }
        else s_stats_trigger_failures++;
    }
    s_trigger_task = NULL;
    vTaskDelete(NULL);
}

static void high_rate_capture_task(void *arg)
{
    (void)arg;
    uint32_t sequence = 0;
    int64_t last_tick_us = 0;
    ESP_LOGI(TAG, "pipelined scheduler: fps=%lu res=QVGA transport=UDP-MJPEG",
             (unsigned long)s_cadence_fps);
    while (s_running) {
        size_t len = 0;
        int64_t cap_local_us = 0;
        s_stats_grab_attempts++;
        const uint8_t *jpeg = camera_grab_jpeg(&len, &cap_local_us);
        if (!s_running) {
            if (jpeg) camera_release(jpeg);
            break;
        }
        if (!jpeg || !len) {
            s_stats_grab_failures++;
            continue;
        }
        int64_t shared_now = 0, local_now = 0;
        int64_t cap_us = cap_local_us;
        if (sample_shared_clock(&shared_now, &local_now)) {
            cap_us = shared_now - (local_now - cap_local_us);
        }
        int64_t tick_us = 0;
        int32_t latency_us = 0;
        if (!match_trigger(cap_us, last_tick_us, &tick_us, &latency_us)) {
            s_stats_stale_rejects++;
            camera_release(jpeg);
            continue;
        }
        last_tick_us = tick_us;
        s_stats_last_latency_us = latency_us;
        uint16_t width = 0, height = 0;
        camera_get_framesize(&width, &height);
        bool queued = camera_udp_send_jpeg(jpeg, len, ++sequence,
                                           tick_us, cap_us, width, height);
        camera_release(jpeg);
        s_stats_frames_published++;
        if (!queued) s_stats_transport_drops++;
        else s_stats_transport_sent++;
    }
    s_running = false;
    for (int i = 0; i < 20 && s_trigger_task; ++i) {
        vTaskDelay(pdMS_TO_TICKS(10));
    }
    frex_sync_disable();
    s_stats_frex = false;
    if (camera_udp_running()) camera_udp_stop();
    camera_stop();
    s_task = NULL;
    vTaskDelete(NULL);
}

static void scheduler_task(void *arg)
{
    const uint64_t period_us = s_period_us;
    const uint64_t period_ps = s_cadence_fps
        ? 1000000000000ULL / s_cadence_fps
        : period_us * 1000000ULL;
    uint32_t frame_seq = 0;
    uint32_t dropped = 0;
    uint32_t stale = 0;
    uint32_t consecutive_bad = 0;
    uint8_t clock_bssid[6] = {0};
    bool have_clock_bssid = false;
    int64_t last_shared_us = 0;

    ESP_LOGI(TAG, "scheduler: period=%luus res=%s transport=%s role=%s (sole grabber)",
             (unsigned long)s_period_us,
             s_res == CAM_RES_QVGA ? "QVGA" :
             s_res == CAM_RES_SXGA ? "SXGA" :
             s_res == CAM_RES_HD ? "HD" :
             s_res == CAM_RES_FHD ? "FHD" : "VGA",
             s_udp ? "UDP-MJPEG" : "TCP-Y8",
             "NODE");

    /* Enable OV5640 FREX Mode 2 (I2C software trigger). Each frex_sync_trigger()
     * call starts a fresh exposure deterministically -- no waiting for the
     * sensor's free-running VSYNC. This is what collapses the ~13ms sensor-
     * phase offset to sub-ms. */
    bool frex_ok = false;
    if (s_frex_enabled) {
        frex_ok = frex_sync_active() || frex_sync_enable(frex_exposure_lines());
        if (!frex_ok) {
            /* FREX was asked for and the sensor refused. Never label
             * free-running images as synchronized: fail closed. */
            ESP_LOGE(TAG, "FREX unavailable; refusing synchronized capture");
            s_running = false;
        } else {
            ESP_LOGI(TAG, "FREX Mode 2 active: I2C-triggered exposure sync");
        }
    } else {
        /* Deliberate rolling-shutter sync: the tick below still fires on the
         * shared FTM cadence, so nodes stay aligned; only the intra-frame
         * row skew returns. */
        frex_sync_disable();
        ESP_LOGW(TAG, "FREX disabled: rolling-shutter synchronized capture");
    }
    s_stats_frex = frex_ok;

    while (s_running) {
        /* --- compute the next global sync tick --- */
        int64_t now_shared_us = 0;
        int64_t sampled_local_us = 0;
        wifi_ap_record_t ap = {0};
        if (esp_wifi_sta_get_ap_info(&ap) != ESP_OK) {
            s_stats_clock_failures++;
            vTaskDelay(pdMS_TO_TICKS(100));
            continue;
        }
        if (!have_clock_bssid || memcmp(clock_bssid, ap.bssid, sizeof(clock_bssid)) != 0) {
            if (have_clock_bssid) {
                s_stats_clock_generation++;
                s_stats_clock_failures++;
                ESP_LOGW(TAG, "hotspot BSSID changed; resetting synchronized cadence epoch");
            }
            memcpy(clock_bssid, ap.bssid, sizeof(clock_bssid));
            have_clock_bssid = true;
            last_shared_us = 0;
        }
        if (!sample_shared_clock(&now_shared_us, &sampled_local_us)) {
            s_stats_clock_failures++;
            vTaskDelay(pdMS_TO_TICKS(100));
            continue;
        }
        if (last_shared_us > 0 && now_shared_us <= last_shared_us) {
            s_stats_clock_generation++;
            s_stats_clock_failures++;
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

        /* --- precise sleep until next_local_us (the tick instant) --- */
        int64_t wait_us = (int64_t)next_local_us - esp_timer_get_time();
        if (wait_us <= 0 || wait_us > (int64_t)(period_us * 2 + 1000000)) {
            s_stats_invalid_waits++;
            uint32_t half_ms = (s_period_us / 2000U); if (!half_ms) half_ms = 1;
            vTaskDelay(pdMS_TO_TICKS(half_ms));
            continue;
        }
        if (wait_us > 2000) vTaskDelay(pdMS_TO_TICKS((wait_us - 1500) / 1000));
        while ((int64_t)next_local_us - esp_timer_get_time() > 0) { /* spin */ }

        /* tick_us is the shared hotspot TSF cadence instant and is directly
         * comparable across nodes, including across leader re-election. */
        int64_t tick_us = (int64_t)next_shared_us;

        /* --- trigger + grab ---
         * FREX Mode 2 triggers a fresh exposure via I2C, but the sensor also
         * keeps producing free-running frames. With fb_count=1, fb_get() may
         * return either type. We detect the FREX-triggered frame by its
         * deterministic ~5ms latency; free-running frames have ~50ms or
         * negative latency (stale). Only emit the FREX frames to keep the
         * serial data clean. */
        bool trigger_ok = true;
        if (frex_ok && !frex_sync_trigger()) {
            s_stats_trigger_failures++;
            consecutive_bad++;
            trigger_ok = false;
        }
        /* At the 100/120 Hz QVGA tier the previous JPEG completes about
         * 3.3 ms before this tick and the triggered one about 4 ms after it.
         * Let both reach the two-buffer GRAB_LATEST queue before dequeuing;
         * otherwise the FIFO path rejects the old frame and blocks for a
         * second sensor period, hard-capping valid synchronized output at
         * roughly 60 FPS. This delay is relative to the already-fired GPIO/
         * FREX edge and therefore does not move the exposure timestamp. */
        if (trigger_ok && s_udp && s_cadence_fps > 90) {
            esp_rom_delay_us(4500);
        }
        size_t frame_len = 0;
        int gray_stride = 0;
        int64_t cap_us = 0;
        const uint8_t *frame = NULL;
        /* esp-camera can still have the previous free-running framebuffer in
         * its single-buffer queue when FREX is triggered. Reject that stale
         * buffer by timestamp, then wait for the current trigger's frame. A
         * frame is never published merely because it was the first returned
         * buffer. Two retries cover the one queued stale frame plus the fresh
         * capture without creating an unbounded cadence overrun. */
        for (int grab_attempt = 0; trigger_ok && grab_attempt < 3; grab_attempt++) {
            s_stats_grab_attempts++;
            frame = s_udp
                ? camera_grab_jpeg(&frame_len, &cap_us)
                : camera_grab_gray(&frame_len, &gray_stride, &cap_us);
            if (!s_running) {
                if (frame) camera_release(frame);
                frame = NULL;
                frame_len = 0;
                break;
            }
            if (!frame || frame_len == 0) {
                s_stats_grab_failures++;
                consecutive_bad++;
                break;
            }

            int64_t cap_shared_now = 0;
            int64_t cap_local_now = 0;
            if (sample_shared_clock(&cap_shared_now, &cap_local_now)) {
                cap_us = cap_shared_now - (cap_local_now - cap_us);
            }
            int64_t latency_us = cap_us - tick_us;
            s_stats_last_latency_us = (int32_t)latency_us;
            /* Frames carrying a timestamp from before this cadence started
             * (queued across a mode switch, or from a driver buffer that was
             * never re-stamped) arrive with an absurd latency - measured
             * +2,834,232 us and -60,317 us on one node. Those are not late
             * frames, they are frames from another epoch, and retrying the
             * grab only re-reads the same queue. Count them separately so the
             * cause is visible instead of being hidden in `stale`, and drain
             * the queue rather than spending all three attempts on it. */
            if (frex_ok && (latency_us < -100000 || latency_us > 100000)) {
                camera_release(frame);
                frame = NULL;
                frame_len = 0;
                s_stats_epoch_rejects++;
                consecutive_bad++;
                continue;
            }
            /* Trigger-to-delivery latency is exposure + readout + JPEG encode,
             * so it scales with the mode. A fixed 20 ms ceiling was tuned for
             * small grayscale frames and rejects healthy 720p JPEG frames,
             * which measure ~44.5 ms at exposure 300 (9.9 ms integration plus
             * readout and encode). Every third rejection rebuilds the sensor,
             * a ~2.7 s blackout - the node reported recover=22 against
             * frames=310, roughly 7% of the session spent rebuilding, which
             * surfaced as preview stalls while the source looked healthy.
             *
             * Allow one full frame period plus the 20 ms floor. A frame later
             * than that really has missed its slot, so the sync contract still
             * holds; a frame merely slower than 20 ms has not. */
            int32_t latency_ceiling_us = (int32_t)s_period_us + 20000;
            if (frex_ok && (latency_us < 0 || latency_us > latency_ceiling_us)) {
                camera_release(frame);
                frame = NULL;
                frame_len = 0;
                stale++;
                consecutive_bad++;
                s_stats_stale_rejects++;
                continue;
            }
            consecutive_bad = 0;
            break;
        }
        /* A subset of OV5640 restarts occasionally comes up one free-running
         * phase (~39 ms) away from the FREX cadence. Repeatedly accepting or
         * relabeling those frames would violate the sync contract. After one
         * full three-buffer rejection window, rebuild the sensor in this sole
         * owner task and re-arm FREX. This is the same transition that recovers
         * the phase manually, but is bounded and invisible to the transport. */
        if (!frame && s_running && frex_ok && consecutive_bad >= 3) {
            s_stats_recoveries++;
            ESP_LOGW(TAG, "stale capture phase persisted; rebuilding synchronized sensor");
            frex_sync_disable();
            camera_stop();
            uint32_t cadence_fps = (1000000U + s_period_us / 2U) / s_period_us;
            bool recovered = s_udp
                ? configure_udp_sensor(s_res, cadence_fps)
                : (camera_start_grayscale(s_res) && camera_config_sync_mode());
            frex_ok = recovered && frex_sync_enable(frex_exposure_lines());
            s_stats_frex = frex_ok;
            if (!frex_ok) {
                s_stats_recovery_failures++;
                /* Name the half that failed. "recovery failed" alone cost a
                 * debugging session: the fleet stopped with frex=0 after a few
                 * hundred frames and the log could not say whether the sensor
                 * rebuild or the FREX re-arm was at fault. */
                ESP_LOGE(TAG,
                         "synchronized sensor recovery failed (sensor_rebuilt=%d frex_rearmed=%d)",
                         (int)recovered, (int)(recovered && frex_sync_active()));
                s_running = false;
            }
            consecutive_bad = 0;
            continue;
        }
        if (frame && frame_len > 0 && (s_udp || gray_stride == 1)) {
            frame_seq++;
            bool queued;
            if (s_udp) {
                uint16_t width = 0, height = 0;
                camera_get_framesize(&width, &height);
                queued = camera_udp_send_jpeg(frame, frame_len, frame_seq,
                                              tick_us, cap_us, width, height);
            } else {
                /* Copy the synchronized native-Y frame into the latest-frame
                 * TCP queue before returning the camera framebuffer. */
                queued = camera_server_queue_frame(frame, frame_len,
                                                   tick_us, cap_us);
            }
            camera_release(frame);
            s_stats_frames_published++;
            if (!queued) {
                dropped++;
                s_stats_transport_drops++;
            } else {
                s_stats_transport_sent++;
            }
            /* Explicit diagnostic mode only; never serialize UART text in the
             * default synchronized capture hot path. */
            if (s_frame_log) {
                char fs[96];
                int fsn = snprintf(fs, sizeof(fs), "FS,%u,%lld,%lld,%lld\n",
                                   (unsigned)node_config_get_id(),
                                   (long long)tick_us, (long long)cap_us,
                                   (long long)(cap_us - tick_us));
                if (fsn > 0) {
                    fputs(fs, stdout);
                }
            }
        }
    }
    /* The task is the sole camera owner, so it must also release every mode
     * resource on autonomous failure. Previously a failed recovery exited
     * with the UDP socket/camera still live while running=false, preventing
     * mode_ctrl from finding anything to stop. */
    frex_sync_disable();
    s_stats_frex = false;
    if (camera_server_running() && !camera_server_stop()) {
        ESP_LOGE(TAG, "TCP camera worker did not stop during scheduler cleanup");
    }
    if (camera_udp_running()) camera_udp_stop();
    camera_stop();
    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

bool sync_capture_start(uint32_t period_ms, cam_res_t res)
{
    if (s_running) {
        if (!s_udp && period_ms * 1000U == s_period_us && res == s_res) return true;
        if (!sync_capture_stop()) return false;
    }
    if (camera_server_running() && !camera_server_stop()) return false;
    /* Synchronized Wi-Fi preview is native Y8. The server only transmits
     * scheduler-produced frames and never grabs independently. */
    if (!camera_start_grayscale(res) || !camera_config_sync_mode() ||
        !camera_server_start_sync(res) ||
        (s_frex_enabled && !frex_sync_enable(frex_exposure_lines()))) {
        ESP_LOGE(TAG, "sync camera configuration failed");
        frex_sync_disable();
        if (camera_server_running()) (void)camera_server_stop();
        camera_stop();
        return false;
    }
    if (period_ms < 10) period_ms = 10;
    if (period_ms > 10000) period_ms = 10000;
    s_period_us = period_ms * 1000U;
    s_cadence_fps = 0;
    s_res = res;
    s_udp = false;
    reset_stats();
    s_stats_frex = frex_sync_active();
    s_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(scheduler_task, "sync_cap", 6144,
                                            NULL, 5, &s_task,
                                            FTMCS_CAMERA_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create scheduler task");
        s_running = false;
        frex_sync_disable();
        if (camera_server_running() && !camera_server_stop()) {
            ESP_LOGE(TAG, "TCP camera worker survived scheduler start failure");
            return false;
        }
        camera_stop();
        return false;
    }
    return true;
}

bool sync_capture_start_udp(uint32_t fps, cam_res_t res)
{
    if (fps == 0) fps = 20;
    if (fps > 120) fps = 120;
    uint32_t period_us = (1000000U + fps / 2U) / fps;
    if (s_running) {
        if (s_udp && !s_free_preview && s_period_us == period_us && s_res == res) return true;
        if (!sync_capture_stop()) return false;
    }
    /* JPEG keeps Wi-Fi bandwidth practical: raw QVGA Y8 at 60 Hz is already
     * 4.6 MB/s per node before 802.11 overhead. UDP removes delivery
     * backpressure, not the sensor's exposure/encoder work. */
    /* FREX owns the shutter in synchronized mode, so the sensor's own exposure
     * registers no longer control the image - passing 0 here left FREX at its
     * reset default of 1024 Tlines, which is LONGER than the frame period at
     * every resolution (1.38x at VGA/720p VTS 744, 2.05x at QVGA VTS 500).
     *
     * The shutter was therefore still open when the next readout began, which
     * is why `exposure_lines` behaved non-monotonically in synchronized mode
     * while free-running looked fine, and why VGA suffered worst: it bins 16.7
     * photosites per output pixel against 720p's 4.2, collecting ~4x the light.
     *
     * Measured, same scene and settings, only `synchronized` differing:
     *   VGA free  256 distinct luma levels, sharpness 2.28
     *   VGA sync   17 distinct luma levels, sharpness 0.07
     *
     * Hand FREX the operator's requested exposure so the two agree. */
    if (!configure_udp_sensor(res, fps) ||
        (s_frex_enabled && !frex_sync_enable(frex_exposure_lines()))) {
        ESP_LOGE(TAG, "synchronized UDP camera configuration failed");
        frex_sync_disable();
        camera_stop();
        return false;
    }
    /* Keep high-rate capture independent from what one 2.4 GHz link can
     * display. The sender deterministically selects cadence slots before UDP
     * fragmentation; tracking/timing and GPIO still run at the requested
     * source rate. */
    camera_udp_set_rate_limit(fps, 80);
    if (!camera_udp_start()) {
        ESP_LOGE(TAG, "synchronized UDP socket configuration failed");
        camera_stop();
        return false;
    }
    s_period_us = period_us;
    s_cadence_fps = fps;
    s_res = res;
    s_udp = true;
    s_free_preview = false;
    reset_stats();
    s_stats_frex = frex_sync_active();
    s_running = true;
    if (fps > 90 && res == CAM_RES_QVGA) {
        BaseType_t trigger_ok = xTaskCreatePinnedToCore(
            high_rate_trigger_task, "sync_trig", 4096, NULL, 6,
            &s_trigger_task, FTMCS_CAMERA_CORE);
        BaseType_t capture_ok = trigger_ok == pdPASS
            ? xTaskCreatePinnedToCore(high_rate_capture_task, "sync_udp", 6144,
                                      NULL, 5, &s_task, FTMCS_CAMERA_CORE)
            : pdFAIL;
        if (trigger_ok != pdPASS || capture_ok != pdPASS) {
            ESP_LOGE(TAG, "failed to create pipelined synchronized UDP tasks");
            s_running = false;
            for (int i = 0; i < 20 && s_trigger_task; ++i) {
                vTaskDelay(pdMS_TO_TICKS(10));
            }
            frex_sync_disable();
            camera_udp_stop();
            camera_stop();
            return false;
        }
        return true;
    }
    BaseType_t ok = xTaskCreatePinnedToCore(scheduler_task, "sync_udp", 6144,
                                            NULL, 5, &s_task,
                                            FTMCS_CAMERA_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create UDP scheduler task");
        s_running = false;
        frex_sync_disable();
        camera_udp_stop();
        camera_stop();
        return false;
    }
    return true;
}

static void free_preview_task(void *arg)
{
    (void)arg;
    uint32_t sequence = 0;
    int64_t next_send_us = 0;
    uint16_t width = 0, height = 0;
    camera_get_framesize(&width, &height);
    uint32_t guard = recovery_begin(REC_CAMERA_STREAM, 20000);
    bool gray = camera_is_grayscale();
    while (s_running) {
        size_t len = 0;
        int64_t captured_us = 0;
        s_stats_grab_attempts++;
        int stride = 0;
        const uint8_t *jpeg = gray ? camera_grab_gray(&len, &stride, &captured_us)
                                   : camera_grab_jpeg(&len, &captured_us);
        if (!s_running) { if (jpeg) camera_release(jpeg); break; }
        if (!jpeg || !len) { s_stats_grab_failures++; continue; }
        recovery_progress(guard);
        ++sequence;
        int64_t now = esp_timer_get_time();
        if (now >= next_send_us) {
            /* Retain free-running frame semantics: tick=0 and SYNCED clear.
             * Capture owns the driver; the sender only owns its pool copy. */
            bool queued = gray ? camera_udp_send_gray_preview(jpeg, len, sequence, captured_us, width, height)
                               : camera_udp_send_jpeg(jpeg, len, sequence, 0, captured_us, width, height);
            s_stats_frames_published++;
            if (!queued) s_stats_transport_drops++;
            /* Advance the original grid: now+period halves delivery when the
             * source is only slightly faster than the requested cap. Skip missed
             * opportunities without accumulating a catch-up burst. */
            next_send_us = preview_next_deadline(now, next_send_us, s_period_us);
        }
        camera_release(jpeg);
        taskYIELD();
    }
    recovery_end(guard);
    camera_udp_stop();
    camera_stop();
    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

bool sync_capture_start_udp_preview(uint32_t fps, cam_res_t res, bool gray)
{
    if (gray && res != CAM_RES_QVGA) return false;
    fps=raw_preview_effective_fps(fps,gray,s_raw_preview_max);
    if (sync_capture_running() && !sync_capture_stop()) return false;
    if (!(gray ? camera_start_grayscale(res) : camera_start(res)) || !camera_config_continuous_mode()) return false;
    /* Full-field QVGA profile; faster legacy tiers crop the image and are
     * reserved for explicitly synchronized experiments, not normal preview. */
    if (res == CAM_RES_QVGA && !(gray ? camera_enable_fast_tracking() : camera_enable_high_rate_stream(30))) { camera_stop(); return false; }
    if (!gray && !camera_enable_perf_preview()) { camera_stop(); return false; }
    if (!camera_apply_tuning()) { camera_stop(); return false; }
    if (!gray && !camera_apply_jpeg_mode_preview()) { camera_stop(); return false; }
    if (!camera_prime_preview()) { camera_stop(); return false; }
    camera_udp_set_rate_limit(0, 0);
    if (!camera_udp_start()) { camera_stop(); return false; }
    s_period_us = fps ? (1000000U + fps / 2U) / fps : 0;
    s_cadence_fps = fps;
    s_res = res;
    s_udp = true;
    s_free_preview = true;
    reset_stats();
    s_running = true;
    if (xTaskCreatePinnedToCore(free_preview_task, "preview_udp", 6144, NULL,
                               5, &s_task, FTMCS_CAMERA_CORE) != pdPASS) {
        s_running = false; camera_udp_stop(); camera_stop(); return false;
    }
    return true;
}

bool sync_capture_stop(void)
{
    s_running = false;
    /* esp_camera_fb_get() can wait up to four seconds. The task owns the
     * framebuffer/driver until it acknowledges exit, so never deinitialize
     * the camera after the old one-second best-effort wait. The grab loop
     * checks s_running immediately after each blocking call, making six
     * seconds a bounded full join rather than a deinit/use-after-free race. */
    for (int i = 0; i < 120 && s_task; i++) vTaskDelay(pdMS_TO_TICKS(50));
    for (int i = 0; i < 120 && s_trigger_task; i++) vTaskDelay(pdMS_TO_TICKS(50));
    if (s_task || s_trigger_task) {
        ESP_LOGE(TAG, "capture task did not stop within 6 seconds; preserving camera ownership");
        return false;
    }
    frex_sync_disable();
    /* Every other failure here logs; this one did not, so a node that could not
     * release its TCP camera worker refused every subsequent mode command in
     * silence - accepting the command, staying running=0, and reporting no
     * reason. Observed on the USB node, which needed a restart to recover. */
    if (camera_server_running() && !camera_server_stop()) {
        ESP_LOGE(TAG, "TCP camera worker did not stop; camera ownership preserved");
        return false;
    }
    if (camera_udp_running()) camera_udp_stop();
    camera_stop();
    ESP_LOGI(TAG, "scheduler stopped");
    return true;
}

bool sync_capture_running(void)
{
    return s_running || s_task != NULL || s_trigger_task != NULL;
}

void sync_capture_set_frame_log(bool enabled) { s_frame_log = enabled; }
bool sync_capture_frame_log_enabled(void) { return s_frame_log; }

void sync_capture_get_stats(sync_capture_stats_t *out)
{
    if (!out) return;
    *out = (sync_capture_stats_t) {0};
    out->running = s_running;
    out->udp = s_udp;
    out->frex = s_stats_frex;
    out->period_us = s_period_us;
    out->clock_failures = s_stats_clock_failures;
    out->clock_generation = s_stats_clock_generation;
    out->invalid_waits = s_stats_invalid_waits;
    out->trigger_failures = s_stats_trigger_failures;
    out->trigger_slots = s_stats_trigger_slots;
    out->grab_attempts = s_stats_grab_attempts;
    out->grab_failures = s_stats_grab_failures;
    out->stale_rejects = s_stats_stale_rejects;
    out->recoveries = s_stats_recoveries;
    out->recovery_failures = s_stats_recovery_failures;
    out->frames_published = s_stats_frames_published;
    if (s_udp) {
        camera_udp_stats_t transport = {0};
        camera_udp_get_stats(&transport);
        out->transport_drops = transport.dropped;
        out->transport_sent = transport.sent;
        out->transport_replaced = transport.replaced;
        out->transport_pending = transport.pending;
        out->transport_inflight = transport.inflight;
    } else {
        camera_server_sync_stats_t transport = {0};
        camera_server_get_sync_stats(&transport);
        out->transport_drops = s_stats_transport_drops +
                               transport.failed + transport.discarded;
        out->transport_sent = transport.sent;
        out->transport_replaced = transport.replaced;
        out->transport_pending = transport.pending;
        out->transport_inflight = transport.inflight;
    }
    out->last_latency_us = s_stats_last_latency_us;
    out->epoch_rejects = s_stats_epoch_rejects;
}

bool sync_capture_set_raw_preview_max(bool enabled)
{
    /* Caller holds mode owner. Never mutate an active consumer's cadence. */
    if(sync_capture_running() || camera_running() || camera_udp_running())return false;
    s_raw_preview_max=enabled;return true;
}
bool sync_capture_get_raw_preview_max(void){return s_raw_preview_max;}
