/*
 * camera_server.c -- see camera_server.h.
 *
 * TCP is intentionally grayscale-only. JPEG is available only over USB UVC.
 *
 * Frame framing (21-byte header):
 *   marker | tick_us(LE64) | cap_us(LE64) | payload_len(BE32) | payload
 *   marker 'G' = tightly packed 8-bit grayscale Y.
 */
#include "camera_server.h"
#include "recovery.h"

#include <string.h>
#include <stdlib.h>

#include "esp_log.h"
#include "esp_heap_caps.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "lwip/sockets.h"

#include "camera_capture.h"
#include "task_cores.h"
#include "strobe_gpio.h"

static const char *TAG = "camera_server";

#define BACKLOG 1

typedef struct {
    uint8_t       *data;    /* packed Y8 copy owned by the queue/server */
    size_t         len;
    int64_t        tick_us;
    int64_t        cap_us;
    uint8_t        pool_slot;
} queued_frame_t;

static TaskHandle_t s_task = NULL;
static volatile bool s_running = false;
static int          s_listen_sock = -1;
static int          s_client_sock = -1;
static SemaphoreHandle_t s_socket_lock;
static bool         s_sync_mode = false;
static bool         s_raw_gray = true;    /* TCP is permanently raw Y */
static QueueHandle_t s_frame_q = NULL;   /* 1-deep queue for SYNC mode */
static uint8_t      *s_sync_pool[2];
static bool          s_sync_pool_busy[2];
static size_t        s_sync_pool_capacity;
static portMUX_TYPE  s_sync_pool_lock = portMUX_INITIALIZER_UNLOCKED;
static volatile uint32_t s_sync_frames_sent;
static volatile uint32_t s_sync_frames_replaced;
static volatile uint32_t s_sync_frames_failed;
static volatile uint32_t s_sync_frames_discarded;
static volatile uint32_t s_sync_frames_inflight;

static void release_sync_slot(uint8_t slot)
{
    if (slot >= 2) return;
    taskENTER_CRITICAL(&s_sync_pool_lock);
    s_sync_pool_busy[slot] = false;
    taskEXIT_CRITICAL(&s_sync_pool_lock);
}

static int acquire_sync_slot(void)
{
    int slot = -1;
    taskENTER_CRITICAL(&s_sync_pool_lock);
    for (int i = 0; i < 2; ++i) {
        if (s_sync_pool[i] && !s_sync_pool_busy[i]) {
            s_sync_pool_busy[i] = true;
            slot = i;
            break;
        }
    }
    taskEXIT_CRITICAL(&s_sync_pool_lock);
    return slot;
}

static void destroy_frame_queue(void)
{
    if (s_socket_lock) xSemaphoreTake(s_socket_lock, portMAX_DELAY);
    if (!s_frame_q) {
        if (s_socket_lock) xSemaphoreGive(s_socket_lock);
        return;
    }
    queued_frame_t pending = {0};
    while (xQueueReceive(s_frame_q, &pending, 0) == pdTRUE) {
        release_sync_slot(pending.pool_slot);
        s_sync_frames_discarded++;
    }
    vQueueDelete(s_frame_q);
    s_frame_q = NULL;
    for (int i = 0; i < 2; ++i) {
        free(s_sync_pool[i]);
        s_sync_pool[i] = NULL;
        s_sync_pool_busy[i] = false;
    }
    s_sync_pool_capacity = 0;
    if (s_socket_lock) xSemaphoreGive(s_socket_lock);
}

/* ---- helpers ---- */
static bool send_all(int sock, const void *data, size_t len)
{
    const uint8_t *bytes = data;
    size_t sent = 0;
    while (sent < len) {
        size_t chunk = len - sent;
        if (chunk > 32768) chunk = 32768;
        int n = send(sock, bytes + sent, chunk, 0);
        if (n <= 0) return false;
        sent += (size_t)n;
    }
    return true;
}

static bool send_frame(int sock, uint8_t marker, const uint8_t *payload,
                       size_t len, int64_t tick_us, int64_t cap_us)
{
    uint8_t hdr[1 + 8 + 8 + 4];
    hdr[0] = marker;
    /* tick_us LE64 */
    for (int i = 0; i < 8; i++) hdr[1 + i] = (uint8_t)(tick_us >> (8 * i));
    /* cap_us LE64 */
    for (int i = 0; i < 8; i++) hdr[9 + i] = (uint8_t)(cap_us >> (8 * i));
    /* len BE32 */
    hdr[17] = (uint8_t)(len >> 24);
    hdr[18] = (uint8_t)(len >> 16);
    hdr[19] = (uint8_t)(len >> 8);
    hdr[20] = (uint8_t)(len);
    return send_all(sock, hdr, sizeof(hdr)) && send_all(sock, payload, len);
}

static void server_task(void *arg)
{
    (void)arg;
    ESP_LOGI(TAG, "TCP server on port %d (%s, res=%s)",
             CONFIG_FTMCS_CAM_PORT,
             s_sync_mode ? "SYNC" : "ASYNC",
             "VGA");

    while (s_running) {
        struct sockaddr_in cli;
        socklen_t clen = sizeof(cli);
        int csock = accept(s_listen_sock, (struct sockaddr *)&cli, &clen);
        if (csock < 0) { if (s_running) ESP_LOGW(TAG, "accept() failed"); continue; }
        xSemaphoreTake(s_socket_lock, portMAX_DELAY);
        if (!s_running) {
            close(csock);
            xSemaphoreGive(s_socket_lock);
            break;
        }
        s_client_sock = csock;
        xSemaphoreGive(s_socket_lock);
        uint32_t stream_guard=recovery_begin(REC_CAMERA_STREAM,20000);
        struct timeval tv = { .tv_sec = 3, .tv_usec = 0 };
        setsockopt(csock, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

        /* hello line */
        uint16_t w = 0, h = 0;
        camera_get_framesize(&w, &h);
        char hello[64];
        int hn = snprintf(hello, sizeof(hello), "FTMCS1 %u %u\n", w, h);
        bool banner_ok = hn > 0 && send_all(csock, hello, (size_t)hn);
        ESP_LOGI(TAG, "client connected%s", banner_ok ? "" : " (banner send failed)");

        if (!banner_ok) {
            /* Common client cleanup below owns close(csock). */
        } else if (!s_sync_mode) {
            /* ASYNC: grab + send ourselves. */
            uint8_t *gray_buf = NULL;
            size_t gray_capacity = 0;
            while (s_running) {
                if (s_raw_gray) {
                    /* Raw grayscale: native tightly packed Y8 from sensor. */
                    size_t yuv_len = 0;
                    int y_stride = 0;
                    int64_t cap_us = 0;
                    const uint8_t *yuv = camera_grab_gray(
                        &yuv_len, &y_stride, &cap_us);
                    if (yuv && y_stride > 0 && yuv_len >= (size_t)y_stride) {
                        size_t y_count = yuv_len / (size_t)y_stride;
                        if (gray_capacity < y_count) {
                            uint8_t *grown = realloc(gray_buf, y_count);
                            if (grown) {
                                gray_buf = grown;
                                gray_capacity = y_count;
                            }
                        }
                        if (gray_buf && gray_capacity >= y_count) {
                            if (y_stride == 1) memcpy(gray_buf, yuv, y_count);
                            else for (size_t i = 0; i < y_count; i++) {
                                gray_buf[i] = yuv[i * (size_t)y_stride];
                            }
                            /* Network backpressure must never own a camera FB.
                             * The private copy is immutable for send_frame(). */
                            camera_release(yuv);
                            yuv = NULL;
                            bool ok = send_frame(csock, 'G', gray_buf, y_count,
                                                 0, cap_us);
                            if (!ok) { ESP_LOGI(TAG, "client disconnected (gray)"); break; }
                            recovery_progress(stream_guard);
                        } else {
                            ESP_LOGW(TAG, "gray frame allocation failed (%u bytes)",
                                     (unsigned)y_count);
                            camera_release(yuv);
                            vTaskDelay(pdMS_TO_TICKS(50));
                        }
                    } else {
                        if (yuv) camera_release(yuv);
                        vTaskDelay(pdMS_TO_TICKS(50));
                    }
                }
                /* esp_camera_fb_get() and socket backpressure already pace
                 * this loop. An extra 66 ms sleep hard-capped TCP fallback at
                 * 15 FPS even when capture and Wi-Fi were faster. */
                taskYIELD();
            }
            free(gray_buf);
        } else {
            /* SYNC: the scheduler owns exposure timing and pushes packed Y8
             * frames here. Sending may lag capture on Wi-Fi, so the queue is
             * latest-frame-only and never blocks the next synchronized tick. */
            while (s_running) {
                queued_frame_t frame = {0};
                if (xQueueReceive(s_frame_q, &frame, pdMS_TO_TICKS(100)) != pdTRUE) {
                    continue;
                }
                s_sync_frames_inflight = 1;
                bool ok = send_frame(csock, 'G', frame.data, frame.len,
                                     frame.tick_us, frame.cap_us);
                release_sync_slot(frame.pool_slot);
                s_sync_frames_inflight = 0;
                if (!ok) {
                    s_sync_frames_failed++;
                    ESP_LOGI(TAG, "client disconnected (sync gray)");
                    break;
                }
                s_sync_frames_sent++;
                recovery_progress(stream_guard);
            }
        }
        xSemaphoreTake(s_socket_lock, portMAX_DELAY);
        if (s_client_sock == csock) s_client_sock = -1;
        close(csock);
        xSemaphoreGive(s_socket_lock);
        recovery_end(stream_guard);
    }
    if (s_listen_sock >= 0) { close(s_listen_sock); s_listen_sock = -1; }
    s_running = false;
    s_task = NULL;
    vTaskDelete(NULL);
}

static bool start_common(cam_res_t res, bool sync)
{
    (void)res;
    if (camera_server_running() && !camera_server_stop()) return false;
    if (!s_socket_lock) s_socket_lock = xSemaphoreCreateMutex();
    if (!s_socket_lock) return false;
    /* A dead worker from an older build/start must never leak a queued frame
     * into the next session. The socket is created synchronously so callers
     * only receive success after bind/listen have actually succeeded. */
    destroy_frame_queue();
    s_sync_mode = sync;
    s_sync_frames_sent = 0;
    s_sync_frames_replaced = 0;
    s_sync_frames_failed = 0;
    s_sync_frames_discarded = 0;
    s_sync_frames_inflight = 0;
    if (sync) {
        s_frame_q = xQueueCreate(1, sizeof(queued_frame_t));
        if (!s_frame_q) {
            ESP_LOGE(TAG, "failed to allocate synchronized frame queue");
            return false;
        }
        uint16_t width = 0, height = 0;
        camera_get_framesize(&width, &height);
        s_sync_pool_capacity = (size_t)width * height;
        for (int i = 0; i < 2; ++i) {
            s_sync_pool[i] = heap_caps_malloc(
                s_sync_pool_capacity, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
            if (!s_sync_pool[i]) {
                ESP_LOGE(TAG, "failed to allocate synchronized frame pool");
                destroy_frame_queue();
                return false;
            }
        }
    }

    struct sockaddr_in srv = {0};
    srv.sin_family = AF_INET;
    srv.sin_port = htons(CONFIG_FTMCS_CAM_PORT);
    srv.sin_addr.s_addr = htonl(INADDR_ANY);
    s_listen_sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (s_listen_sock < 0) {
        ESP_LOGE(TAG, "socket() failed");
        destroy_frame_queue();
        return false;
    }
    int opt = 1;
    setsockopt(s_listen_sock, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));
    if (bind(s_listen_sock, (struct sockaddr *)&srv, sizeof(srv)) != 0 ||
        listen(s_listen_sock, BACKLOG) != 0) {
        ESP_LOGE(TAG, "bind/listen(%d) failed", CONFIG_FTMCS_CAM_PORT);
        close(s_listen_sock);
        s_listen_sock = -1;
        destroy_frame_queue();
        return false;
    }
    s_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(server_task, "cam_srv", 8192,
                                            NULL, 4, &s_task,
                                            FTMCS_CAMERA_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create server task");
        s_running = false;
        close(s_listen_sock);
        s_listen_sock = -1;
        destroy_frame_queue();
        return false;
    }
    return true;
}

void camera_server_set_raw_gray(bool enable)
{
    if (!enable) ESP_LOGW(TAG, "TCP JPEG request ignored; TCP is grayscale-only");
    s_raw_gray = true;
}

bool camera_server_start(cam_res_t res)
{
    s_raw_gray = true;
    if (camera_server_running() && !camera_server_stop()) return false;
    bool cam_ok = camera_start_grayscale(res);
    if (!cam_ok) {
        ESP_LOGE(TAG, "camera_start failed"); return false;
    }
    bool started = start_common(res, false);
    if (!started) camera_stop();
    return started;
}

bool camera_server_start_sync(cam_res_t res)
{
    s_raw_gray = true;
    return start_common(res, true);
}

bool camera_server_queue_frame(const uint8_t *gray, size_t len,
                               int64_t tick_us, int64_t cap_us)
{
    if (!s_running || !s_sync_mode || !s_frame_q || !gray || len == 0) {
        return false;
    }
    if (len > s_sync_pool_capacity) return false;
    int slot = acquire_sync_slot();
    if (slot < 0) {
        /* Both slots mean one frame is being sent and one is queued. Replace
         * the queued tick without ever retaining the caller's camera FB. */
        queued_frame_t stale = {0};
        if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
            release_sync_slot(stale.pool_slot);
            s_sync_frames_replaced++;
            slot = acquire_sync_slot();
        }
    }
    if (slot < 0) return false;
    memcpy(s_sync_pool[slot], gray, len);
    queued_frame_t next = {
        .data = s_sync_pool[slot],
        .len = len,
        .tick_us = tick_us,
        .cap_us = cap_us,
        .pool_slot = (uint8_t)slot,
    };
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) return true;

    /* Replace an unsent old tick rather than delaying the capture scheduler. */
    queued_frame_t stale = {0};
    if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
        release_sync_slot(stale.pool_slot);
        s_sync_frames_replaced++;
    }
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) return true;
    release_sync_slot((uint8_t)slot);
    return false;
}

bool camera_server_stop(void)
{
    s_running = false;
    if (s_socket_lock) xSemaphoreTake(s_socket_lock, portMAX_DELAY);
    if (s_listen_sock >= 0) { close(s_listen_sock); s_listen_sock = -1; }
    /* The worker owns close(csock). shutdown is enough to wake a blocked send,
     * and the mutex prevents fd reuse between observing and interrupting it. */
    if (s_client_sock >= 0) shutdown(s_client_sock, SHUT_RDWR);
    if (s_socket_lock) xSemaphoreGive(s_socket_lock);
    /* esp_camera_fb_get() can block for four seconds. Preserve the queue and
     * camera unless the task has acknowledged that every lease is released. */
    for (int i = 0; i < 120 && s_task; i++) vTaskDelay(pdMS_TO_TICKS(50));
    if (s_task) {
        ESP_LOGE(TAG, "server task did not stop within 6 seconds; preserving camera ownership");
        return false;
    }
    destroy_frame_queue();
    camera_stop();
    ESP_LOGI(TAG, "server stopped");
    return true;
}

bool camera_server_running(void) { return s_running || s_task != NULL; }

void camera_server_get_sync_stats(camera_server_sync_stats_t *out)
{
    if (!out) return;
    if (s_socket_lock) xSemaphoreTake(s_socket_lock, portMAX_DELAY);
    *out = (camera_server_sync_stats_t) {
        .sent = s_sync_frames_sent,
        .replaced = s_sync_frames_replaced,
        .failed = s_sync_frames_failed,
        .discarded = s_sync_frames_discarded,
        .pending = s_frame_q ? (uint32_t)uxQueueMessagesWaiting(s_frame_q) : 0,
        .inflight = s_sync_frames_inflight,
    };
    if (s_socket_lock) xSemaphoreGive(s_socket_lock);
}
