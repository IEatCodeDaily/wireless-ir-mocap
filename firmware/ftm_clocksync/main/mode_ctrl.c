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
static uint8_t       s_threshold = 220;   /* default; matches CENTROID_CFG_DEFAULT */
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
    bool ok = !owner_active && centroid_detector_selftest();
    if (owner_active) {
        ESP_LOGE(TAG, "detector selftest requires camera mode OFF");
    }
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
                ? sync_capture_start_udp(cadence, resolution)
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
            /* Leave the initialized driver idle. Full esp_camera_deinit before
             * OTA proved less stable than quiescing its consumer tasks, and
             * the next mode can reuse/reconfigure the driver safely. */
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
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return false;
    ++s_generation;
    bool ok = apply_locked(mode, value);
    xSemaphoreGive(s_mode_lock);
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

void mode_ctrl_set_live_resolution(cam_res_t resolution)
{
    if (!s_mode_lock && !mode_ctrl_init()) return;
    if (xSemaphoreTake(s_mode_lock, portMAX_DELAY) != pdTRUE) return;
    s_live_resolution = resolution;
    xSemaphoreGive(s_mode_lock);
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
