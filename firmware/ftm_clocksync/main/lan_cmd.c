/* lan_cmd.c -- apply validated LAN coordination commands off the RX task. */
#include "lan_cmd.h"

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"

#include "lan_coord.h"
#include "mode_ctrl.h"
#include "strobe_gpio.h"
#include "task_cores.h"
#include "wifi_setup.h"

static const char *TAG = "lan_cmd";
static QueueHandle_t s_command_queue;

static void command_task(void *arg)
{
    (void)arg;
    lan_command_t c;
    while (xQueueReceive(s_command_queue, &c, portMAX_DELAY) == pdTRUE) {
        ESP_LOGI(TAG, "applying sender=%u kind=%u mode=%u value=%u seq=%lu",
                 c.sender_node_id, c.kind, c.mode, c.value, (unsigned long)c.seq);
        switch (c.kind) {
            case LAN_CMD_MODE:
                mode_ctrl_apply((strobe_mode_t)c.mode, c.value);
                break;
            case LAN_CMD_THRESH:
                mode_ctrl_set_threshold((uint8_t)c.value);
                break;
            case LAN_CMD_WIDTH:
                strobe_gpio_set_width_us(c.value);
                break;
            case LAN_CMD_FTM_KICK:
                wifi_rearm_responder(c.sender_node_id);
                break;
            default:
                break;
        }
    }
    vTaskDelete(NULL);
}

void lan_cmd_on_recv(const lan_command_t *command)
{
    if (!command || command->kind > LAN_CMD_FTM_KICK ||
        (command->kind == LAN_CMD_MODE && command->mode > STROBE_UVC)) {
        return;
    }
    if (!s_command_queue || xQueueSend(s_command_queue, command, 0) != pdTRUE) {
        ESP_LOGW(TAG, "command queue full; dropping sender=%u seq=%lu",
                 command->sender_node_id, (unsigned long)command->seq);
    }
}

bool lan_cmd_broadcast(lan_cmd_kind_t kind, uint8_t mode, uint16_t value)
{
    return lan_coord_broadcast_command((uint8_t)kind, mode, value);
}

bool lan_cmd_init(void)
{
    if (s_command_queue) return true;
    s_command_queue = xQueueCreate(8, sizeof(lan_command_t));
    if (!s_command_queue) {
        ESP_LOGE(TAG, "could not allocate command queue");
        return false;
    }
    if (xTaskCreatePinnedToCore(command_task, "lan_command", 4096, NULL, 4,
                                NULL, FTMCS_CONTROL_CORE) != pdPASS) {
        vQueueDelete(s_command_queue);
        s_command_queue = NULL;
        ESP_LOGE(TAG, "could not create command worker");
        return false;
    }
    ESP_LOGI(TAG, "ready (validated UDP packets are applied asynchronously)");
    return true;
}
