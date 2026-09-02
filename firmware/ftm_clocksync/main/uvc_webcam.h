/*
 * uvc_webcam.h -- present the OV5640 as a USB UVC webcam on the OTG port.
 *
 * When active, the PC sees a standard webcam that OpenCV's
 * cv2.VideoCapture() reads directly. No custom TCP protocol, no framing.
 *
 * Init sequence (handled internally by the usb_device_uvc component):
 *   1. Release USB Serial/JTAG, take over USB OTG PHY
 *   2. tusb_init() → device enumerates as UVC webcam
 *   3. When host opens the webcam → start_cb → camera starts in JPEG mode
 *   4. Host requests frames → fb_get_cb → esp_camera_fb_get()
 *   5. Host done → stop_cb → camera released
 */
#ifndef UVC_WEBCAM_H
#define UVC_WEBCAM_H

#include <stdbool.h>
#include <stdint.h>
#include "camera_capture.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Configure the sensor first, then enumerate the composite USB device. Keeping
 * the slow esp-camera reinitialization out of TinyUSB's COMMIT callback is
 * required for reliable DirectShow graph creation on Windows. */
bool uvc_webcam_start(cam_res_t resolution, bool jpeg);

/* Configure globally aligned exposure ticks for the next start. Zero keeps
 * the normal free-running maximum-throughput UVC path. */
void uvc_webcam_set_sync_fps(uint32_t fps);

/* Whether the UVC stack is initialized. */
bool uvc_webcam_running(void);

/* Print UVC negotiation/capture/transfer counters to the active console. */
void uvc_webcam_print_stats(void);

/* Full-frame JPEG CRCs are expensive PSRAM diagnostic passes. Collection is
 * off by default and can be armed explicitly while diagnosing corruption. */
void uvc_webcam_set_crc_diagnostics(bool enabled);
bool uvc_webcam_crc_diagnostics_enabled(void);

/* Stop UVC tasks, tear down TinyUSB, and release the USB PHY. */
void uvc_webcam_stop(void);

#ifdef __cplusplus
}
#endif
#endif /* UVC_WEBCAM_H */
