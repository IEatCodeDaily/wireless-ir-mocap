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

#ifdef __cplusplus
extern "C" {
#endif

/* Start the composite USB device (CDC ACM + UVC) on the OTG port.
 * arm_camera=true (UVC mode): the UVC interface arms the OV5640 and streams
 *   JPEG frames when a host opens the webcam.
 * arm_camera=false (frame_sync mode): bring up the composite ONLY for the CDC
 *   serial channel (so the per-frame FS CSV can stream over CDC); the UVC
 *   interface stays enumerated but idle and never touches the camera, which
 *   sync_capture owns. Returns true on success. */
bool uvc_webcam_start(bool arm_camera);

/* Whether the UVC webcam is active. */
bool uvc_webcam_running(void);

/* Stop the UVC webcam (releases the USB device + camera). */
void uvc_webcam_stop(void);

#ifdef __cplusplus
}
#endif
#endif /* UVC_WEBCAM_H */
