#include "ota_server.h"

#include <stdio.h>
#include <stdatomic.h>
#include <string.h>

#include "esp_app_format.h"
#include "esp_app_desc.h"
#include "esp_http_server.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "lan_coord.h"
#include "mode_ctrl.h"
#include "node_config.h"
#include "firmware_protocol.h"
#include "wifi_setup.h"
#include "task_cores.h"

static const char *TAG = "ota_server";
static httpd_handle_t s_server;
static atomic_bool s_uploading;

bool ota_server_uploading(void)
{
    return atomic_load_explicit(&s_uploading, memory_order_acquire);
}

static void build_id_hex(const esp_app_desc_t *desc, char out[17])
{
    static const char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < 8; i++) {
        out[i * 2] = hex[desc->app_elf_sha256[i] >> 4];
        out[i * 2 + 1] = hex[desc->app_elf_sha256[i] & 0x0f];
    }
    out[16] = '\0';
}

static void set_cors(httpd_req_t *req)
{
    /* Studio is currently served as a loopback web app. Keep the browser
     * origin exact (never '*') because the OTA token is credential-bearing. */
    httpd_resp_set_hdr(req, "Access-Control-Allow-Origin", "http://127.0.0.1:3001");
    httpd_resp_set_hdr(req, "Vary", "Origin");
    httpd_resp_set_hdr(req, "Access-Control-Allow-Headers", "Content-Type, X-OTA-Token");
    httpd_resp_set_hdr(req, "Access-Control-Allow-Methods", "GET, POST, OPTIONS");
}

static esp_err_t options_handler(httpd_req_t *req)
{
    set_cors(req);
    httpd_resp_set_status(req, "204 No Content");
    return httpd_resp_send(req, NULL, 0);
}

static bool token_valid(httpd_req_t *req)
{
    char supplied[sizeof(CONFIG_FTMCS_OTA_TOKEN) + 1] = {0};
    size_t len = httpd_req_get_hdr_value_len(req, "X-OTA-Token");
    if (len == 0 || len >= sizeof(supplied)) return false;
    if (httpd_req_get_hdr_value_str(req, "X-OTA-Token", supplied,
                                     sizeof(supplied)) != ESP_OK) return false;

    /* Constant-time comparison keeps the shared secret out of timing probes. */
    size_t expected_len = strlen(CONFIG_FTMCS_OTA_TOKEN);
    unsigned diff = (unsigned)(len ^ expected_len);
    for (size_t i = 0; i < sizeof(supplied) - 1; i++) {
        unsigned char a = i < len ? (unsigned char)supplied[i] : 0;
        unsigned char b = i < expected_len ? (unsigned char)CONFIG_FTMCS_OTA_TOKEN[i] : 0;
        diff |= (unsigned)(a ^ b);
    }
    return diff == 0;
}

static void restart_task(void *arg)
{
    (void)arg;
    vTaskDelay(pdMS_TO_TICKS(1500));
    esp_restart();
}

static esp_err_t health_handler(httpd_req_t *req)
{
    set_cors(req);
    const esp_partition_t *running = esp_ota_get_running_partition();
    const esp_app_desc_t *desc = esp_app_get_description();
    char build_id[17];
    build_id_hex(desc, build_id);
    char body[256];
    int n = snprintf(body, sizeof(body),
                     "{\"ok\":true,\"node_id\":%u,\"leader_id\":%u,"
                     "\"role\":\"%s\",\"fw_proto\":%u,\"partition\":\"%s\","
                     "\"build_id\":\"%s\"}",
                     node_config_get_id(), lan_coord_leader_id(),
                     wifi_is_master() ? "MASTER" : "INITIATOR",
                     FTMCS_FIRMWARE_PROTOCOL,
                     running ? running->label : "unknown", build_id);
    if (n <= 0 || n >= (int)sizeof(body)) {
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "health response failed");
    }
    httpd_resp_set_type(req, "application/json");
    httpd_resp_set_hdr(req, "Cache-Control", "no-store");
    return httpd_resp_send(req, body, n);
}

static esp_err_t ota_handler(httpd_req_t *req)
{
    set_cors(req);
    if (!token_valid(req)) {
        return httpd_resp_send_err(req, HTTPD_401_UNAUTHORIZED, "invalid OTA token");
    }
    if (ota_server_uploading()) {
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "OTA already in progress");
    }

    const esp_partition_t *target = esp_ota_get_next_update_partition(NULL);
    if (!target) {
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "no OTA partition (bootstrap partition table required)");
    }
    if (req->content_len <= 0 || (size_t)req->content_len > target->size) {
        return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST,
                                   "invalid firmware size");
    }

    atomic_store_explicit(&s_uploading, true, memory_order_release);
    if (!mode_ctrl_apply(STROBE_OFF, 0)) {
        atomic_store_explicit(&s_uploading, false, memory_order_release);
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "could not quiesce capture pipeline");
    }
    esp_ota_handle_t handle = 0;
    esp_err_t err = esp_ota_begin(target, req->content_len, &handle);
    if (err != ESP_OK) {
        atomic_store_explicit(&s_uploading, false, memory_order_release);
        ESP_LOGE(TAG, "esp_ota_begin failed: %s", esp_err_to_name(err));
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "could not begin OTA");
    }

    char buf[4096];
    int remaining = req->content_len;
    int received = 0;
    int64_t last_progress_us = esp_timer_get_time();
    int next_progress = 256 * 1024;
    while (remaining > 0) {
        int want = remaining < (int)sizeof(buf) ? remaining : (int)sizeof(buf);
        int n = httpd_req_recv(req, buf, want);
        if (n == HTTPD_SOCK_ERR_TIMEOUT) {
            if (esp_timer_get_time() - last_progress_us < 15000000) continue;
            ESP_LOGE(TAG, "OTA idle timeout after %d/%d bytes", received,
                     req->content_len);
            err = ESP_ERR_TIMEOUT;
            break;
        }
        if (n <= 0) {
            err = ESP_FAIL;
            break;
        }
        last_progress_us = esp_timer_get_time();
        if (received == 0 && (unsigned char)buf[0] != ESP_IMAGE_HEADER_MAGIC) {
            err = ESP_ERR_INVALID_ARG;
            break;
        }
        err = esp_ota_write(handle, buf, n);
        if (err != ESP_OK) break;
        received += n;
        remaining -= n;
        if (received >= next_progress || remaining == 0) {
            ESP_LOGI(TAG, "OTA progress %d/%d bytes", received,
                     req->content_len);
            next_progress += 256 * 1024;
        }
    }

    if (err == ESP_OK && remaining == 0) err = esp_ota_end(handle);
    else esp_ota_abort(handle);
    if (err != ESP_OK) {
        atomic_store_explicit(&s_uploading, false, memory_order_release);
        ESP_LOGE(TAG, "OTA failed after %d bytes: %s", received, esp_err_to_name(err));
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "firmware validation/write failed");
    }

    esp_app_desc_t target_desc;
    err = esp_ota_get_partition_description(target, &target_desc);
    if (err != ESP_OK) {
        atomic_store_explicit(&s_uploading, false, memory_order_release);
        ESP_LOGE(TAG, "could not read written app identity: %s", esp_err_to_name(err));
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "could not verify written firmware identity");
    }
    err = esp_ota_set_boot_partition(target);
    atomic_store_explicit(&s_uploading, false, memory_order_release);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "could not select verified OTA partition: %s",
                 esp_err_to_name(err));
        return httpd_resp_send_err(req, HTTPD_500_INTERNAL_SERVER_ERROR,
                                   "could not select verified firmware");
    }
    char build_id[17];
    build_id_hex(&target_desc, build_id);
    ESP_LOGI(TAG, "OTA accepted (%d bytes), booting %s build=%s",
             received, target->label, build_id);
    char response_body[128];
    int response_len = snprintf(response_body, sizeof(response_body),
                                "{\"ok\":true,\"message\":\"OTA accepted; node is restarting\","
                                "\"build_id\":\"%s\",\"partition\":\"%s\"}",
                                build_id, target->label);
    httpd_resp_set_type(req, "application/json");
    esp_err_t response = httpd_resp_send(req, response_body, response_len);
    xTaskCreatePinnedToCore(restart_task, "ota_restart", 2048, NULL, 5,
                            NULL, FTMCS_CONTROL_CORE);
    return response;
}

bool ota_server_start(void)
{
    if (s_server) return true;
    httpd_config_t config = HTTPD_DEFAULT_CONFIG();
    config.server_port = CONFIG_FTMCS_OTA_PORT;
    config.ctrl_port = CONFIG_FTMCS_OTA_PORT + 1;
    config.stack_size = 8192;
    config.recv_wait_timeout = 5;
    config.send_wait_timeout = 10;

    if (httpd_start(&s_server, &config) != ESP_OK) {
        ESP_LOGE(TAG, "failed to start OTA HTTP server");
        return false;
    }
    const httpd_uri_t options = {
        .uri = "/ota", .method = HTTP_OPTIONS, .handler = options_handler,
    };
    const httpd_uri_t upload = {
        .uri = "/ota", .method = HTTP_POST, .handler = ota_handler,
    };
    const httpd_uri_t health = {
        .uri = "/health", .method = HTTP_GET, .handler = health_handler,
    };
    if (httpd_register_uri_handler(s_server, &options) != ESP_OK ||
        httpd_register_uri_handler(s_server, &upload) != ESP_OK ||
        httpd_register_uri_handler(s_server, &health) != ESP_OK) {
        httpd_stop(s_server);
        s_server = NULL;
        return false;
    }
    ESP_LOGI(TAG, "authenticated OTA endpoint on http://<node>:%d/ota",
             CONFIG_FTMCS_OTA_PORT);
    return true;
}

static void mark_valid_task(void *arg)
{
    (void)arg;
    /* Cover the 3 s USB boot-mode delay and leave time for UVC/TCP services to
     * settle. A crash or watchdog reset before this point causes the bootloader
     * to roll back to the previous OTA slot. */
    vTaskDelay(pdMS_TO_TICKS(15000));
    const esp_partition_t *running = esp_ota_get_running_partition();
    esp_ota_img_states_t state;
    if (running && esp_ota_get_state_partition(running, &state) == ESP_OK &&
        state == ESP_OTA_IMG_PENDING_VERIFY) {
        esp_err_t err = esp_ota_mark_app_valid_cancel_rollback();
        if (err == ESP_OK) ESP_LOGI(TAG, "OTA image marked valid");
        else ESP_LOGE(TAG, "could not mark OTA image valid: %s", esp_err_to_name(err));
    }
    vTaskDelete(NULL);
}

void ota_schedule_mark_running_app_valid(void)
{
    if (xTaskCreatePinnedToCore(mark_valid_task, "ota_confirm", 3072, NULL,
                                2, NULL, FTMCS_CONTROL_CORE) != pdPASS) {
        ESP_LOGE(TAG, "could not schedule OTA confirmation; image remains rollback-safe");
    }
}
