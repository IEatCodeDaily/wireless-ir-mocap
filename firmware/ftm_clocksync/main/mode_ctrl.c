/*
 * mode_ctrl.c -- see mode_ctrl.h.
 *
 * The orchestrator. Knows how to tear down each mode and bring up another:
 *   LIVE_TRACK  : camera -> native Y8 -> centroid telemetry
 *   FRAME_SYNC  : camera -> JPEG,   start sync_capture scheduler
 *   1HZ         : camera off (or left idle), strobe_gpio 1HZ task drives the pin
 *   OFF         : stop everything, pin low
 */
#include "mode_ctrl.h"
#include "camera_udp.h"
#include "recovery.h"

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

#include "camera_capture.h"
#include "camera_server.h"
#include "centroid_detector.h"
#include "live_track.h"
#include "ota_server.h"
#include "strobe_gpio.h"
#include "sync_capture.h"
#include "uvc_webcam.h"

static const char *TAG = "mode_ctrl";

static strobe_mode_t s_current = STROBE_OFF;
/* Detection threshold. 220 was the original default, but measured against a
 * real IR marker it sat at the edge of the blob: node 0 detected 0.04
 * markers/frame at 220 and 0.52 at 180, node 1 0.00 and 0.44. The marker
 * peaks at 255 when present, so 180 keeps ample margin over the ~133 scene
 * floor while catching the blob edges. `cam detect <n>` retunes per rig. */
static uint8_t       s_threshold = 180;
/* Minimum connected-component size. The IR marker images as a 4-5 px blob at
 * QVGA, and at the installed working distance it images as a 1-2 px dot, so
 * the stock 4-px floor discarded every detection. Measured at 30 fps:
 * min_area 4 and 2 found 0 markers, min_area 1 found 165 across 163 bright
 * frames. Tunable from the console (`cam minarea <n>`) since blob size
 * the console (`cam minarea <n>`) rather than fixed. */
static uint16_t      s_min_area = 12;
/* Reject blobs touching the frame edge. Lens vignetting and readout edge
 * artifacts gave node 1 detections pinned to exactly the four image corners
 * while the real marker moved across the scene. `cam border <n>`; 0 = off. */
static uint16_t      s_border = 4;
static cam_res_t     s_live_resolution = CAM_RES_QVGA;
static uint32_t      s_live_fps;
static uint16_t      s_uvc_width;
static bool          s_uvc_jpeg;
static uint32_t      s_uvc_sync_fps;
static volatile uint32_t s_generation;
static SemaphoreHandle_t s_mode_lock;

bool mode_ctrl_init(void)
{
    if (s_mode_lock) return true;
    s_mode_lock = xSemaphoreCreateMutex();
    if (!s_mode_lock) ESP_LOGE(TAG, "could not create mode-control mutex");
    return s_mode_lock != NULL;
}

bool mode_ctrl_run_centroid_selftest(void)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool owner_active = live_track_running() || sync_capture_running() ||
                        camera_server_running() || uvc_webcam_running();
    /* Stopped tracking used to leave the high-priority raw copy driver active.
     * Quiesce it before a CPU-heavy selftest or it can starve the idle watchdog. */
    if (!owner_active) camera_stop();
    bool ok = !owner_active && centroid_detector_selftest();
    if (!owner_active && !centroid_detector_release()) ok = false;
    if (owner_active) {
        ESP_LOGE(TAG, "detector selftest requires camera mode OFF");
    }
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_run_raw_pattern_check(cam_res_t resolution)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool owner_active = live_track_running() || sync_capture_running() ||
                        camera_server_running() || uvc_webcam_running();
    bool ok = !owner_active && camera_check_raw_pattern(resolution);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_set_test_pattern(mode_test_pattern_t pattern)
{
    if (pattern != MODE_TEST_PATTERN_OFF && pattern != MODE_TEST_PATTERN_ON &&
        pattern != MODE_TEST_PATTERN_STATIONARY_COLOR_SQUARES) return false;
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    /* Recheck after taking ownership; another command may have waited on OTA. */
    bool ok = false;
    if (!ota_server_uploading()) {
        ok = pattern == MODE_TEST_PATTERN_STATIONARY_COLOR_SQUARES
            ? camera_set_stationary_color_squares()
            : camera_set_test_pattern(pattern == MODE_TEST_PATTERN_ON);
    }
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_print_sensor_registers(void)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool ok = !ota_server_uploading() && camera_print_sensor_registers();
    xSemaphoreGive(s_mode_lock);
    return ok;
}

static bool stop_running_mode(void)
{
    /* Stop whichever task is currently active. These are all idempotent. */
    if (live_track_running() && !live_track_stop()) return false;
    if (sync_capture_running() && !sync_capture_stop()) return false;
    if (camera_server_running() && !camera_server_stop()) return false;
    if (uvc_webcam_running())      uvc_webcam_stop();
    return true;
}

static bool apply_locked(strobe_mode_t mode, uint16_t value)
{
    bool owner_active = live_track_running() || sync_capture_running() ||
                        camera_server_running() || uvc_webcam_running();
    if (mode == s_current && !owner_active && mode != STROBE_LIVE_TRACK &&
        mode != STROBE_FRAME_SYNC && mode != STROBE_UVC) {
        /* same non-parameterized mode; nothing to do */
        return true;
    }

    /* Tear down the previous mode's task. Camera format is reconfigured by the
     * new mode's start path, so we just stop tasks here. */
    if (!stop_running_mode()) {
        ESP_LOGE(TAG, "previous mode still owns the camera; transition aborted");
        return false;
    }

    strobe_gpio_set_mode(mode);

    switch (mode) {
        case STROBE_LIVE_TRACK: {
            /* value=0 means uncapped: esp_camera_fb_get() naturally blocks on
             * the next sensor frame, so no additional software pacing. */
            uint32_t fps = value;
            s_live_fps = fps;
            centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
            cfg.threshold = s_threshold;
        cfg.min_area = s_min_area;
        cfg.border = s_border;
            cfg.min_area = s_min_area;
            cfg.border = s_border;
            /* QVGA is the throughput mode for on-node detection. Unlike USB
             * preview, centroid telemetry needs no image payload and benefits
             * directly from scanning/capturing one quarter as many pixels. */
            if (!live_track_start(fps, s_live_resolution, &cfg)) {
                ESP_LOGE(TAG, "LIVE_TRACK start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            break;
        }
        case STROBE_FRAME_SYNC: {
            bool udp = (value & MODE_FRAME_UDP_FLAG) != 0;
            uint32_t cadence = udp
                ? (value & MODE_FRAME_UDP_FPS_MASK)
                : (value ? value : CONFIG_FTMCS_SYNC_CAPTURE_DEFAULT_PERIOD_MS);
            cam_res_t resolution = udp
                ? (cam_res_t)((value & MODE_FRAME_UDP_RES_MASK) >> MODE_FRAME_UDP_RES_SHIFT)
                : CAM_RES_VGA;
            bool started = udp
                ? ((value & MODE_FRAME_UDP_FREE_FLAG)
                    ? sync_capture_start_udp_preview(cadence, resolution, (value & MODE_FRAME_UDP_GRAY_FLAG) != 0)
                    : sync_capture_start_udp(cadence, resolution))
                : sync_capture_start(cadence, resolution);
            if (!started) {
                ESP_LOGE(TAG, "FRAME_SYNC start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            /* Timing/control uses the dedicated UART. Do not enumerate a
             * deliberately frame-less UVC device while frame-sync owns the
             * camera; Windows caches that dead graph as "device in use". */
            break;
        }
        case STROBE_1HZ:
            /* Nothing to start besides the strobe task (already done above). */
            break;
        case STROBE_UVC:
            /* UVC is created only while camera preview owns the sensor. UART
             * remains the stable control channel across USB enumeration. */
            /* value is the requested width. Prearm the sensor before USB
             * enumeration so DirectShow never waits on esp-camera reinit. */
            bool uvc_jpeg = (value & MODE_UVC_JPEG_FLAG) != 0;
            uint16_t uvc_width = value & ~MODE_UVC_JPEG_FLAG;
            if (uvc_width == 0) uvc_width = uvc_jpeg ? 640 : 320;
            cam_res_t uvc_res = uvc_width == 320 ? CAM_RES_QVGA :
                                uvc_width == 1280 ? CAM_RES_HD :
                                uvc_width == 1920 ? CAM_RES_FHD : CAM_RES_VGA;
            if (!uvc_webcam_start(uvc_res, uvc_jpeg)) {
                ESP_LOGE(TAG, "UVC start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            break;
        case STROBE_OFF:
        default:
            /* The driver now acknowledges copy-task shutdown before freeing
             * buffers. OFF must stop capture too, rather than leave a high
             * priority copy loop consuming CPU during selftest/control/OTA. */
            camera_stop();
            break;
    }
    s_current = mode;
    ESP_LOGI(TAG, "applied mode %s (value=%u)",
             strobe_gpio_mode_name(mode), value);
    return true;
}

bool mode_ctrl_apply(strobe_mode_t mode, uint16_t value)
{
    if (ota_server_uploading() && mode != STROBE_OFF) {
        ESP_LOGW(TAG, "rejecting %s while OTA is active",
                 strobe_gpio_mode_name(mode));
        return false;
    }
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    uint32_t guard=recovery_begin(REC_MODE,30000);
    if (xSemaphoreTake(s_mode_lock, pdMS_TO_TICKS(10000)) != pdTRUE) { recovery_end(guard); return false; }
    ++s_generation;
    bool ok = apply_locked(mode, value);
    xSemaphoreGive(s_mode_lock);
    recovery_end(guard);
    return ok;
}

bool mode_ctrl_apply_uvc(uint16_t width, bool jpeg, uint32_t sync_fps)
{
    if (ota_server_uploading()) {
        ESP_LOGW(TAG, "rejecting UVC while OTA is active");
        return false;
    }
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (width != 320 && width != 640 && width != 1280 && width != 1920) {
        return false;
    }
    if (!jpeg && width != 320) return false;
    if (sync_fps > 120) sync_fps = 120;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    ++s_generation;
    if (s_current == STROBE_UVC && uvc_webcam_running() &&
        s_uvc_width == width && s_uvc_jpeg == jpeg &&
        s_uvc_sync_fps == sync_fps) {
        xSemaphoreGive(s_mode_lock);
        return true;
    }
    uvc_webcam_set_sync_fps(sync_fps);
    uint16_t value = width | (jpeg ? MODE_UVC_JPEG_FLAG : 0);
    bool ok = apply_locked(STROBE_UVC, value);
    if (ok) {
        s_uvc_width = width;
        s_uvc_jpeg = jpeg;
        s_uvc_sync_fps = sync_fps;
    }
    xSemaphoreGive(s_mode_lock);
    return ok;
}

uint32_t mode_ctrl_generation(void) { return s_generation; }

void mode_ctrl_set_threshold(uint8_t threshold)
{
    if (!s_mode_lock && !mode_ctrl_init()) return;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return;
    s_threshold = threshold;
    ESP_LOGI(TAG, "threshold = %u", threshold);
    /* If LIVE_TRACK is currently running, restart it so the new threshold takes
     * effect immediately. */
    if (s_current == STROBE_LIVE_TRACK && live_track_running()) {
        /* The live_track task reads s_cfg at start; restart picks up the
         * change without silently discarding cadence or geometry. */
        if (!live_track_stop()) {
            ESP_LOGE(TAG, "LIVE_TRACK threshold stop failed");
            xSemaphoreGive(s_mode_lock);
            return;
        }
        centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
        cfg.threshold = s_threshold;
        if (!live_track_start(s_live_fps, s_live_resolution, &cfg)) {
            ESP_LOGE(TAG, "LIVE_TRACK threshold restart failed");
            s_current = STROBE_OFF;
            strobe_gpio_set_mode(STROBE_OFF);
        }
    }
    xSemaphoreGive(s_mode_lock);
}

uint8_t mode_ctrl_get_threshold(void) { return s_threshold; }

bool mode_ctrl_set_min_area(unsigned area)
{
    if (area < 1 || area > 4096) return false;
    s_min_area = (uint16_t)area;
    return true;
}

unsigned mode_ctrl_get_min_area(void) { return s_min_area; }

bool mode_ctrl_set_border(unsigned border)
{
    if (border > 64) return false;
    s_border = (uint16_t)border;
    return true;
}

unsigned mode_ctrl_get_border(void) { return s_border; }

void mode_ctrl_set_live_resolution(cam_res_t resolution)
{
    if (!s_mode_lock && !mode_ctrl_init()) return;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return;
    s_live_resolution = resolution;
    xSemaphoreGive(s_mode_lock);
}

/* Keep the full bounded readout under ownership, so another transport cannot
 * start/rearm halfway through the per-record copies. No large stack snapshot. */
static bool raw_eof_trace_locked(bool readout, bool enabled)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool idle = s_current == STROBE_OFF && !live_track_running() &&
                !sync_capture_running() && !camera_udp_running() && !camera_server_running() &&
                !uvc_webcam_running() && !ota_server_uploading();
    bool ok = idle && (readout ? camera_print_raw_eof_trace() :
                                camera_set_raw_eof_trace(enabled));
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_set_raw_eof_trace(bool enabled)
{
    return raw_eof_trace_locked(false, enabled);
}

bool mode_ctrl_print_raw_eof_trace(void)
{
    return raw_eof_trace_locked(true, false);
}

bool mode_ctrl_set_tracking_pclk(uint32_t requested_mhz, uint32_t *actual_mhz)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool idle = !live_track_running() && !sync_capture_running() &&
                !camera_server_running() && !uvc_webcam_running();
    bool ok = idle &&
              camera_set_tracking_pclk(requested_mhz, actual_mhz);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_set_tracking_subsample(uint8_t factor)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool idle = !live_track_running() && !sync_capture_running() &&
                !camera_server_running() && !uvc_webcam_running();
    bool ok = idle && camera_set_tracking_subsample(factor);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_start_tcp_preview(cam_res_t resolution)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    /* Supersede delayed boot auto-start work before changing ownership. */
    ++s_generation;
    bool ok = stop_running_mode();
    if (ok) {
        strobe_gpio_set_mode(STROBE_OFF);
        s_current = STROBE_OFF;
        camera_server_set_raw_gray(true);
        ok = camera_server_start(resolution);
    }
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_start_sync_preview(uint32_t period_ms, cam_res_t resolution)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    /* Supersede delayed boot auto-start work before changing ownership. */
    ++s_generation;
    bool ok = stop_running_mode();
    if (ok) {
        strobe_gpio_set_mode(STROBE_FRAME_SYNC);
        ok = sync_capture_start(period_ms, resolution);
        s_current = ok ? STROBE_FRAME_SYNC : STROBE_OFF;
        if (!ok) strobe_gpio_set_mode(STROBE_OFF);
    }
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_run_deferred_eof(unsigned wait_us)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE) return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() &&
        !ota_server_uploading();
    /* Fence delayed boot-mode work. No stream/task consumer is started. */
    if (idle) ++s_generation;
    bool ok=idle && camera_run_deferred_eof(wait_us);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_cip_command(camera_cip_action_t action)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    bool ok = !ota_server_uploading() && camera_cip_command(action);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_run_deferred_content(unsigned wait_us)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE) return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() &&
        !ota_server_uploading();
    /* Fence delayed boot-mode work. No stream/task consumer is started. */
    if (idle) ++s_generation;
    bool ok=idle && camera_run_deferred_content(wait_us);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_set_startup_vsync_only(bool enabled)
{
    if (!s_mode_lock && !mode_ctrl_init()) return false;
    if (xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE) return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() &&
        !ota_server_uploading();
    if (idle) ++s_generation;
    bool ok=idle && camera_set_startup_vsync_only(enabled);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_get_startup_vsync_only(bool *enabled)
{
    if (!enabled || (!s_mode_lock && !mode_ctrl_init())) return false;
    if (xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE) return false;
    bool ok=camera_get_startup_vsync_only(enabled);
    xSemaphoreGive(s_mode_lock);
    return ok;
}

bool mode_ctrl_set_raw_preview_max(bool enabled)
{
    if(!s_mode_lock && !mode_ctrl_init())return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() && !ota_server_uploading();
    bool ok=false;
    if(idle)++s_generation;
    if(idle && camera_sensor_mutation_begin()){
        ok=sync_capture_set_raw_preview_max(enabled);camera_sensor_mutation_end();
    }
    xSemaphoreGive(s_mode_lock);return ok;
}
bool mode_ctrl_get_raw_preview_max(bool *enabled)
{
    if(!enabled || (!s_mode_lock && !mode_ctrl_init()))return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    *enabled=sync_capture_get_raw_preview_max();xSemaphoreGive(s_mode_lock);return true;
}

bool mode_ctrl_set_raw_preview_no_replace(bool enabled)
{
    if(!s_mode_lock && !mode_ctrl_init())return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() && !ota_server_uploading();
    bool ok=false;
    if(idle)++s_generation;
    if(idle && camera_sensor_mutation_begin()){
        ok=camera_udp_set_raw_preview_no_replace(enabled);camera_sensor_mutation_end();
    }
    xSemaphoreGive(s_mode_lock);return ok;
}
bool mode_ctrl_get_raw_preview_no_replace(bool *enabled)
{
    if(!enabled || (!s_mode_lock && !mode_ctrl_init()))return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    *enabled=camera_udp_get_raw_preview_no_replace();xSemaphoreGive(s_mode_lock);return true;
}

bool mode_ctrl_set_raw_preview_demand(bool enabled)
{
    if(!s_mode_lock && !mode_ctrl_init())return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() && !ota_server_uploading();
    bool ok=false;
    if(idle)++s_generation;
    if(idle && camera_sensor_mutation_begin()){
        ok=camera_udp_set_raw_preview_demand(enabled);camera_sensor_mutation_end();
    }
    xSemaphoreGive(s_mode_lock);return ok;
}
bool mode_ctrl_get_raw_preview_demand(bool *enabled)
{
    if(!enabled || (!s_mode_lock && !mode_ctrl_init()))return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    *enabled=camera_udp_get_raw_preview_demand();xSemaphoreGive(s_mode_lock);return true;
}

bool mode_ctrl_set_jpeg_mode(unsigned mode)
{
    if(mode != 0 && mode != 2 && mode != 3)return false;
    if(!s_mode_lock && !mode_ctrl_init())return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    bool idle=s_current==STROBE_OFF && !camera_running() && !live_track_running() &&
        !sync_capture_running() && !camera_udp_running() && !camera_server_running() && !uvc_webcam_running() && !ota_server_uploading();
    bool ok=false;
    if(idle)++s_generation;
    if(idle && camera_sensor_mutation_begin()){
        ok=camera_set_jpeg_mode_requested(mode);camera_sensor_mutation_end();
    }
    xSemaphoreGive(s_mode_lock);return ok;
}
bool mode_ctrl_get_jpeg_mode(unsigned *mode, uint64_t *generation, bool *ready)
{
    if(!mode || !generation || !ready || (!s_mode_lock && !mode_ctrl_init()))return false;
    if(xSemaphoreTake(s_mode_lock,portMAX_DELAY)!=pdTRUE)return false;
    bool ok=camera_get_jpeg_mode_snapshot(mode,generation,ready);
    xSemaphoreGive(s_mode_lock);return ok;
}
