/*
 * camera_frex_sync.c -- see camera_frex_sync.h.
 *
 * Uses the esp32-camera sensor_t::set_reg() API to write OV5640 FREX registers
 * over SCCB (I2C). The sensor handle is obtained from esp_camera_sensor_get().
 */
#include "camera_frex_sync.h"
#include "camera_capture.h"

#include "esp_camera.h"
#include "esp_log.h"
#include "esp_rom_sys.h"
#include "sensor.h"
#include "strobe_gpio.h"

static const char *TAG = "frex_sync";
static bool s_enabled = false;

/* OV5640 FREX register addresses (from datasheet + Linux kernel). */
#define REG_PAD_OE01        0x3017
#define REG_PAD_OE02        0x3018
#define REG_PAD_CTRL        0x3016
#define REG_ANALOG_CTRL     0x3709
#define REG_FREX_EXP_HH     0x3B01   /* exposure [23:16] */
#define REG_FREX_SHUT_H     0x3B02   /* shutter delay [12:8] */
#define REG_FREX_SHUT_L     0x3B03   /* shutter delay [7:0] */
#define REG_FREX_EXP_H      0x3B04   /* exposure [15:8] */
#define REG_FREX_EXP_L      0x3B05   /* exposure [7:0] */
#define REG_FREX_CTRL       0x3B06   /* frame delay [7:4], strobe width [3:0] */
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

static bool frex_sync_enable_ordinary_owned(uint16_t exposure_lines)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) {
        ESP_LOGE(TAG, "camera not initialised");
        return false;
    }

    /* FREX Mode 2 - starting an exposure by writing 0x3B08 over I2C - is an
     * OV5640 feature. The 0x3B00-0x3B08 block does not exist on other parts:
     * OV2640, for instance, has a bank-switched register map entirely, and its
     * frame-exposure mode is driven by the external FREX and EXPST_B PINS,
     * which no pin preset in camera_capture.c wires up.
     *
     * Writing this block to a different sensor would poke arbitrary registers
     * and report success, so synchronized mode would silently produce
     * free-running frames while claiming microsecond alignment. Refuse
     * instead, loudly. */
    if (s->id.PID != OV5640_PID) {
        ESP_LOGE(TAG,
                 "FREX sync requires OV5640 (PID 0x%04x); this sensor is "
                 "0x%04x. Synchronized capture is unavailable - use "
                 "free-running and align by capture_us.",
                 OV5640_PID, s->id.PID);
        return false;
    }

    /* OmniVision's Mode-2/I2C sequence makes FREX an output (it carries the
     * shutter-control signal). The previous 0x7f value forced it to an input,
     * which is Mode 1 wiring and caused alternating/lost software triggers. */
    if (!write_sensor_reg(REG_PAD_CTRL, 0x02)) return false;
    if (!write_sensor_reg(REG_PAD_OE01, 0xFF)) return false;  /* FREX=output */
    if (!write_sensor_reg(REG_PAD_OE02, 0xFC)) return false;  /* D[5:0] out */
    if (!write_sensor_reg(REG_ANALOG_CTRL, 0x10)) return false;

    /* 2. Shutter delay = 0 (trigger -> exposure start immediately). */
    if (!write_sensor_reg(REG_FREX_SHUT_H, 0x00)) return false;
    if (!write_sensor_reg(REG_FREX_SHUT_L, 0x00)) return false;

    /* 3. Exposure time in Tline (row periods). A fixed short exposure is
     * required for 60 Hz: the sensor default is 0x0400 (1024 lines), already
     * longer than a 16.667 ms cadence with our QVGA timing. */
    if (exposure_lines > 0) {
        uint32_t exp = exposure_lines;
        if (!write_sensor_reg(REG_FREX_EXP_HH, (exp >> 16) & 0xFF)) return false;
        if (!write_sensor_reg(REG_FREX_EXP_H,  (exp >> 8)  & 0xFF)) return false;
        if (!write_sensor_reg(REG_FREX_EXP_L,   exp        & 0xFF)) return false;
        ESP_LOGI(TAG, "FREX exposure = %u Tlines", exposure_lines);
    }

    /* No additional frame delay: begin exposure at this request. Keep the
     * documented four-line strobe width. */
    if (!write_sensor_reg(REG_FREX_CTRL, 0x04)) return false;

    /* 4. FREX Mode 2 (I2C request). OmniVision's application sequence is
     * 0x09, not 0x01: bit 3 enables the FREX function while bits[1:0]=1 select
     * strobe mode 1. */
    if (!write_sensor_reg(REG_FREX_MODE, 0x09)) return false;

    /* 5. Clear any pending FREX request. */
    if (!write_sensor_reg(REG_FREX_REQUEST, 0x00)) return false;

    s_enabled = true;
    ESP_LOGI(TAG, "FREX Mode 2 enabled (software I2C trigger, no external pin)");
    return true;
}

bool frex_sync_enable(uint16_t exposure_lines)
{
    if (!camera_sensor_mutation_begin()) { return false; }
    bool result = frex_sync_enable_ordinary_owned(exposure_lines);
    camera_sensor_mutation_end();
    return result;
}

static bool frex_sync_trigger_ordinary_owned(void)
{
    if (!s_enabled) return false;
    /* Installed modules keep 0x3B08[0] latched after the triggered frame has
     * completed. A repeated write of 1 has no edge and produces no exposure.
     * Clear the completed prior request immediately before asserting the next
     * one; never clear it immediately after assertion, which can cancel the
     * in-flight exposure. */
    if (!write_sensor_reg(REG_FREX_REQUEST, 0x00)) return false;
    esp_rom_delay_us(20);
    if (!write_sensor_reg(REG_FREX_REQUEST, 0x01)) return false;
    /* Logic-analyzer reference: pulse at the commanded exposure instant. */
    strobe_gpio_fire();
    return true;
}

bool frex_sync_trigger(void)
{
    if (!camera_sensor_mutation_begin()) { return false; }
    bool result = frex_sync_trigger_ordinary_owned();
    camera_sensor_mutation_end();
    return result;
}

bool frex_sync_active(void) { return s_enabled; }

static void frex_sync_disable_ordinary_owned(void)
{
    if (!s_enabled) return;
    /* Restore: FREX mode 0 (autonomous), clear request. */
    write_sensor_reg(REG_FREX_MODE, 0x00);
    write_sensor_reg(REG_FREX_REQUEST, 0x00);
    s_enabled = false;
    ESP_LOGI(TAG, "FREX disabled (back to autonomous streaming)");
}

void frex_sync_disable(void)
{
    if (!camera_sensor_mutation_begin()) { return; }
    frex_sync_disable_ordinary_owned();
    camera_sensor_mutation_end();
    
}
