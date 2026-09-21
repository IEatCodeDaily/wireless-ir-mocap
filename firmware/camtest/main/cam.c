/* cam.c -- sensor detection and knobs. See cam.h for the contract. */

#include "cam.h"

#include <string.h>

#include "esp_camera.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "cam";

/* Serialises esp_camera_* access.
 *
 * fb_get_cb runs on the UVC task while `cam res` runs on the console task, so
 * without this, esp_camera_deinit() frees the DMA buffers and driver state out
 * from under an in-flight esp_camera_fb_get(). Observed effect: the whole USB
 * device drops off the bus mid-command (the host sees ClearCommError), taking
 * the console down with it - it looks like "720p is broken" but any
 * resolution change while streaming does it.
 *
 * ponytail: one global mutex - the camera is a single device, so there is
 * nothing finer to split it into. */
static SemaphoreHandle_t s_lock;

static void lock_init_once(void)
{
    if (!s_lock) s_lock = xSemaphoreCreateMutex();
}

static bool cam_lock(uint32_t ms)
{
    lock_init_once();
    return s_lock && xSemaphoreTake(s_lock, pdMS_TO_TICKS(ms)) == pdTRUE;
}

static void cam_unlock(void)
{
    if (s_lock) xSemaphoreGive(s_lock);
}

/* XCLK. 20 MHz is the OV2640's comfortable default; its own JPEG encoder keeps
 * up at VGA without overclocking the DVP. */
#define XCLK_HZ (20 * 1000 * 1000)

/* Pin presets, tried in order. -1 = not connected (software reset / no PWDN).
 * Copied from the tracker's table so a board that works there works here. */
static const cam_pins_t PRESETS[] = {
    { "S3-EYE/Freenove", -1, -1, 15,  4,  5,
      16, 17, 18, 12, 10,  8,  9, 11,  6,  7, 13 },
    { "XIAO Sense",      -1, -1, 10, 40, 39,
      48, 11, 12, 14, 16, 18, 17, 15, 38, 47, 13 },
    { "LilyGO T-Camera S3", -1, 39, 38,  5,  4,
       9, 10, 11, 13, 21, 48, 47, 14,  8, 18, 12 },
    { "ESP32-S3-CAM",    -1, -1, 15,  4,  5,
      11,  9,  8, 10, 12, 18, 17, 16,  6,  7, 13 },
};

static int  s_preset = -1;      /* index into PRESETS, -1 until detected */
static bool s_running;
static cam_counters_t s_counters;

size_t cam_pins_count(void) { return sizeof(PRESETS) / sizeof(PRESETS[0]); }

const cam_pins_t *cam_pins_at(size_t index)
{
    return index < cam_pins_count() ? &PRESETS[index] : NULL;
}

int cam_detected_preset(void) { return s_preset; }

static framesize_t framesize_for(uint16_t width)
{
    switch (width) {
    case 320:  return FRAMESIZE_QVGA;
    case 640:  return FRAMESIZE_VGA;
    case 800:  return FRAMESIZE_SVGA;
    case 1280: return FRAMESIZE_HD;
    case 1600: return FRAMESIZE_UXGA;
    default:   return FRAMESIZE_VGA;
    }
}

static camera_config_t config_for(const cam_pins_t *p, uint16_t width,
                                  int jpeg_quality)
{
    camera_config_t cfg = {
        .pin_pwdn = p->pwdn, .pin_reset = p->reset, .pin_xclk = p->xclk,
        .pin_sccb_sda = p->sda, .pin_sccb_scl = p->scl,
        .pin_d7 = p->d7, .pin_d6 = p->d6, .pin_d5 = p->d5, .pin_d4 = p->d4,
        .pin_d3 = p->d3, .pin_d2 = p->d2, .pin_d1 = p->d1, .pin_d0 = p->d0,
        .pin_vsync = p->vsync, .pin_href = p->href, .pin_pclk = p->pclk,
        .xclk_freq_hz = XCLK_HZ,
        .ledc_timer = LEDC_TIMER_0, .ledc_channel = LEDC_CHANNEL_0,
        .pixel_format = PIXFORMAT_JPEG,
        .frame_size = framesize_for(width),
        .jpeg_quality = jpeg_quality,
        /* Two buffers so a slow USB transfer cannot stall the sensor, and
         * GRAB_LATEST so the host always sees the newest frame rather than
         * draining a backlog after a hiccup. */
        .fb_count = 2,
        .fb_location = CAMERA_FB_IN_PSRAM,
        .grab_mode = CAMERA_GRAB_LATEST,
    };
    return cfg;
}

esp_err_t cam_detect_and_start(uint16_t width, uint16_t height,
                               int jpeg_quality)
{
    (void)height; /* framesize carries both; width selects it */
    if (s_running) camtest_stop();

    for (size_t i = 0; i < cam_pins_count(); i++) {
        const cam_pins_t *p = &PRESETS[i];
        ESP_LOGI(TAG, "trying preset %u (%s)...", (unsigned)i, p->name);
        /* Let the log line flush: SCCB probing a wrong pinout can stall long
         * enough that the message is otherwise lost with the watchdog. */
        vTaskDelay(pdMS_TO_TICKS(50));

        camera_config_t cfg = config_for(p, width, jpeg_quality);
        if (esp_camera_init(&cfg) != ESP_OK) {
            ESP_LOGI(TAG, "preset %u (%s): no sensor", (unsigned)i, p->name);
            continue;
        }

        s_preset = (int)i;
        s_running = true;
        memset(&s_counters, 0, sizeof(s_counters));

        sensor_t *s = esp_camera_sensor_get();
        camera_sensor_info_t *info = s ? esp_camera_sensor_get_info(&s->id) : NULL;
        ESP_LOGI(TAG, "DETECTED sensor=%s pid=0x%02x on preset %u (%s)",
                 info ? info->name : "?", s ? s->id.PID : 0,
                 (unsigned)i, p->name);
        return ESP_OK;
    }

    ESP_LOGW(TAG, "no camera detected on any of %u presets",
             (unsigned)cam_pins_count());
    return ESP_ERR_NOT_FOUND;
}

esp_err_t cam_restart(uint16_t width, uint16_t height, int jpeg_quality)
{
    (void)height;
    if (s_preset < 0) return cam_detect_and_start(width, height, jpeg_quality);

    /* Generous timeout: a frame in flight has to finish first. Failing is
     * better than tearing the driver down under the UVC task. */
    if (!cam_lock(3000)) {
        ESP_LOGE(TAG, "restart: camera busy");
        return ESP_ERR_TIMEOUT;
    }

    if (s_running) {
        esp_camera_deinit();
        s_running = false;
    }
    camera_config_t cfg = config_for(&PRESETS[s_preset], width, jpeg_quality);
    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "restart failed: %s", esp_err_to_name(err));
        cam_unlock();
        return err;
    }
    s_running = true;
    cam_unlock();
    return ESP_OK;
}

esp_err_t camtest_frame_get(camera_fb_t **out)
{
    if (!out) return ESP_ERR_INVALID_ARG;
    *out = NULL;
    /* Short timeout: the streaming path must not stall behind a reconfigure,
     * it should just drop this frame and try the next one. */
    if (!cam_lock(200)) return ESP_ERR_TIMEOUT;
    if (!s_running) {
        cam_unlock();
        return ESP_ERR_INVALID_STATE;
    }
    *out = esp_camera_fb_get();
    if (!*out) {
        cam_unlock();
        return ESP_FAIL;
    }
    /* Lock stays held until camtest_frame_return: the buffer belongs to the
     * driver, so a reconfigure in between would free it while in use. */
    return ESP_OK;
}

void camtest_frame_return(camera_fb_t *fb)
{
    if (fb) esp_camera_fb_return(fb);
    cam_unlock();
}

void camtest_stop(void)
{
    if (!s_running) return;
    esp_camera_deinit();
    s_running = false;
}

bool cam_running(void) { return s_running; }

esp_err_t cam_settings(cam_settings_t *out)
{
    if (!out) return ESP_ERR_INVALID_ARG;
    memset(out, 0, sizeof(*out));
    out->running = s_running;
    out->xclk_hz = XCLK_HZ;
    out->preset = s_preset >= 0 ? PRESETS[s_preset].name : "none";
    if (!s_running) return ESP_ERR_INVALID_STATE;

    sensor_t *s = esp_camera_sensor_get();
    if (!s) return ESP_FAIL;

    camera_sensor_info_t *info = esp_camera_sensor_get_info(&s->id);
    out->sensor = info ? info->name : "?";
    out->pid = s->id.PID;

    /* Read the STATUS struct, not a cached request: the driver clamps silently
     * and a clamped knob is indistinguishable from a dead sensor unless the
     * readback is real. */
    out->quality  = s->status.quality;
    out->aec      = s->status.aec;
    out->agc      = s->status.agc;
    out->awb      = s->status.awb;
    out->exposure = s->status.aec ? -1 : s->status.aec_value;
    out->gain     = s->status.agc ? -1 : s->status.agc_gain;
    out->wb       = s->status.awb ? -1 : s->status.wb_mode;

    framesize_t fs = s->status.framesize;
    if (fs < FRAMESIZE_INVALID) {
        out->width  = resolution[fs].width;
        out->height = resolution[fs].height;
    }
    return ESP_OK;
}

/* Knobs. Range checks are explicit so an out-of-range value is an error the
 * operator sees, not a clamp they have to discover from the image. */

esp_err_t cam_set_quality(int quality)
{
    if (quality < 0 || quality > 63) return ESP_ERR_INVALID_ARG;
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return ESP_ERR_INVALID_STATE;
    return s->set_quality(s, quality) == 0 ? ESP_OK : ESP_FAIL;
}

esp_err_t cam_set_exposure(int rows)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return ESP_ERR_INVALID_STATE;
    if (rows < 0) {
        return s->set_exposure_ctrl(s, 1) == 0 ? ESP_OK : ESP_FAIL;
    }
    if (rows > 0xffff) return ESP_ERR_INVALID_ARG;
    /* AEC must be off first or it overwrites the manual value on the next
     * frame, which reads as "exposure does nothing". */
    if (s->set_exposure_ctrl(s, 0) != 0) return ESP_FAIL;
    return s->set_aec_value(s, rows) == 0 ? ESP_OK : ESP_FAIL;
}

esp_err_t cam_set_gain(int gain)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return ESP_ERR_INVALID_STATE;
    if (gain < 0) {
        return s->set_gain_ctrl(s, 1) == 0 ? ESP_OK : ESP_FAIL;
    }
    if (gain > 30) return ESP_ERR_INVALID_ARG;
    if (s->set_gain_ctrl(s, 0) != 0) return ESP_FAIL;
    return s->set_agc_gain(s, gain) == 0 ? ESP_OK : ESP_FAIL;
}

esp_err_t cam_set_wb(int mode)
{
    sensor_t *s = esp_camera_sensor_get();
    if (!s) return ESP_ERR_INVALID_STATE;
    if (mode < 0) {
        return s->set_whitebal(s, 1) == 0 ? ESP_OK : ESP_FAIL;
    }
    if (mode > 4) return ESP_ERR_INVALID_ARG;
    if (s->set_whitebal(s, 0) != 0) return ESP_FAIL;
    return s->set_wb_mode(s, mode) == 0 ? ESP_OK : ESP_FAIL;
}

esp_err_t camtest_grab(void (*fn)(const uint8_t *jpeg, size_t len, void *ctx),
                       void *ctx)
{
    if (!s_running || !fn) return ESP_ERR_INVALID_STATE;

    /* Drop one frame first: after a settings change the sensor still has a
     * frame in flight captured under the OLD settings, and handing that back
     * makes a working knob look broken. */
    camera_fb_t *stale = NULL;
    if (camtest_frame_get(&stale) == ESP_OK) camtest_frame_return(stale);

    camera_fb_t *fb = NULL;
    esp_err_t err = camtest_frame_get(&fb);
    if (err != ESP_OK || !fb) {
        cam_count_grab_failure();
        return err == ESP_OK ? ESP_FAIL : err;
    }
    fn(fb->buf, fb->len, ctx);
    cam_count_frame(fb->len);
    camtest_frame_return(fb);
    return ESP_OK;
}

void cam_counters(cam_counters_t *out) { if (out) *out = s_counters; }

void cam_count_frame(size_t bytes)
{
    s_counters.frames++;
    s_counters.bytes += bytes;
    s_counters.last_bytes = (uint32_t)bytes;
}

void cam_count_grab_failure(void) { s_counters.grab_failures++; }
