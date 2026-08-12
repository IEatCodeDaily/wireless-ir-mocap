/*
 * camera_frex_sync.c -- see camera_frex_sync.h.
 *
 * Uses the esp32-camera sensor_t::set_reg() API to write OV5640 FREX registers
 * over SCCB (I2C). The sensor handle is obtained from esp_camera_sensor_get().
 */
#include "camera_frex_sync.h"

#include "esp_camera.h"
#include "esp_log.h"
#include "sensor.h"

static const char *TAG = "frex_sync";
static bool s_enabled = false;

/* OV5640 FREX register addresses (from datasheet + Linux kernel). */
#define REG_PAD_OE01        0x3017
#define REG_PAD_OE02        0x3018
#define REG_FREX_EXP_HH     0x3B01   /* exposure [23:16] */
#define REG_FREX_SHUT_H     0x3B02   /* shutter delay [12:8] */
#define REG_FREX_SHUT_L     0x3B03   /* shutter delay [7:0] */
#define REG_FREX_EXP_H      0x3B04   /* exposure [15:8] */
#define REG_FREX_EXP_L      0x3B05   /* exposure [7:0] */
#define REG_FREX_MODE       0x3B07   /* 0x00=mode0, 0x01=mode1(Mode2 I2C trig) */
#define REG_FREX_REQUEST    0x3B08   /* bit[0]=software FREX trigger */

/* Helper: write a full 8-bit register value via the sensor's set_reg API. */
static bool write_sensor_reg(uint16_t reg, uint8_t value)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s || !s->set_reg) {
        ESP_LOGE(TAG, "no sensor handle");
        return false;
    }
    int ret = s->set_reg(s, reg, 0xFF, value);
    if (ret < 0) {
        ESP_LOGE(TAG, "set_reg(0x%04X, 0x%02X) failed: %d", reg, value, ret);
        return false;
    }
    return true;
}

bool frex_sync_enable(uint16_t exposure_lines)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) {
        ESP_LOGE(TAG, "camera not initialised");
        return false;
    }

    /* 1. Pad output enable: FREX is already input by default in DVP mode
     *    (0x3017 bit7=0). Confirm/force it. Also keep DVP outputs enabled. */
    if (!write_sensor_reg(REG_PAD_OE01, 0x7F)) return false;  /* FREX=input */
    if (!write_sensor_reg(REG_PAD_OE02, 0xFC)) return false;  /* D[5:0] out */

    /* 2. Shutter delay = 0 (trigger -> exposure start immediately). */
    if (!write_sensor_reg(REG_FREX_SHUT_H, 0x00)) return false;
    if (!write_sensor_reg(REG_FREX_SHUT_L, 0x00)) return false;

    /* 3. Exposure time in Tline (row periods). If 0, leave auto-exposure on. */
    if (exposure_lines > 0) {
        uint32_t exp = exposure_lines;
        if (!write_sensor_reg(REG_FREX_EXP_HH, (exp >> 16) & 0xFF)) return false;
        if (!write_sensor_reg(REG_FREX_EXP_H,  (exp >> 8)  & 0xFF)) return false;
        if (!write_sensor_reg(REG_FREX_EXP_L,   exp        & 0xFF)) return false;
        ESP_LOGI(TAG, "FREX exposure = %u Tlines", exposure_lines);
    }

    /* 4. FREX strobe mode = Mode 2 (I2C software trigger via 0x3B08). */
    if (!write_sensor_reg(REG_FREX_MODE, 0x01)) return false;

    /* 5. Clear any pending FREX request. */
    if (!write_sensor_reg(REG_FREX_REQUEST, 0x00)) return false;

    s_enabled = true;
    ESP_LOGI(TAG, "FREX Mode 2 enabled (software I2C trigger, no external pin)");
    return true;
}

void frex_sync_trigger(void)
{
    if (!s_enabled) return;
    /* Write bit[0]=1 to register 0x3B08 to trigger one frame exposure.
     * The OV5640 starts integration immediately on this I2C write.
     * The SCCB write takes ~50-100 us; this is deterministic and all nodes
     * experience the same latency, so cross-node alignment is preserved. */
    write_sensor_reg(REG_FREX_REQUEST, 0x01);
}

void frex_sync_disable(void)
{
    if (!s_enabled) return;
    /* Restore: FREX mode 0 (autonomous), clear request. */
    write_sensor_reg(REG_FREX_MODE, 0x00);
    write_sensor_reg(REG_FREX_REQUEST, 0x00);
    s_enabled = false;
    ESP_LOGI(TAG, "FREX disabled (back to autonomous streaming)");
}
