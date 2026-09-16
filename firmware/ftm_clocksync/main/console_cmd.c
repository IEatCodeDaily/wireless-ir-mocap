/*
 * console_cmd.c -- see console_cmd.h.
 *
 * A minimal interactive command console on UART0. We install the UART driver
 * once (so ESP_LOG / telemetry printf keep working through the same UART) and
 * run a tiny line reader in our own task that calls esp_console_run() on each
 * completed line. This avoids the linenoise+VFS stdin interactions that did
 * not reliably deliver RX bytes, and keeps the console usable even while the
 * FTM/telemetry path prints.
 *
 * Echo is done by reflecting typed chars back through uart_write_bytes so the
 * user sees what they type even on a raw terminal.
 */
#include "console_cmd.h"
#include "recovery.h"

#include <stdio.h>
#include <string.h>
#include <unistd.h>

#include "argtable3/argtable3.h"
#include "driver/uart.h"
#include "driver/uart_vfs.h"
#include "esp_console.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "soc/soc_caps.h"

#include "node_config.h"
#include "wifi_config.h"
#include "camera_cmd.h"
#include "task_cores.h"

static const char *TAG = "console_cmd";

#define CONSOLE_UART    CONFIG_ESP_CONSOLE_UART_NUM
#define LINE_BUF_LEN    768

static void repl_task(void *arg)
{
    char line[LINE_BUF_LEN];
    int len = 0;

    /* Print a startup banner / prompt. */
    const char *prompt = "ftmcs> ";
    uart_write_bytes(CONSOLE_UART, prompt, strlen(prompt));

    while (1) {
        uint8_t c;
        int n = uart_read_bytes(CONSOLE_UART, &c, 1, portMAX_DELAY);
        if (n <= 0) continue;

        /* Handle CR / LF as end-of-line; backspace editing; ignore other ctrl. */
        if (c == '\r' || c == '\n') {
            uart_write_bytes(CONSOLE_UART, "\r\n", 2);
            line[len] = '\0';
            if (len > 0) {
                int ret = 0;
                uint32_t guard=recovery_begin(REC_COMMAND,30000);
                esp_err_t err = esp_console_run(line, &ret);
                if (err == ESP_ERR_NOT_FOUND) {
                    printf("Unrecognized command. Type 'help'.\n");
                } else if (err == ESP_ERR_INVALID_ARG) {
                    printf("Console error: invalid arguments or command line too long\n");
                } else if (err != ESP_OK) {
                    printf("Console error: %s\n", esp_err_to_name(err));
                } else if (ret != 0) {
                    printf("Error: command returned %d\n", ret);
                }
                fflush(stdout);
                recovery_end(guard);
            }
            len = 0;
            uart_write_bytes(CONSOLE_UART, prompt, strlen(prompt));
        } else if (c == 0x08 || c == 0x7F) {   /* BS / DEL */
            if (len > 0) {
                len--;
                uart_write_bytes(CONSOLE_UART, "\b \b", 3);
            }
        } else if (c >= 0x20 && len < LINE_BUF_LEN - 1) {
            line[len++] = (char)c;
            uart_write_bytes(CONSOLE_UART, (const char *)&c, 1);   /* echo */
        }
    }
}

static void initialize_console(void)
{
    fflush(stdout);
    fsync(fileno(stdout));
    setvbuf(stdin, NULL, _IONBF, 0);

    /* CRLF on output; accept CR or LF on input (handled in repl_task too). */
    uart_vfs_dev_port_set_tx_line_endings(CONSOLE_UART, ESP_LINE_ENDINGS_CRLF);

    const uart_config_t uart_config = {
        .baud_rate = CONFIG_ESP_CONSOLE_UART_BAUDRATE,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
#if SOC_UART_SUPPORT_XTAL_CLK
        .source_clk = UART_SCLK_XTAL,
#elif SOC_UART_SUPPORT_REF_TICK
        .source_clk = UART_SCLK_REF_TICK,
#endif
    };
    ESP_ERROR_CHECK(uart_driver_install(CONSOLE_UART, 512, 512, 0, NULL, 0));
    ESP_ERROR_CHECK(uart_param_config(CONSOLE_UART, &uart_config));
    /* Keep ESP_LOG/printf going through the driver for TX. */
    uart_vfs_dev_use_driver(CONSOLE_UART);

    esp_console_config_t console_cfg = {
        .max_cmdline_args = 16,
        .max_cmdline_length = LINE_BUF_LEN,
    };
    ESP_ERROR_CHECK(esp_console_init(&console_cfg));
}

bool console_cmd_start(void)
{
    initialize_console();
    ESP_ERROR_CHECK(esp_console_register_help_command());
    node_config_register_commands();
    wifi_config_register_command();
    camera_cmd_register_commands();

    /* 8 KiB: the REPL applies mode changes inline, so the whole UVC/camera
     * start chain (and its log flood) runs on this stack. 4 KiB overflowed
     * into a boot loop on every `mode uvc`/`mode live` transition. */
    BaseType_t ok = xTaskCreatePinnedToCore(repl_task, "console", 8192,
                                            NULL, 4, NULL,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create console task");
        return false;
    }
    ESP_LOGI(TAG, "console ready: type 'help'. Commands: node_id [N], status, restart");
    return true;
}
