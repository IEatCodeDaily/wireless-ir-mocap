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
static TaskHandle_t s_task;

static void discovery_task(void *arg)
{
    (void)arg;
    int sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (sock < 0) {
        ESP_LOGE(TAG, "socket failed (errno=%d)", errno);
        s_task = NULL;
        vTaskDelete(NULL);
        return;
    }

    int enabled = 1;
    if (setsockopt(sock, SOL_SOCKET, SO_BROADCAST, &enabled,
                   sizeof(enabled)) != 0) {
        ESP_LOGE(TAG, "SO_BROADCAST failed (errno=%d)", errno);
        close(sock);
        s_task = NULL;
        vTaskDelete(NULL);
        return;
    }

    struct sockaddr_in dst = {
        .sin_family = AF_INET,
        .sin_port = htons(DISCOVERY_PORT),
        .sin_addr.s_addr = inet_addr("255.255.255.255"),
    };
    ESP_LOGI(TAG, "identity beacon -> 255.255.255.255:%d", DISCOVERY_PORT);

    while (1) {
        if (ota_server_uploading()) {
            vTaskDelay(pdMS_TO_TICKS(DISCOVERY_INTERVAL_MS));
            continue;
        }
        const uint8_t node_id = node_config_get_id();
        const uint8_t leader_id = lan_coord_leader_id();
        const char *role = wifi_is_master() ? "MASTER" : "INITIATOR";
        char packet[96];
        int n = snprintf(packet, sizeof(packet),
                         "FTMCS_DISCOVERY,1,%u,%u,%s,%u,8081,8082",
                         node_id, leader_id, role, FTMCS_FIRMWARE_PROTOCOL);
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
    if (s_task) return true;
    BaseType_t ok = xTaskCreatePinnedToCore(discovery_task, "discovery", 3072,
                                            NULL, 2, &s_task,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        s_task = NULL;
        ESP_LOGE(TAG, "could not create task");
        return false;
    }
    return true;
}
