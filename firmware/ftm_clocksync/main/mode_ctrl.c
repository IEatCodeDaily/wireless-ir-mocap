/*
 * mode_ctrl.c -- see mode_ctrl.h.
 *
 * The orchestrator. Knows how to tear down each mode and bring up another:
 *   LIVE_TRACK  : camera -> YUV422, start live_track task
 *   FRAME_SYNC  : camera -> JPEG,   start sync_capture scheduler
 *   1HZ         : camera off (or left idle), strobe_gpio 1HZ task drives the pin
 *   OFF         : stop everything, pin low
 */
#include "mode_ctrl.h"

#include "esp_log.h"

#include "camera_capture.h"
#include "camera_server.h"
#include "centroid_detector.h"
#include "live_track.h"
#include "strobe_gpio.h"
#include "sync_capture.h"
#include "uvc_webcam.h"
#include "usb_cdc_console.h"

static const char *TAG = "mode_ctrl";

static strobe_mode_t s_current = STROBE_OFF;
static uint8_t       s_threshold = 220;   /* default; matches CENTROID_CFG_DEFAULT */

static void stop_running_mode(void)
{
    /* Stop whichever task is currently active. These are all idempotent. */
    if (live_track_running())   live_track_stop();
    if (sync_capture_running()) sync_capture_stop();
    if (camera_server_running()) camera_server_stop();
    if (usb_cdc_console_running()) usb_cdc_console_stop();
    if (uvc_webcam_running())      uvc_webcam_stop();
}

bool mode_ctrl_apply(strobe_mode_t mode, uint16_t value)
{
    if (mode == s_current && mode != STROBE_LIVE_TRACK && mode != STROBE_FRAME_SYNC) {
        /* same non-parameterized mode; nothing to do */
        return true;
    }

    /* Tear down the previous mode's task. Camera format is reconfigured by the
     * new mode's start path, so we just stop tasks here. */
    stop_running_mode();

    strobe_gpio_set_mode(mode);

    switch (mode) {
        case STROBE_LIVE_TRACK: {
            uint32_t fps = value ? value : 30;
            centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
            cfg.threshold = s_threshold;
            if (!live_track_start(fps, CAM_RES_VGA, &cfg)) {
                ESP_LOGE(TAG, "LIVE_TRACK start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            break;
        }
        case STROBE_FRAME_SYNC: {
            uint32_t period = value ? value : CONFIG_FTMCS_SYNC_CAPTURE_DEFAULT_PERIOD_MS;
            if (!sync_capture_start(period, CAM_RES_VGA)) {
                ESP_LOGE(TAG, "FRAME_SYNC start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            /* Bring up the composite USB (CDC + idle UVC) on the OTG port so the
             * per-frame FS CSV streams to the host over CDC -- the one-cable
             * frame-sync path. arm_camera=false: the UVC interface stays idle
             * and never touches the camera (sync_capture owns it). */
            uvc_webcam_start(false);
            usb_cdc_console_start();
            break;
        }
        case STROBE_1HZ:
            /* Nothing to start besides the strobe task (already done above). */
            break;
        case STROBE_UVC:
            /* Composite USB on OTG: UVC webcam + CDC ACM serial console.
             * uvc_webcam_start() runs uvc_device_init() -> tusb_init(), which
             * brings up BOTH interfaces (the descriptor is composite). The CDC
             * console task then services commands over the same cable. */
            if (!uvc_webcam_start(true)) {
                ESP_LOGE(TAG, "UVC start failed");
                strobe_gpio_set_mode(STROBE_OFF);
                s_current = STROBE_OFF;
                return false;
            }
            usb_cdc_console_start();
            break;
        case STROBE_OFF:
        default:
            /* Optionally stop the camera to save power. Leave it running so a
             * quick mode switch back to LIVE_TRACK is fast. */
            break;
    }
    s_current = mode;
    ESP_LOGI(TAG, "applied mode %s (value=%u)",
             strobe_gpio_mode_name(mode), value);
    return true;
}

void mode_ctrl_set_threshold(uint8_t threshold)
{
    s_threshold = threshold;
    ESP_LOGI(TAG, "threshold = %u", threshold);
    /* If LIVE_TRACK is currently running, restart it so the new threshold takes
     * effect immediately. */
    if (s_current == STROBE_LIVE_TRACK && live_track_running()) {
        /* The live_track task reads s_cfg at start; restart picks up the change. */
        /* (We don't know the current fps here without extra state; restart at 30.) */
        live_track_stop();
        centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
        cfg.threshold = s_threshold;
        live_track_start(30, CAM_RES_VGA, &cfg);
    }
}

uint8_t mode_ctrl_get_threshold(void) { return s_threshold; }
