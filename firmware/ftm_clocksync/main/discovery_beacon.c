#include <stdatomic.h>
#include "discovery_beacon.h"

#include <errno.h>
#include <stdio.h>
#include <string.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

#include "lan_coord.h"
#include "node_config.h"
#include "ota_server.h"
#include "firmware_protocol.h"
#include "task_cores.h"
#include "wifi_setup.h"

#define DISCOVERY_PORT 7778
#define DISCOVERY_INTERVAL_MS 500

static const char *TAG = "discovery";
static _Atomic int s_service_state;

static void discovery_task(void *arg)
{
    (void)arg;
    int sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (sock < 0) {
        ESP_LOGE(TAG, "socket failed (errno=%d)", errno);

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }

    int enabled = 1;
    if (setsockopt(sock, SOL_SOCKET, SO_BROADCAST, &enabled,
                   sizeof(enabled)) != 0) {
        ESP_LOGE(TAG, "SO_BROADCAST failed (errno=%d)", errno);
        close(sock);

        s_service_state = SERVICE_STOPPED;
        vTaskDelete(NULL);
        return;
    }

    struct sockaddr_in dst = {
        .sin_family = AF_INET,
        .sin_port = htons(DISCOVERY_PORT),
        .sin_addr.s_addr = inet_addr("255.255.255.255"),
    };
    s_service_state = SERVICE_READY;
    ESP_LOGI(TAG, "identity beacon -> 255.255.255.255:%d", DISCOVERY_PORT);

    while (1) {
        if (ota_server_uploading()) {
            vTaskDelay(pdMS_TO_TICKS(DISCOVERY_INTERVAL_MS));
            continue;
        }
        const uint8_t node_id = node_config_get_id();
        const char *role = "NODE";
        char packet[96];
        int n = snprintf(packet, sizeof(packet),
                         "FTMCS_DISCOVERY,1,%u,%u,%s,%u,8081,8082",
                         node_id, 0xff, role, FTMCS_FIRMWARE_PROTOCOL);
        if (n > 0 && n < (int)sizeof(packet)) {
            if (sendto(sock, packet, (size_t)n, 0,
                       (struct sockaddr *)&dst, sizeof(dst)) < 0) {
                ESP_LOGD(TAG, "send failed (errno=%d)", errno);
            }
        }
        vTaskDelay(pdMS_TO_TICKS(DISCOVERY_INTERVAL_MS));
    }
}

bool discovery_beacon_start(void)
{
    int expected = SERVICE_STOPPED;
    if (!atomic_compare_exchange_strong(&s_service_state, &expected, SERVICE_STARTING)) return true;
    BaseType_t ok = xTaskCreatePinnedToCore(discovery_task, "discovery", 3072,
                                            NULL, 2, NULL,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {

        s_service_state = SERVICE_STOPPED;
        ESP_LOGE(TAG, "could not create task");
        return false;
    }
    return true;
}

service_state_t discovery_beacon_state(void) { return (service_state_t)s_service_state; }
