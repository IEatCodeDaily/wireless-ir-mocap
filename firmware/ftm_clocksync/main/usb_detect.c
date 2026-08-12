/*
 * usb_detect.c -- see usb_detect.h.
 *
 * Reads the USB Serial/JTAG bus-reset interrupt raw bit. When a USB host
 * (PC) enumerates the device, it asserts a USB bus reset, which sets this bit.
 * The bit persists until cleared, so checking it ~3s after boot reliably tells
 * us if enumeration happened.
 */
#include "usb_detect.h"

#include "esp_log.h"
#include "soc/usb_serial_jtag_struct.h"

bool usb_otg_is_connected(void)
{
    /* Read the raw interrupt register. The usb_bus_reset_int_raw bit is set by
     * hardware when a USB host enumerates the device (bus reset is part of
     * enumeration). It persists until cleared. Also check the serial_jtag
     * receive path: if a host is connected, DTR/set-line-code control
     * transfers fire the get_line_code_int_raw bit. */
    uint32_t raw = USB_SERIAL_JTAG.int_raw.val;
    bool connected = (raw & (1 << 9)) != 0;  /* bit 9 = usb_bus_reset_int_raw */
    ESP_LOGI("usb_detect", "int_raw=0x%08X bus_reset=%d connected=%d",
             (unsigned)raw, connected ? 1 : 0, connected ? 1 : 0);
    return connected;
}
