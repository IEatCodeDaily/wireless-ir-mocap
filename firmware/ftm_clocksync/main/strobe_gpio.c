/*
 * strobe_gpio.c -- see strobe_gpio.h.
 *
 * Owns one GPIO exclusively. The three modes share the pin:
 *   Camera capture modes    : the grab path calls strobe_gpio_fire() -> a short
 *                             high pulse of s_width_us via busy-wait.
 *   1HZ                     : an internal task toggles the pin once per
 *                             predicted global second (master = own clock,
 *                             initiator = affine-mapped), 50 ms half-period.
 *   OFF                     : pin held low.
 *
 * Switching mode tears down the previous mode's task (if any) so there is never
 * contention on the pin.
 */
#include "strobe_gpio.h"

#include "driver/gpio.h"
#include "task_cores.h"
#include "esp_log.h"
#include "esp_timer.h"
#include <math.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "clock_model.h"
#include "wifi_setup.h"

static const char *TAG = "strobe_gpio";

#define PULSE_HALF_PERIOD_US 50000   /* 50 ms high, 50 ms low for the 1 Hz mode */

static int           s_gpio = -1;
static strobe_mode_t s_mode = STROBE_OFF;
static uint32_t      s_width_us = 10;
static TaskHandle_t  s_hz_task = NULL;
static volatile bool s_hz_running = false;

/* ---- us <-> ps helpers for the 1 Hz model-mapped edge ---- */
static inline uint64_t us_to_ps(uint64_t us) { return us * 1000000ULL; }
static inline uint64_t ps_to_us(uint64_t ps) { return ps / 1000000ULL; }

static void configure_pin(int gpio_num)
{
    gpio_reset_pin(gpio_num);
    gpio_set_direction(gpio_num, GPIO_MODE_OUTPUT);
    gpio_set_level(gpio_num, 0);
}

/* ---- 1 Hz task: master pulses on own clock, initiator on the mapped second ---- */
static void hz_task(void *arg)
{
    ESP_LOGI(TAG, "1HZ task started (role follows live election)");
    bool warned_invalid = false;
    while (s_hz_running) {
        bool is_master = wifi_is_master();
        uint64_t next_local_us;
        if (is_master) {
            uint64_t now_us = esp_timer_get_time();
            next_local_us = (now_us / 1000000ULL + 1ULL) * 1000000ULL;
        } else {
            clock_model_t m = clock_model_get();
            if (!m.valid) {
                if (!warned_invalid) {
                    ESP_LOGW(TAG, "model not valid yet; 1HZ pulse deferred");
                    warned_invalid = true;
                }
                vTaskDelay(pdMS_TO_TICKS(200));
                continue;
            }
            warned_invalid = false;
            uint64_t now_us = esp_timer_get_time();
            uint64_t now_hub_ps = clock_model_to_hub(us_to_ps(now_us));
            double now_hub_s = (double)now_hub_ps / 1e12;
            double next_hub_s = floor(now_hub_s) + 1.0;
            uint64_t next_hub_ps = (uint64_t)(next_hub_s * 1e12);
            next_local_us = ps_to_us(clock_model_to_node(next_hub_ps));
        }

        int64_t wait_us = (int64_t)next_local_us - esp_timer_get_time();
        if (wait_us <= 0 || wait_us > 2000000) {
            vTaskDelay(pdMS_TO_TICKS(50));
            continue;
        }
        if (wait_us > 3000) {
            vTaskDelay(pdMS_TO_TICKS((wait_us - 2000) / 1000));
        }
        while ((int64_t)next_local_us - esp_timer_get_time() > 0) {
            /* spin */
        }
        gpio_set_level(s_gpio, 1);
        vTaskDelay(PULSE_HALF_PERIOD_US / portTICK_PERIOD_MS);
        gpio_set_level(s_gpio, 0);
    }
    s_hz_task = NULL;
    vTaskDelete(NULL);
}

static void start_hz(void)
{
    s_hz_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(hz_task, "strobe_hz", 4096,
                                            NULL, 1, &s_hz_task,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create 1HZ task");
        s_hz_running = false;
    }
}

static void stop_hz(void)
{
    s_hz_running = false;
    /* The task will exit on its next loop check. Give it a moment. */
    for (int i = 0; i < 10 && s_hz_task; i++) {
        vTaskDelay(pdMS_TO_TICKS(60));
    }
}

/* ---- public API ---- */

void strobe_gpio_init(int gpio_num)
{
    s_gpio = gpio_num;
    if (gpio_num < 0) {
        ESP_LOGI(TAG, "disabled (gpio<0)");
        return;
    }
    configure_pin(gpio_num);
    ESP_LOGI(TAG, "init on GPIO%d, width=%luus", gpio_num, (unsigned long)s_width_us);
}

strobe_mode_t strobe_gpio_get_mode(void) { return s_mode; }

strobe_mode_t strobe_gpio_set_mode(strobe_mode_t mode)
{
    strobe_mode_t prev = s_mode;
    if (mode == s_mode) return prev;

    /* Tear down the previous mode. Only 1HZ has its own task; camera capture
     * modes are driven externally by strobe_gpio_fire() calls. */
    if (s_mode == STROBE_1HZ) {
        stop_hz();
    }
    /* Ensure the pin is low before entering the new mode. */
    if (s_gpio >= 0) gpio_set_level(s_gpio, 0);

    s_mode = mode;
    if (mode == STROBE_1HZ) {
        start_hz();
    }
    ESP_LOGI(TAG, "mode: %s -> %s", strobe_gpio_mode_name(prev),
             strobe_gpio_mode_name(mode));
    return prev;
}

void strobe_gpio_fire(void)
{
    if (s_gpio < 0) return;
    /* Every camera capture is observable, including UVC and direct TCP
     * preview. In 1HZ the periodic task exclusively owns the pin. */
    if (s_mode == STROBE_1HZ) return;

    gpio_set_level(s_gpio, 1);
    uint64_t end = esp_timer_get_time() + s_width_us;
    while (esp_timer_get_time() < end) {
        /* spin */
    }
    gpio_set_level(s_gpio, 0);
}

void strobe_gpio_set_width_us(uint32_t us)
{
    if (us < 1) us = 1;
    if (us > 100) {
        ESP_LOGW(TAG, "capture pulse capped at 100 us; use identify for visible flashes");
        us = 100;
    }
    s_width_us = us;
    ESP_LOGI(TAG, "width = %lu us", (unsigned long)us);
}

uint32_t strobe_gpio_get_width_us(void) { return s_width_us; }

bool strobe_gpio_identify(void)
{
    if (s_gpio < 0) return false;
    strobe_mode_t previous = strobe_gpio_set_mode(STROBE_OFF);
    for (int i = 0; i < 4; i++) {
        gpio_set_level(s_gpio, 1);
        vTaskDelay(pdMS_TO_TICKS(120));
        gpio_set_level(s_gpio, 0);
        vTaskDelay(pdMS_TO_TICKS(120));
    }
    strobe_gpio_set_mode(previous);
    return true;
}

const char *strobe_gpio_mode_name(strobe_mode_t mode)
{
    switch (mode) {
        case STROBE_LIVE_TRACK:  return "LIVE_TRACK";
        case STROBE_1HZ:         return "1HZ";
        case STROBE_FRAME_SYNC:  return "FRAME_SYNC";
        case STROBE_UVC:         return "UVC";
        case STROBE_OFF:
        default:                 return "OFF";
    }
}
