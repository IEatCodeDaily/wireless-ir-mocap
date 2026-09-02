/* camera_udp.c -- SCF1 synchronized camera-frame UDP sender. */
#include "camera_udp.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

#include "camera_capture.h"
#include "node_config.h"
#include "task_cores.h"

static const char *TAG = "camera_udp";

static int s_sock = -1;
static struct sockaddr_in s_dst;
static bool s_destination_set;
static TaskHandle_t s_task;
static QueueHandle_t s_frame_q;
static volatile bool s_running;
static uint8_t *s_pool[2];
static bool s_pool_busy[2];
static size_t s_pool_capacity;
static portMUX_TYPE s_pool_lock = portMUX_INITIALIZER_UNLOCKED;
static volatile uint32_t s_sent_frames;
static volatile uint32_t s_dropped_frames;
static volatile uint32_t s_replaced_frames;
static volatile uint32_t s_inflight;
static uint32_t s_source_fps;
static uint32_t s_max_send_fps;
static uint32_t s_rate_accumulator;

typedef struct {
    uint8_t *jpeg;
    size_t len;
    uint32_t sequence;
    int64_t tick_us;
    int64_t cap_us;
    uint16_t width;
    uint16_t height;
    uint8_t pool_slot;
} queued_jpeg_t;

static void release_pool_slot(uint8_t slot)
{
    if (slot >= 2) return;
    taskENTER_CRITICAL(&s_pool_lock);
    s_pool_busy[slot] = false;
    taskEXIT_CRITICAL(&s_pool_lock);
}

static int acquire_pool_slot(void)
{
    int slot = -1;
    taskENTER_CRITICAL(&s_pool_lock);
    for (int i = 0; i < 2; ++i) {
        if (s_pool[i] && !s_pool_busy[i]) {
            s_pool_busy[i] = true;
            slot = i;
            break;
        }
    }
    taskEXIT_CRITICAL(&s_pool_lock);
    return slot;
}

static inline void put_u16le(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static inline void put_u32le(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
}

static inline void put_u64le(uint8_t *p, uint64_t v)
{
    for (int i = 0; i < 8; ++i) p[i] = (uint8_t)(v >> (8 * i));
}

void camera_udp_set_host(const char *ip)
{
    if (!ip) return;
    uint32_t address = inet_addr(ip);
    if (address == INADDR_NONE) {
        ESP_LOGW(TAG, "invalid collector IP %s", ip);
        return;
    }
    s_dst.sin_addr.s_addr = address;
    s_destination_set = true;
    ESP_LOGI(TAG, "SCF1 destination -> %s:%d", ip,
             CONFIG_FTMCS_CAMERA_UDP_PORT);
}

void camera_udp_set_rate_limit(uint32_t source_fps, uint32_t max_send_fps)
{
    s_source_fps = source_fps;
    s_max_send_fps = max_send_fps;
    s_rate_accumulator = source_fps > max_send_fps
        ? source_fps - max_send_fps : 0;
}

static bool send_jpeg_now(const queued_jpeg_t *frame)
{
    const uint8_t *jpeg = frame->jpeg;
    const size_t len = frame->len;
    size_t fragment_count_sz = (len + SCF1_PAYLOAD_LEN - 1) / SCF1_PAYLOAD_LEN;
    if (fragment_count_sz == 0 || fragment_count_sz > UINT16_MAX) return false;
    const uint16_t fragment_count = (uint16_t)fragment_count_sz;
    uint8_t datagram[SCF1_DATAGRAM_LEN];
    put_u32le(datagram + 0, SCF1_MAGIC);
    datagram[4] = SCF1_VERSION;
    datagram[5] = node_config_get_id();
    datagram[6] = SCF1_FLAG_JPEG | SCF1_FLAG_SYNCED;
    datagram[7] = SCF1_HEADER_LEN;
    put_u32le(datagram + 8, frame->sequence);
    put_u64le(datagram + 12, (uint64_t)frame->tick_us);
    put_u64le(datagram + 20, (uint64_t)frame->cap_us);
    put_u32le(datagram + 28, (uint32_t)len);
    put_u16le(datagram + 32, frame->width);
    put_u16le(datagram + 34, frame->height);
    put_u16le(datagram + 38, fragment_count);

    for (uint16_t index = 0; index < fragment_count; ++index) {
        size_t offset = (size_t)index * SCF1_PAYLOAD_LEN;
        size_t payload_len = len - offset;
        if (payload_len > SCF1_PAYLOAD_LEN) payload_len = SCF1_PAYLOAD_LEN;
        put_u16le(datagram + 36, index);
        memcpy(datagram + SCF1_HEADER_LEN, jpeg + offset, payload_len);
        int sent = sendto(s_sock, datagram, SCF1_HEADER_LEN + payload_len, 0,
                          (struct sockaddr *)&s_dst, sizeof(s_dst));
        if (sent != (int)(SCF1_HEADER_LEN + payload_len)) return false;
        if ((index & 3U) == 3U) taskYIELD();
    }
    return true;
}

static void sender_task(void *arg)
{
    (void)arg;
    while (s_running || (s_frame_q && uxQueueMessagesWaiting(s_frame_q))) {
        queued_jpeg_t frame = {0};
        if (xQueueReceive(s_frame_q, &frame, pdMS_TO_TICKS(100)) != pdTRUE) continue;
        s_inflight = 1;
        bool sent = s_running && send_jpeg_now(&frame);
        release_pool_slot(frame.pool_slot);
        s_inflight = 0;
        if (sent) s_sent_frames++;
        else s_dropped_frames++;
    }
    s_task = NULL;
    vTaskDelete(NULL);
}

static void destroy_queue(void)
{
    if (s_frame_q) {
        queued_jpeg_t pending = {0};
        while (xQueueReceive(s_frame_q, &pending, 0) == pdTRUE) {
            release_pool_slot(pending.pool_slot);
            s_dropped_frames++;
        }
        vQueueDelete(s_frame_q);
        s_frame_q = NULL;
    }
    for (int i = 0; i < 2; ++i) {
        free(s_pool[i]);
        s_pool[i] = NULL;
        s_pool_busy[i] = false;
    }
    s_pool_capacity = 0;
}

bool camera_udp_start(void)
{
    if (s_running || s_task) return true;
    uint32_t configured_address = s_destination_set
        ? s_dst.sin_addr.s_addr
        : inet_addr(CONFIG_FTMCS_TELEMETRY_UDP_HOST);
    memset(&s_dst, 0, sizeof(s_dst));
    s_dst.sin_family = AF_INET;
    s_dst.sin_port = htons(CONFIG_FTMCS_CAMERA_UDP_PORT);
    s_dst.sin_addr.s_addr = configured_address;

    s_sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s_sock < 0) {
        ESP_LOGE(TAG, "socket failed (errno=%d)", errno);
        return false;
    }
    int send_buffer = 48 * 1024;
    setsockopt(s_sock, SOL_SOCKET, SO_SNDBUF, &send_buffer,
               sizeof(send_buffer));
    /* Packetization is isolated from capture. Let lwIP wait briefly for its
     * Wi-Fi queue instead of dropping a complete JPEG on a transient pbuf
     * shortage; the one-deep producer queue still replaces stale frames if
     * this worker cannot sustain the offered rate. */
    struct timeval send_timeout = { .tv_sec = 0, .tv_usec = 10000 };
    setsockopt(s_sock, SOL_SOCKET, SO_SNDTIMEO, &send_timeout,
               sizeof(send_timeout));
    s_frame_q = xQueueCreate(1, sizeof(queued_jpeg_t));
    uint16_t width = 0, height = 0;
    camera_get_framesize(&width, &height);
    /* The camera driver's JPEG framebuffer is at most one byte per pixel.
     * Cap large preview modes to keep two latest-only copies within PSRAM;
     * unusually large JPEGs are dropped without delaying exposure timing. */
    s_pool_capacity = (size_t)width * height;
    if (s_pool_capacity > 256 * 1024) s_pool_capacity = 256 * 1024;
    for (int i = 0; i < 2; ++i) {
        s_pool[i] = heap_caps_malloc(s_pool_capacity,
                                     MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    }
    if (!s_frame_q || !s_pool[0] || !s_pool[1]) {
        ESP_LOGE(TAG, "failed to allocate latest-frame UDP queue (%u bytes)",
                 (unsigned)s_pool_capacity);
        destroy_queue();
        close(s_sock);
        s_sock = -1;
        return false;
    }
    s_sent_frames = 0;
    s_dropped_frames = 0;
    s_replaced_frames = 0;
    s_inflight = 0;
    s_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(sender_task, "cam_udp_tx", 4096,
                                            NULL, 3, &s_task,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create UDP sender task");
        s_running = false;
        destroy_queue();
        close(s_sock);
        s_sock = -1;
        return false;
    }
    ESP_LOGI(TAG, "SCF1 lossy UDP sender on port %d (payload=%u)",
             CONFIG_FTMCS_CAMERA_UDP_PORT, (unsigned)SCF1_PAYLOAD_LEN);
    return true;
}

void camera_udp_stop(void)
{
    s_running = false;
    for (int i = 0; i < 120 && s_task; ++i) vTaskDelay(pdMS_TO_TICKS(50));
    if (s_task) {
        ESP_LOGE(TAG, "UDP sender did not stop within 6 seconds; preserving resources");
        return;
    }
    if (s_sock >= 0) {
        close(s_sock);
        s_sock = -1;
    }
    destroy_queue();
    ESP_LOGI(TAG, "stopped: sent=%lu dropped=%lu replaced=%lu",
             (unsigned long)s_sent_frames,
             (unsigned long)s_dropped_frames,
             (unsigned long)s_replaced_frames);
}

bool camera_udp_running(void) { return s_running || s_task != NULL; }

bool camera_udp_send_jpeg(const uint8_t *jpeg, size_t len,
                          uint32_t sequence, int64_t tick_us, int64_t cap_us,
                          uint16_t width, uint16_t height)
{
    if (!s_running || !s_frame_q || !jpeg || len < 4 ||
        len > UINT32_MAX || len > s_pool_capacity ||
        jpeg[0] != 0xff || jpeg[1] != 0xd8 ||
        jpeg[len - 2] != 0xff || jpeg[len - 1] != 0xd9) {
        ++s_dropped_frames;
        return false;
    }
    /* Preserve the full synchronized capture/GPIO cadence while offering a
     * bounded, evenly spaced subset to one 2.4 GHz radio. Sending every 120
     * Hz JPEG produced ~74 complete FPS but filled Wi-Fi queues with partial
     * frames and starved control TCP. Rate limiting before fragmentation
     * spends bandwidth only on frames the host can actually reassemble. */
    if (s_source_fps > s_max_send_fps && s_max_send_fps > 0) {
        s_rate_accumulator += s_max_send_fps;
        if (s_rate_accumulator < s_source_fps) {
            s_dropped_frames++;
            return false;
        }
        s_rate_accumulator -= s_source_fps;
    }
    int slot = acquire_pool_slot();
    if (slot < 0) {
        queued_jpeg_t stale = {0};
        if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
            release_pool_slot(stale.pool_slot);
            s_replaced_frames++;
            slot = acquire_pool_slot();
        }
    }
    if (slot < 0) {
        s_dropped_frames++;
        return false;
    }
    memcpy(s_pool[slot], jpeg, len);
    queued_jpeg_t next = {
        .jpeg = s_pool[slot], .len = len, .sequence = sequence,
        .tick_us = tick_us, .cap_us = cap_us, .width = width,
        .height = height, .pool_slot = (uint8_t)slot,
    };
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) return true;
    queued_jpeg_t stale = {0};
    if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
        release_pool_slot(stale.pool_slot);
        s_replaced_frames++;
    }
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) return true;
    release_pool_slot((uint8_t)slot);
    s_dropped_frames++;
    return false;
}

void camera_udp_get_stats(camera_udp_stats_t *out)
{
    if (!out) return;
    *out = (camera_udp_stats_t) {
        .sent = s_sent_frames,
        .dropped = s_dropped_frames,
        .replaced = s_replaced_frames,
        .pending = s_frame_q ? (uint32_t)uxQueueMessagesWaiting(s_frame_q) : 0,
        .inflight = s_inflight,
    };
}
