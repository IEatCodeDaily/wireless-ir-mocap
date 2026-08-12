/*
 * camera_server.c -- see camera_server.h.
 *
 * ASYNC mode: the server task calls camera_grab_jpeg() itself.
 * SYNC mode:  the server task drains a 1-deep frame queue filled by the
 *             sync_capture scheduler (the sole grabber). This eliminates the
 *             double-grab bug where two tasks competed for fb_get().
 *
 * Frame framing (25-byte header):
 *   'T' | tick_us(LE64) | cap_us(LE64) | jpeg_len(BE32) | <jpeg>
 */
#include "camera_server.h"

#include <string.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "lwip/sockets.h"

#include "camera_capture.h"
#include "strobe_gpio.h"

static const char *TAG = "camera_server";

#define BACKLOG 1

typedef struct {
    const uint8_t *jpeg;    /* fb->buf, owned by camera driver */
    size_t         len;
    int64_t        tick_us;
    int64_t        cap_us;
} queued_frame_t;

static TaskHandle_t s_task = NULL;
static volatile bool s_running = false;
static int          s_listen_sock = -1;
static bool         s_sync_mode = false;
static QueueHandle_t s_frame_q = NULL;   /* 1-deep queue for SYNC mode */

/* ---- helpers ---- */
static bool send_jpeg(int sock, const uint8_t *jpeg, size_t len,
                      int64_t tick_us, int64_t cap_us)
{
    uint8_t hdr[1 + 8 + 8 + 4];
    hdr[0] = 'T';
    /* tick_us LE64 */
    for (int i = 0; i < 8; i++) hdr[1 + i] = (uint8_t)(tick_us >> (8 * i));
    /* cap_us LE64 */
    for (int i = 0; i < 8; i++) hdr[9 + i] = (uint8_t)(cap_us >> (8 * i));
    /* len BE32 */
    hdr[17] = (uint8_t)(len >> 24);
    hdr[18] = (uint8_t)(len >> 16);
    hdr[19] = (uint8_t)(len >> 8);
    hdr[20] = (uint8_t)(len);
    if (send(sock, hdr, sizeof(hdr), 0) != sizeof(hdr)) return false;
    /* send jpeg in chunks */
    size_t sent = 0;
    while (sent < len) {
        size_t chunk = len - sent;
        if (chunk > 32768) chunk = 32768;
        int n = send(sock, (const char *)jpeg + sent, chunk, 0);
        if (n <= 0) return false;
        sent += (size_t)n;
    }
    return true;
}

static void server_task(void *arg)
{
    struct sockaddr_in srv = {0};
    srv.sin_family = AF_INET;
    srv.sin_port = htons(CONFIG_FTMCS_CAM_PORT);
    srv.sin_addr.s_addr = htonl(INADDR_ANY);
    s_listen_sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s_listen_sock < 0) {
        ESP_LOGE(TAG, "socket() failed"); s_running = false; vTaskDelete(NULL); return;
    }
    int opt = 1;
    setsockopt(s_listen_sock, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));
    if (bind(s_listen_sock, (struct sockaddr *)&srv, sizeof(srv)) != 0) {
        ESP_LOGE(TAG, "bind(%d) failed", CONFIG_FTMCS_CAM_PORT);
        close(s_listen_sock); s_listen_sock = -1; s_running = false; vTaskDelete(NULL); return;
    }
    if (listen(s_listen_sock, BACKLOG) != 0) {
        ESP_LOGE(TAG, "listen() failed");
        close(s_listen_sock); s_listen_sock = -1; s_running = false; vTaskDelete(NULL); return;
    }
    ESP_LOGI(TAG, "TCP server on port %d (%s, res=%s)",
             CONFIG_FTMCS_CAM_PORT,
             s_sync_mode ? "SYNC" : "ASYNC",
             "VGA");

    while (s_running) {
        struct sockaddr_in cli;
        socklen_t clen = sizeof(cli);
        int csock = accept(s_listen_sock, (struct sockaddr *)&cli, &clen);
        if (csock < 0) { if (s_running) ESP_LOGW(TAG, "accept() failed"); continue; }
        struct timeval tv = { .tv_sec = 3, .tv_usec = 0 };
        setsockopt(csock, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

        /* hello line */
        uint16_t w = 0, h = 0;
        camera_get_framesize(&w, &h);
        char hello[64];
        int hn = snprintf(hello, sizeof(hello), "FTMCS1 %u %u\n", w, h);
        send(csock, hello, hn, 0);
        ESP_LOGI(TAG, "client connected");

        if (s_sync_mode) {
            /* SYNC: drain the queue, send each frame. */
            queued_frame_t qf;
            while (s_running) {
                if (xQueueReceive(s_frame_q, &qf, pdMS_TO_TICKS(2000)) != pdPASS) {
                    /* timeout: client may still be connected but no frames */
                    continue;
                }
                bool ok = send_jpeg(csock, qf.jpeg, qf.len, qf.tick_us, qf.cap_us);
                camera_release(qf.jpeg);
                if (!ok) { ESP_LOGI(TAG, "client disconnected (send)"); break; }
            }
        } else {
            /* ASYNC: grab + send ourselves. */
            while (s_running) {
                size_t jlen = 0;
                int64_t cap_us = 0;
                const uint8_t *jpg = camera_grab_jpeg(&jlen, &cap_us);
                if (!jpg || jlen == 0) { vTaskDelay(pdMS_TO_TICKS(50)); continue; }
                bool ok = send_jpeg(csock, jpg, jlen, 0, cap_us);
                camera_release(jpg);
                if (!ok) { ESP_LOGI(TAG, "client disconnected (send)"); break; }
                vTaskDelay(pdMS_TO_TICKS(66));   /* ~15 fps pacing */
            }
        }
        close(csock);
    }
    if (s_listen_sock >= 0) { close(s_listen_sock); s_listen_sock = -1; }
    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

static bool start_common(cam_res_t res, bool sync)
{
    if (s_running) {
        if (sync == s_sync_mode) return true;
        camera_server_stop();
    }
    s_sync_mode = sync;
    if (sync && !s_frame_q) {
        s_frame_q = xQueueCreate(3, sizeof(queued_frame_t));
    }
    s_running = true;
    BaseType_t ok = xTaskCreate(server_task, "cam_srv", 8192, NULL, 4, &s_task);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create server task");
        s_running = false;
        return false;
    }
    return true;
}

bool camera_server_start(cam_res_t res)
{
    if (!camera_start(res)) {
        ESP_LOGE(TAG, "camera_start failed"); return false;
    }
    return start_common(res, false);
}

bool camera_server_start_sync(cam_res_t res)
{
    if (!camera_start(res)) {
        ESP_LOGE(TAG, "camera_start failed"); return false;
    }
    if (!camera_config_sync_mode()) {
        ESP_LOGE(TAG, "config_sync_mode failed"); return false;
    }
    return start_common(res, true);
}

bool camera_server_queue_frame(const uint8_t *jpeg, size_t len,
                               int64_t tick_us, int64_t cap_us)
{
    if (!s_frame_q || !jpeg) return false;
    queued_frame_t qf = { .jpeg = jpeg, .len = len, .tick_us = tick_us, .cap_us = cap_us };
    /* Non-blocking: if the queue is full (server slow), drop this frame. */
    if (xQueueSend(s_frame_q, &qf, 0) != pdPASS) {
        return false;   /* caller must release the frame */
    }
    return true;
}

void camera_server_stop(void)
{
    s_running = false;
    if (s_listen_sock >= 0) { close(s_listen_sock); s_listen_sock = -1; }
    for (int i = 0; i < 20 && s_task; i++) vTaskDelay(pdMS_TO_TICKS(50));
    if (s_frame_q) { vQueueDelete(s_frame_q); s_frame_q = NULL; }
    camera_stop();
    ESP_LOGI(TAG, "server stopped");
}

bool camera_server_running(void) { return s_running; }
