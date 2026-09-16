/*
 * app_main.c -- FTM-assisted clock synchronisation + 3-mode capture pipeline.
 *
 * ONE firmware image for every board. Role (FTM master vs initiator) is runtime
 * via lowest-live-node-id election. Operating mode (LIVE_TRACK / 1HZ / FRAME_SYNC) is
 * runtime via the `mode` command, which may propagate over the Wi-Fi LAN.
 *
 * Init order:
 *   1. clock_model_init   (pure, no deps)
 *   2. wifi_start         (NVS, netif, Wi-Fi up; APSTA if master)
 *   3. ftm_sync_init      (FTM event handler)
 *   4. lan_coord_start    (versioned UDP election + FTM announce)
 *   5. lan_cmd_init       (mode-propagation receive path)
 *   6. telemetry_init     (serial header + optional UDP socket)
 *   7. strobe_gpio_init   (the single GPIO; default mode OFF)
 *   8. centroid_packet_init (UDP socket for IRP1 packets)
 *   9. console_cmd_start  (REPL)
 *  10. cmd_server_start   (TCP console mirror)
 *  11. ftm_sync_loop      (master or initiator; never returns)
 */
#include "esp_idf_version.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "centroid_packet.h"
#include "clock_model.h"
#include "cmd_server.h"
#include "console_cmd.h"
#include "discovery_beacon.h"
#include "ftm_sync.h"
#include "lan_cmd.h"
#include "lan_coord.h"
#include "mode_ctrl.h"
#include "camera_capture.h"
#include "node_config.h"
#include "ota_server.h"
#include "strobe_gpio.h"
#include "sync_capture.h"
#include "task_cores.h"
#include "live_track.h"
#include "recovery.h"
#include "telemetry.h"
#include "usb_detect.h"
#include "wifi_setup.h"
#include "network_services.h"

static const char *TAG = "main";

void app_main(void)
{
    ESP_LOGI(TAG, "ftm_clocksync starting (ESP-IDF %d.%d.%d, target %s)",
             ESP_IDF_VERSION_MAJOR, ESP_IDF_VERSION_MINOR, ESP_IDF_VERSION_PATCH,
             CONFIG_IDF_TARGET);

    /* Publish the static camera lifetime mutex before any command task. */
    if (!camera_sensor_lifetime_init()) {
        ESP_LOGE(TAG, "camera lifetime initialization failed; camera access disabled");
    }
    clock_model_init(CONFIG_FTMCS_FTM_SLIDING_WINDOW);
    if (!mode_ctrl_init()) {
        ESP_LOGE(TAG, "mode-control initialization failed");
    }

    /* Console BEFORE Wi-Fi: wifi_start() blocks up to 30 s waiting for STA
     * association, and a node that can't reach the AP must still be commandable
     * (e.g. `wifi <ssid> <pass>`, `mode uvc`). The UART driver + VFS live
     * entirely in console_cmd, and command handlers only touch subsystem state
     * at invocation time. Identity queries explicitly fail until NVS loading
     * succeeds; early console availability must not advertise a default ID. */
    console_cmd_start();
    recovery_init();

    bool wifi_ok = wifi_start();
    if (!wifi_ok) {
        if (wifi_startup_ready()) {
            ESP_LOGW(TAG, "AP association timed out; offline camera/UART available, reconnect continues");
        } else {
            ESP_LOGE(TAG, "Network initialization failed; console recovery available, restart required");
        }
    }

    if (!node_config_identity_ready()) {
        ESP_LOGE(TAG, "identity unavailable; console recovery only, restart after repair");
        while (1) { vTaskDelay(pdMS_TO_TICKS(10000)); }
    }

    if (!wifi_startup_ready()) {
        ESP_LOGE(TAG, "network initialization incomplete (stack_ready=%d); console recovery only, restart required",
                 wifi_network_stack_ready());
        while (1) { vTaskDelay(pdMS_TO_TICKS(10000)); }
    }

    uint8_t nid = node_config_get_id();
    const char *role = "NODE";
    ESP_LOGI(TAG, "role=%s node_id=%u (server-hosted responder)", role, nid);
    telemetry_init(nid, role);

    /* The single strobe GPIO (default OFF; switch via `mode`). */
    strobe_gpio_init(CONFIG_FTMCS_STROBE_GPIO);
    strobe_gpio_set_width_us(CONFIG_FTMCS_CAPTURE_TRIGGER_WIDTH_US);

    /* Centroid UDP packet socket (used by LIVE_TRACK mode). */
    centroid_packet_init(nid);

    /* Local startup never waits for DHCP. The main-task supervisor handles
     * first-IP service startup and retries independently of initial association. */
    network_services_poll();

    if (wifi_ok) {
        /* Auto-start logic (priority):
         *   1. boot_mode NVS (explicit user override — highest priority)
         *   2. USB OTG auto-detect → QVGA MJPEG UVC
         *   3. idle
         * This makes the USB-first Studio path self-enumerating after every
         * reboot. Synchronized UVC is selected explicitly by Studio after the
         * composite camera/CDC device is available. */
        uint8_t bm = node_config_get_boot_mode();
        strobe_mode_t auto_mode = STROBE_OFF;
        uint16_t auto_val = 0;
        const uint32_t auto_generation = mode_ctrl_generation();

        if (bm != 0xff) {
            /* Explicit boot_mode in NVS overrides everything. */
            switch (bm) {
                case 0: auto_mode = STROBE_OFF; break;
                case 1: auto_mode = STROBE_LIVE_TRACK; break;
                case 2: auto_mode = STROBE_FRAME_SYNC; auto_val = node_config_get_boot_value(); break;
                case 3: auto_mode = STROBE_1HZ; break;
            }
        } else {
            /* No explicit boot_mode: check if USB OTG is connected. */
            /* Give USB enumeration time to complete. */
            vTaskDelay(pdMS_TO_TICKS(3000));
            if (usb_otg_is_connected()) {
                ESP_LOGI(TAG, "USB OTG connected → auto-start QVGA MJPEG UVC");
                auto_mode = STROBE_UVC;
                auto_val = 320 | MODE_UVC_JPEG_FLAG;
            }
        }

        if (recovery_safe_boot()) auto_mode=STROBE_OFF;
        if (auto_mode != STROBE_OFF) {
            if (auto_mode != STROBE_UVC) {
                ESP_LOGI(TAG, "waiting for clock model before auto-start...");
                for (int i = 0; i < 60; i++) {   /* wait up to 60 s */
                    network_services_poll();
                    if (clock_model_get().valid) break;
                    vTaskDelay(pdMS_TO_TICKS(1000));
                }
            }
            if (mode_ctrl_generation() == auto_generation) {
                ESP_LOGI(TAG, "auto-starting %s (value=%u)",
                         strobe_gpio_mode_name(auto_mode), auto_val);
                mode_ctrl_apply(auto_mode, auto_val);
            } else {
                ESP_LOGI(TAG, "boot auto-start superseded by a runtime command");
            }
        }

    }
    /* Boot-mode selection above runs only once. A later IP event must not
     * replay it or replace a mode selected by an offline UART/USB command. */
    while (1) {
        network_services_poll();
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
}
