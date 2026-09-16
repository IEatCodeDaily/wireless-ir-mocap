/*
 * usb_cdc_console.c -- see usb_cdc_console.h.
 *
 * Combines two proven patterns in this firmware:
 *   - console_cmd.c : byte-at-a-time line editing + echo + esp_console_run()
 *     (the UART REPL).
 *   - cmd_server.c  : the stdout-redirect-via-VFS trick, so a command's printf
 *     output is captured to the remote endpoint instead of going to UART.
 *
 * Here the remote endpoint is the CDC ACM bulk-IN FIFO: we register a tiny VFS
 * at "/cdc" whose write() pushes bytes through tud_cdc_write(), point stdout
 * at it for the duration of each esp_console_run() call, then restore stdout
 * to the UART VFS ("/dev/uart/0").
 *
 * ESP_LOG* output is NOT captured here -- it writes through the log VFS, so
 * boot/debug logging continues to appear on UART0. Only command printf output
 * is redirected to CDC. That split is intentional (UART stays a debug tap).
 *
 * TinyUSB (and thus the CDC API) is brought up by uvc_webcam_start() ->
 * uvc_device_init(), so this task must be started only after that.
 */
#include "usb_cdc_console.h"
#include "recovery.h"

#include <stdio.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>

#include "esp_console.h"
#include "esp_err.h"
#include "esp_log.h"
#include "esp_vfs.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "tusb.h"
#include "task_cores.h"

static const char *TAG = "cdc_console";

#define LINE_BUF_LEN   768
#define VFS_PREFIX     "/cdc"

static TaskHandle_t  s_task    = NULL;
static volatile bool s_running = false;
/* A UVC reconfiguration can be requested by the CDC task itself. In that
 * case stop() cannot wait for its caller to exit before a replacement task is
 * created. The generation token makes the caller retire as soon as its
 * command returns, instead of leaving two tasks to split bytes from one FIFO. */
static volatile uint32_t s_generation = 0;
static bool          s_vfs_ok  = false;

/* ---- minimal VFS whose write() feeds the CDC TX FIFO ---- */

static int vfs_open_p(void *p, const char *path, int flags, int mode)
{
    (void)p; (void)path; (void)flags; (void)mode;
    return 1;  /* fake FD so freopen() succeeds */
}

static int vfs_close_p(void *p, int fd)
{
    (void)p; (void)fd;
    return 0;
}

static ssize_t vfs_write_p(void *p, int fd, const void *data, size_t size)
{
    (void)p; (void)fd;
    if (!tud_cdc_connected()) return (ssize_t)size;   /* host gone: drop */
    const uint8_t *buf = data;
    size_t done = 0;
    while (done < size) {
        uint32_t avail = tud_cdc_write_available();
        if (avail == 0) {
            tud_cdc_write_flush();
            avail = tud_cdc_write_available();
            if (avail == 0) break;   /* FIFO full, host not draining: drop rest */
        }
        uint32_t space = (uint32_t)(size - done);
        if (space > avail) space = avail;
        uint32_t n = tud_cdc_write(buf + done, space);
        if (n == 0) break;
        done += n;
    }
    tud_cdc_write_flush();
    return (ssize_t)done;
}

static int vfs_fsync_p(void *p, int fd)
{
    (void)p; (void)fd;
    if (tud_cdc_connected()) tud_cdc_write_flush();
    return 0;
}

static esp_vfs_t s_cdc_vfs = {
    .flags    = ESP_VFS_FLAG_CONTEXT_PTR,
    .open_p   = &vfs_open_p,
    .close_p  = &vfs_close_p,
    .write_p  = &vfs_write_p,
    .fsync_p  = &vfs_fsync_p,
};

/* Direct (non-stdout) write for prompt/echo. */
static void cdc_write_all(const char *s, size_t n)
{
    if (!tud_cdc_connected()) return;
    (void)vfs_write_p(NULL, 1, s, n);
}

/* Run one line with stdout temporarily pointed at the CDC VFS, then restore. */
static void run_line_to_cdc(char *line)
{
    uint32_t guard=recovery_begin(REC_COMMAND,30000);
    FILE *saved_stdout=stdout;
    FILE *client_stdout=fopen(VFS_PREFIX "/1", "w");
    if(!client_stdout) { recovery_end(guard); return; }
    stdout=client_stdout;
    setvbuf(stdout, NULL, _IONBF, 0);

    int ret = 0;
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

    /* Restore stdout to the UART console VFS (FD 1). */
    stdout=saved_stdout;
    fclose(client_stdout);
    recovery_end(guard);
}

static void cdc_task(void *arg)
{
    const uint32_t generation = (uint32_t)(uintptr_t)arg;
    static const char prompt[] = "ftmcs> ";
    char line[LINE_BUF_LEN];
    int len = 0;

    ESP_LOGI(TAG, "task up; open the CDC COM port to type commands");
    cdc_write_all(prompt, sizeof(prompt) - 1);

    while (s_running && generation == s_generation) {
        if (!tud_cdc_connected()) {
            vTaskDelay(pdMS_TO_TICKS(100));
            len = 0;
            continue;
        }
        if (tud_cdc_available() == 0) {
            vTaskDelay(pdMS_TO_TICKS(10));
            continue;
        }
        uint8_t c;
        if (tud_cdc_read(&c, 1) == 0) continue;

        if (c == '\r' || c == '\n') {
            cdc_write_all("\r\n", 2);
            line[len] = '\0';
            if (len > 0) run_line_to_cdc(line);
            len = 0;
            cdc_write_all(prompt, sizeof(prompt) - 1);
        } else if (c == 0x08 || c == 0x7F) {   /* BS / DEL */
            if (len > 0) { len--; cdc_write_all("\b \b", 3); }
        } else if (c >= 0x20 && len < LINE_BUF_LEN - 1) {
            line[len++] = (char)c;
            cdc_write_all((const char *)&c, 1);   /* echo */
        }
    }
    /* Do not clear the handle of a replacement created while this task was
     * unwinding a self-issued `mode uvc` command. */
    if (s_task == xTaskGetCurrentTaskHandle()) s_task = NULL;
    vTaskDelete(NULL);
}

bool usb_cdc_console_start(void)
{
    if (s_running) return true;

    if (!s_vfs_ok) {
        esp_err_t e = esp_vfs_register(VFS_PREFIX, &s_cdc_vfs, &s_cdc_vfs);
        if (e != ESP_OK) {
            ESP_LOGE(TAG, "VFS register failed: %s", esp_err_to_name(e));
            return false;
        }
        s_vfs_ok = true;
    }

    uint32_t generation = ++s_generation;
    s_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(cdc_task, "cdc_console", 4096,
                                            (void *)(uintptr_t)generation,
                                            4, &s_task,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "task create failed");
        s_running = false;
        return false;
    }
    ESP_LOGI(TAG, "CDC console ready (composite OTG serial)");
    return true;
}

void usb_cdc_console_stop(void)
{
    s_running = false;
    ++s_generation;
    /* The CDC API is owned by the UVC TinyUSB lifecycle. Wait until the task
     * has stopped touching TinyUSB before uvc_device_deinit() releases it. */
    if (xTaskGetCurrentTaskHandle() != s_task) {
        for (int i = 0; i < 20 && s_task; i++) {
            vTaskDelay(pdMS_TO_TICKS(10));
        }
    }
}

bool usb_cdc_console_running(void) { return s_running; }

void usb_cdc_console_emit(const char *s, size_t n)
{
    if (!tud_cdc_connected()) return;
    size_t done = 0;
    while (done < n) {
        uint32_t avail = tud_cdc_write_available();
        if (avail == 0) {
            tud_cdc_write_flush();
            avail = tud_cdc_write_available();
            if (avail == 0) break;   /* host not draining: drop the rest */
        }
        uint32_t space = (uint32_t)(n - done);
        if (space > avail) space = avail;
        uint32_t w = tud_cdc_write((const uint8_t *)s + done, space);
        if (w == 0) break;
        done += w;
    }
    tud_cdc_write_flush();
}
