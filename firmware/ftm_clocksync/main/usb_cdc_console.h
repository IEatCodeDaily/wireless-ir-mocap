/*
 * usb_cdc_console.h -- command console over the CDC ACM interface of the
 * composite USB device (CDC + UVC) on the OTG port.
 *
 * Lets the node be driven from a single USB OTG cable: type commands in a
 * terminal on the CDC COM port while OpenCV reads UVC video from the same
 * device. Shares the same esp_console command registry as the UART REPL
 * (console_cmd.c) and the TCP server (cmd_server.c).
 */
#ifndef USB_CDC_CONSOLE_H
#define USB_CDC_CONSOLE_H

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Start the CDC console task. Call ONLY after uvc_webcam_start() (which runs
 * uvc_device_init -> tusb_init); the TinyUSB stack must be up for the CDC API.
 * Returns true if the task was created (already-running returns true too). */
bool usb_cdc_console_start(void);

/* Stop the CDC console task (the task self-deletes on its next loop check). */
void usb_cdc_console_stop(void);

/* Whether the CDC console task is running. */
bool usb_cdc_console_running(void);

#ifdef __cplusplus
}
#endif
#endif /* USB_CDC_CONSOLE_H */
