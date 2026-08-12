/*
 * usb_detect.h -- detect if the USB OTG port is connected to a host.
 *
 * The ESP32-S3's USB Serial/JTAG peripheral (GPIO 19/20, the "USB OTG" port)
 * has a register bit USB_SERIAL_JTAG_USB_BUS_RESET_INT_RAW that fires when a
 * USB host enumerates the device. Checking this bit after a short boot delay
 * tells us if the OTG cable is plugged into a PC.
 *
 * On boards with dual USB-C (UART via CH343 + native USB OTG), this lets the
 * firmware auto-detect: "is the OTG port plugged?" → auto-start frame_sync
 * without needing a manual UART command.
 */
#ifndef USB_DETECT_H
#define USB_DETECT_H

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Returns true if the USB OTG port has been enumerated by a host (i.e. the
 * cable is plugged in and a PC is present). Call after a ~3s delay post-boot
 * to allow time for enumeration. */
bool usb_otg_is_connected(void);

#ifdef __cplusplus
}
#endif
#endif /* USB_DETECT_H */
