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

/* Start the UVC webcam: init TinyUSB + register camera callbacks.
 * Call once when entering UVC mode. The camera is NOT started until the
 * host (OpenCV) opens the webcam device. Returns true on success. */
bool uvc_webcam_start(void);

/* Whether the UVC webcam is active. */
bool uvc_webcam_running(void);

/* Stop the UVC webcam (releases the USB device + camera). */
void uvc_webcam_stop(void);

#ifdef __cplusplus
}
#endif
#endif /* UVC_WEBCAM_H */
