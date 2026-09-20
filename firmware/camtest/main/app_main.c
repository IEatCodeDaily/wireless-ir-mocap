/*
 * app_main.c -- camtest: a dumb USB webcam with knobs on the UART.
 *
 * Boot order matters. The sensor comes up BEFORE USB enumerates, because
 * esp_camera_init() from inside TinyUSB's COMMIT callback is slow enough that
 * Windows abandons the DirectShow graph and the webcam appears broken.
 */

#include <stdio.h>

#include "cam.h"
#include "cam_console.h"
#include "esp_console.h"
#include "esp_err.h"
#include "esp_log.h"
#include "nvs_flash.h"
#include "uvc.h"
#include "usb_cdc_console.h"

static const char *TAG = "camtest";

/* VGA at quality 12 is the useful default for judging a camera: big enough to
 * see focus and noise, small enough that the OV2640's encoder keeps up. */
#define BOOT_WIDTH   640
#define BOOT_HEIGHT  480
#define BOOT_QUALITY 12

static void console_start(void)
{
    esp_console_repl_t *repl = NULL;
    esp_console_repl_config_t repl_cfg = ESP_CONSOLE_REPL_CONFIG_DEFAULT();
    repl_cfg.prompt = "camtest>";
    repl_cfg.max_cmdline_length = 128;

    esp_console_dev_uart_config_t uart_cfg = ESP_CONSOLE_DEV_UART_CONFIG_DEFAULT();
    ESP_ERROR_CHECK(esp_console_new_repl_uart(&uart_cfg, &repl_cfg, &repl));
    ESP_ERROR_CHECK(esp_console_register_help_command());
    cam_console_register();
    ESP_ERROR_CHECK(esp_console_start_repl(repl));
}

void app_main(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    ESP_ERROR_CHECK(err);

    /* A failed sensor must not take the console down with it: an operator
     * with a miswired board needs `cam pins` to see what was probed, and that
     * is only reachable if the REPL still starts. */
    bool usb_up = false;
    if (cam_detect_and_start(BOOT_WIDTH, BOOT_HEIGHT, BOOT_QUALITY) != ESP_OK) {
        ESP_LOGE(TAG, "no camera detected - check wiring, `cam pins` lists "
                      "the pinouts that were probed");
    } else if (uvc_start() != ESP_OK) {
        ESP_LOGE(TAG, "UVC did not start; console still available");
    } else {
        usb_up = true;
    }

    /* Registers the `cam` command, so it must run before any console task. */
    console_start();

    /* CDC console on the same OTG cable as the video. Only after uvc_start(),
     * which brings TinyUSB up - the CDC API is unusable before that. Without
     * this the knobs are unreachable whenever the UART cable is detached. */
    if (usb_up && !usb_cdc_console_start()) {
        ESP_LOGW(TAG, "USB CDC console did not start; UART console still works");
    }
}
