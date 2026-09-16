/* camera_udp.c -- SCF1 synchronized camera-frame UDP sender. */
#include "camera_udp.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/task.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

#include "camera_capture.h"
#include "udp_send_retry.h"
#include "udp_byte_pacer.h"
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
static volatile uint32_t s_send_errors, s_stale_frames, s_oversize_frames;
static volatile int s_last_send_errno;
static volatile uint32_t s_send_retries, s_recovered_sends;
/* Mode-owned, volatile opt-in; immutable while sender runs. */
static bool s_raw_preview_no_replace;
static bool s_raw_preview_demand;
typedef struct {
    uint32_t skipped_before_copy, copied, replaced, queue_failed;
    uint64_t copied_bytes;
} admission_stats_t;
static admission_stats_t s_admission;
typedef struct { uint32_t samples, invalid; uint64_t total_us, max_us; } queue_age_stats_t;
static queue_age_stats_t s_queue_age;
static void record_queue_age(int64_t queued_us, int64_t now)
{
    taskENTER_CRITICAL(&s_pool_lock);
    if (queued_us < 0 || now < queued_us) ++s_queue_age.invalid;
    else {
        uint64_t age = (uint64_t)now - (uint64_t)queued_us;
        ++s_queue_age.samples;
        s_queue_age.total_us += age;
        if (age > s_queue_age.max_us) s_queue_age.max_us = age;
    }
    taskEXIT_CRITICAL(&s_pool_lock);
}
static void admission_count(unsigned event, size_t bytes)
{
    taskENTER_CRITICAL(&s_pool_lock);
    if (event == 0) ++s_admission.skipped_before_copy;
    if (event == 1) { ++s_admission.copied; s_admission.copied_bytes += bytes; }
    if (event == 2) ++s_admission.replaced;
    if (event == 3) ++s_admission.queue_failed;
    taskEXIT_CRITICAL(&s_pool_lock);
}
bool camera_udp_set_raw_preview_no_replace(bool enabled)
{
    /* Caller holds the mode owner and ordinary sensor mutation lease. */
    if (camera_udp_running() || (enabled && s_raw_preview_demand)) return false;
    s_raw_preview_no_replace = enabled;
    return true;
}
bool camera_udp_get_raw_preview_no_replace(void) { return s_raw_preview_no_replace; }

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
    int64_t queued_us;
    bool gray;
    uint64_t demand_generation, demand_ticket;
    int64_t demand_credit_us;
} queued_jpeg_t;

typedef struct {
    uint64_t generation, ticket, granted_ticket;
    bool active, credit, terminal_valid;
    int64_t credit_us, terminal_us;
    uint32_t consumed, skipped, final_grants, terminal_grants, refunds;
    queue_age_stats_t wait, idle;
} demand_state_t;
static demand_state_t s_demand;

bool camera_udp_set_raw_preview_demand(bool enabled)
{
    if (camera_udp_running() || (enabled && s_raw_preview_no_replace)) return false;
    s_raw_preview_demand = enabled;
    return true;
}
bool camera_udp_get_raw_preview_demand(void) { return s_raw_preview_demand; }

static void demand_age(queue_age_stats_t *out, int64_t start, int64_t now)
{
    if (start < 0 || now < start) { ++out->invalid; return; }
    uint64_t age = (uint64_t)now - (uint64_t)start;
    ++out->samples; out->total_us += age;
    if (age > out->max_us) out->max_us = age;
}
static bool demand_begin(int64_t now)
{
    taskENTER_CRITICAL(&s_pool_lock);
    if (s_demand.generation == UINT64_MAX) {
        taskEXIT_CRITICAL(&s_pool_lock); return false;
    }
    uint64_t generation = s_demand.generation + 1;
    s_demand = (demand_state_t){.generation=generation, .active=s_raw_preview_demand,
                              .credit=s_raw_preview_demand, .credit_us=now};
    taskEXIT_CRITICAL(&s_pool_lock); return true;
}
static void demand_close(void)
{
    taskENTER_CRITICAL(&s_pool_lock);
    s_demand.active = false; s_demand.credit = false;
    taskEXIT_CRITICAL(&s_pool_lock);
}
static int demand_reserve(queued_jpeg_t *tag, int64_t now)
{
    (void)now;
    int slot = -1;
    taskENTER_CRITICAL(&s_pool_lock);
    if (s_demand.active && s_running && s_demand.credit && s_demand.ticket != UINT64_MAX) {
        for (int i=0;i<2;i++) if (s_pool[i] && !s_pool_busy[i]) {
            slot=i; s_pool_busy[i]=true; s_demand.credit=false;
            ++s_demand.ticket; ++s_demand.consumed;
            tag->demand_generation=s_demand.generation; tag->demand_ticket=s_demand.ticket;
            tag->demand_credit_us=s_demand.credit_us; break;
        }
    }
    if (slot<0) ++s_demand.skipped;
    taskEXIT_CRITICAL(&s_pool_lock); return slot;
}
static void demand_grant(const queued_jpeg_t *frame, bool final, int64_t now)
{
    if (!frame->demand_ticket) return;
    taskENTER_CRITICAL(&s_pool_lock);
    if (s_demand.active && s_running && frame->demand_generation==s_demand.generation &&
        frame->demand_ticket==s_demand.ticket && s_demand.granted_ticket!=frame->demand_ticket) {
        s_demand.granted_ticket=frame->demand_ticket;
        s_demand.credit=true; s_demand.credit_us=now;
        if (final) ++s_demand.final_grants; else ++s_demand.terminal_grants;
    }
    taskEXIT_CRITICAL(&s_pool_lock);
}
static void demand_refund(const queued_jpeg_t *frame, int64_t now)
{
    if (!frame->demand_ticket) return;
    taskENTER_CRITICAL(&s_pool_lock);
    if (s_demand.active && s_running && frame->demand_generation==s_demand.generation &&
        frame->demand_ticket==s_demand.ticket && s_demand.granted_ticket!=frame->demand_ticket) {
        s_demand.granted_ticket=frame->demand_ticket;
        s_demand.credit=true; s_demand.credit_us=now; ++s_demand.refunds;
    }
    taskEXIT_CRITICAL(&s_pool_lock);
}
static bool demand_publish_allowed(const queued_jpeg_t *frame)
{
    if (!frame->demand_ticket) return true;
    taskENTER_CRITICAL(&s_pool_lock);
    bool ok=s_running && s_demand.active && frame->demand_generation==s_demand.generation;
    taskEXIT_CRITICAL(&s_pool_lock); return ok;
}
static void demand_queued(const queued_jpeg_t *frame, int64_t now)
{
    if (!frame->demand_ticket) return;
    taskENTER_CRITICAL(&s_pool_lock);
    if (frame->demand_generation==s_demand.generation)
        demand_age(&s_demand.wait,frame->demand_credit_us,now);
    taskEXIT_CRITICAL(&s_pool_lock);
}
static void demand_dequeued(const queued_jpeg_t *frame, int64_t now)
{
    if (!frame->demand_ticket) return;
    taskENTER_CRITICAL(&s_pool_lock);
    if (frame->demand_generation==s_demand.generation && s_demand.terminal_valid) {
        demand_age(&s_demand.idle,s_demand.terminal_us,now);
        s_demand.terminal_valid=false;
    }
    taskEXIT_CRITICAL(&s_pool_lock);
}
static void demand_terminal(const queued_jpeg_t *frame, int64_t now)
{
    if (!frame->demand_ticket) return;
    taskENTER_CRITICAL(&s_pool_lock);
    if (frame->demand_generation==s_demand.generation) {
        s_demand.terminal_us=now; s_demand.terminal_valid=true;
    }
    taskEXIT_CRITICAL(&s_pool_lock);
    demand_grant(frame,false,now);
}
static void demand_print_stats(void)
{
    demand_state_t v;
    taskENTER_CRITICAL(&s_pool_lock); v=s_demand; taskEXIT_CRITICAL(&s_pool_lock);
    printf("udp demand: enabled=%u active=%u credit=%u generation=%llu consumed=%lu skipped=%lu final_grants=%lu terminal_grants=%lu refunds=%lu\n",
           (unsigned)s_raw_preview_demand,(unsigned)v.active,(unsigned)v.credit,
           (unsigned long long)v.generation,(unsigned long)v.consumed,(unsigned long)v.skipped,
           (unsigned long)v.final_grants,(unsigned long)v.terminal_grants,(unsigned long)v.refunds);
    printf("udp demand_wait: samples=%lu total_us=%llu max_us=%llu invalid=%lu\n",
           (unsigned long)v.wait.samples,(unsigned long long)v.wait.total_us,
           (unsigned long long)v.wait.max_us,(unsigned long)v.wait.invalid);
    printf("udp sender_idle: samples=%lu total_us=%llu max_us=%llu invalid=%lu\n",
           (unsigned long)v.idle.samples,(unsigned long long)v.idle.total_us,
           (unsigned long long)v.idle.max_us,(unsigned long)v.idle.invalid);
}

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

static uint32_t s_pacing_bytes_per_second = 1000000;
static uint32_t s_pacing_burst = 4;
static unsigned s_pacer_policy, s_retry_limit = 4;
static unsigned s_backoff_cap_ms = 128;
static udp_byte_pacer_t s_byte_pacer;
bool camera_udp_set_pacer(unsigned policy)
{
    if (camera_udp_running() || policy > 1) return false;
    s_pacer_policy = policy;
    return true;
}
bool camera_udp_set_retry_limit(unsigned limit)
{
    if (camera_udp_running() || limit > 8) return false;
    s_retry_limit = limit;
    return true;
}
bool camera_udp_set_backoff_cap(unsigned milliseconds)
{
    if (camera_udp_running() || (milliseconds != 4 && milliseconds != 8 &&
        milliseconds != 16 && milliseconds != 128)) return false;
    s_backoff_cap_ms = milliseconds;
    return true;
}
bool camera_udp_set_pacing(uint32_t kbps, uint32_t burst)
{
    if (camera_udp_running() || kbps < 100 || kbps > 5000 || burst < 1 || burst > 16) return false;
    s_pacing_bytes_per_second = kbps * 1000;
    s_pacing_burst = burst;
    return true;
}

typedef struct {
    const uint8_t *data;
    size_t len;
    int64_t queued_us;
    bool socket_failed;
} datagram_send_t;

static bool attempt_datagram(void *context, bool *retryable)
{
    datagram_send_t *send = context;
    send->socket_failed = false;
    if (!s_running) return false;
    if (s_pacer_policy == 1) {
        for (;;) {
            if (!s_running) return false;
            int64_t now = esp_timer_get_time();
            if (now - send->queued_us > 500000) {
                ++s_stale_frames;
                return false;
            }
            uint32_t wait = udp_byte_pacer_wait_us(&s_byte_pacer, now, (uint32_t)send->len);
            if (!wait) break;
            if (wait == UINT32_MAX) return false;
            uint32_t ms = (wait + 999) / 1000;
            if (ms > 10) ms = 10;
            TickType_t ticks = pdMS_TO_TICKS(ms);
            vTaskDelay(ticks ? ticks : 1);
        }
    }
    if (esp_timer_get_time() - send->queued_us > 500000) {
        ++s_stale_frames;
        return false;
    }
    int sent = sendto(s_sock, send->data, send->len, 0,
                      (struct sockaddr *)&s_dst, sizeof(s_dst));
    if (sent == (int)send->len) {
        if (s_pacer_policy == 1)
            (void)udp_byte_pacer_consume(&s_byte_pacer, esp_timer_get_time(), (uint32_t)send->len);
        return true;
    }
    send->socket_failed = true;
    s_last_send_errno = sent < 0 ? errno : 0;
    *retryable = sent < 0 && (s_last_send_errno == ENOMEM ||
                  s_last_send_errno == ENOBUFS || s_last_send_errno == EAGAIN);
    return false;
}

static bool pause_datagram(void *context, unsigned ms)
{
    datagram_send_t *send = context;
    if (!s_running) { send->socket_failed = false; return false; }
    vTaskDelay(pdMS_TO_TICKS(ms) ? pdMS_TO_TICKS(ms) : 1);
    if (esp_timer_get_time() - send->queued_us > 500000) {
        send->socket_failed = false;
        ++s_stale_frames;
        return false;
    }
    if (!s_running) { send->socket_failed = false; return false; }
    return true;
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
    datagram[6] = (frame->gray ? SCF1_FLAG_Y8 : SCF1_FLAG_JPEG) | (frame->tick_us > 0 ? SCF1_FLAG_SYNCED : 0);
    datagram[7] = SCF1_HEADER_LEN;
    put_u32le(datagram + 8, frame->sequence);
    put_u64le(datagram + 12, (uint64_t)frame->tick_us);
    put_u64le(datagram + 20, (uint64_t)frame->cap_us);
    put_u32le(datagram + 28, (uint32_t)len);
    put_u16le(datagram + 32, frame->width);
    put_u16le(datagram + 34, frame->height);
    put_u16le(datagram + 38, fragment_count);

    /* Bound offered video load by the configured per-node budget.
     * Small fragment bursts allow Wi-Fi aggregation without
     * queuing multiple old video frames. There are no frame retransmits. */
    const int64_t started_us = esp_timer_get_time();
    const uint32_t bytes_per_second = s_pacing_bytes_per_second;
    size_t paced_bytes = 0;
    for (uint16_t index = 0; index < fragment_count; ++index) {
        if (!s_running) return false;
        if (esp_timer_get_time() - frame->queued_us > 500000) {
            ++s_stale_frames;
            return false;
        }
        size_t offset = (size_t)index * SCF1_PAYLOAD_LEN;
        size_t payload_len = len - offset;
        if (payload_len > SCF1_PAYLOAD_LEN) payload_len = SCF1_PAYLOAD_LEN;
        put_u16le(datagram + 36, index);
        memcpy(datagram + SCF1_HEADER_LEN, jpeg + offset, payload_len);
        datagram_send_t send = {.data=datagram, .len=SCF1_HEADER_LEN+payload_len,
                                .queued_us=frame->queued_us};
        unsigned retries;
        bool accepted = udp_send_retry_policy(&send, attempt_datagram, pause_datagram,
                                              &retries, s_retry_limit, s_backoff_cap_ms);
        s_send_retries += retries;
        if (!accepted) {
            if (send.socket_failed) ++s_send_errors;
            return false;
        }
        if (retries) ++s_recovered_sends;
        if (index + 1U == fragment_count)
            demand_grant(frame, true, esp_timer_get_time());
        paced_bytes += SCF1_HEADER_LEN + payload_len;
        /* Charge the final partial burst too. Otherwise small frames bypass
         * the limit and each larger frame gets a free tail of up to burst-1
         * packets, exceeding the intended multi-node load budget. */
        if (s_pacer_policy == 0 && ((index + 1U) % s_pacing_burst == 0U || index + 1U == fragment_count)) {
            int64_t wait_us = started_us + (int64_t)paced_bytes * 1000000 / bytes_per_second - esp_timer_get_time();
            if (wait_us > 1000) vTaskDelay(pdMS_TO_TICKS((wait_us + 999) / 1000));
            else taskYIELD();
        }
    }
    return true;
}

static void sender_task(void *arg)
{
    (void)arg;
    (void)udp_byte_pacer_init(&s_byte_pacer, s_pacing_bytes_per_second,
                            s_pacing_burst, SCF1_DATAGRAM_LEN, esp_timer_get_time());
    while (s_running || (s_frame_q && uxQueueMessagesWaiting(s_frame_q))) {
        queued_jpeg_t frame = {0};
        if (xQueueReceive(s_frame_q, &frame, pdMS_TO_TICKS(100)) != pdTRUE) continue;
        record_queue_age(frame.queued_us, esp_timer_get_time());
        demand_dequeued(&frame, esp_timer_get_time());
        s_inflight = 1;
        bool sent = s_running && send_jpeg_now(&frame);
        release_pool_slot(frame.pool_slot);
        demand_terminal(&frame, esp_timer_get_time());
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
    taskENTER_CRITICAL(&s_pool_lock);
    s_admission = (admission_stats_t){0};
    s_queue_age = (queue_age_stats_t){0};
    taskEXIT_CRITICAL(&s_pool_lock);
    s_sent_frames = 0;
    s_dropped_frames = 0;
    s_replaced_frames = 0;
    s_send_errors = s_stale_frames = s_oversize_frames = 0;
    s_last_send_errno = 0;
    s_send_retries = s_recovered_sends = 0;
    s_inflight = 0;
    if (!demand_begin(esp_timer_get_time())) {
        destroy_queue(); close(s_sock); s_sock = -1; return false;
    }
    s_running = true;
    BaseType_t ok = xTaskCreatePinnedToCore(sender_task, "cam_udp_tx", 4096,
                                            NULL, 3, &s_task,
                                            FTMCS_CONTROL_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create UDP sender task");
        demand_close();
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
    demand_close();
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

static bool queue_frame(const uint8_t *jpeg, size_t len,
                          uint32_t sequence, int64_t tick_us, int64_t cap_us,
                          uint16_t width, uint16_t height, bool gray, bool replace_pending, bool demand)
{
    if (len > s_pool_capacity) ++s_oversize_frames;
    if (!s_running || !s_frame_q || !jpeg || len < 4 ||
        len > UINT32_MAX || len > s_pool_capacity ||
        (gray ? len != (size_t)width * height :
        (jpeg[0] != 0xff || jpeg[1] != 0xd8 ||
        jpeg[len - 2] != 0xff || jpeg[len - 1] != 0xd9))) {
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
    queued_jpeg_t demand_tag = {0};
    int slot = demand ? demand_reserve(&demand_tag, esp_timer_get_time()) : acquire_pool_slot();
    if (slot < 0 && !replace_pending) {
        admission_count(0, 0);
        ++s_dropped_frames;
        return false;
    }
    if (slot < 0) {
        queued_jpeg_t stale = {0};
        if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
            release_pool_slot(stale.pool_slot);
            s_replaced_frames++;
            admission_count(2, 0);
            slot = acquire_pool_slot();
        }
    }
    if (slot < 0) {
        s_dropped_frames++;
        return false;
    }
    memcpy(s_pool[slot], jpeg, len);
    admission_count(1, len);
    queued_jpeg_t next = {
        .jpeg = s_pool[slot], .len = len, .sequence = sequence,
        .tick_us = tick_us, .cap_us = cap_us, .width = width,
        .height = height, .pool_slot = (uint8_t)slot,
        .queued_us = esp_timer_get_time(),
        .gray = gray,
        .demand_generation = demand_tag.demand_generation,
        .demand_ticket = demand_tag.demand_ticket,
        .demand_credit_us = demand_tag.demand_credit_us,
    };
    if (!demand_publish_allowed(&next)) {
        release_pool_slot((uint8_t)slot); ++s_dropped_frames; return false;
    }
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) {
        demand_queued(&next, esp_timer_get_time());
        return true;
    }
    if (!replace_pending) {
        release_pool_slot((uint8_t)slot);
        demand_refund(&next, esp_timer_get_time());
        admission_count(3, 0);
        ++s_dropped_frames;
        return false;
    }
    queued_jpeg_t stale = {0};
    if (xQueueReceive(s_frame_q, &stale, 0) == pdTRUE) {
        release_pool_slot(stale.pool_slot);
        s_replaced_frames++;
            admission_count(2, 0);
    }
    if (xQueueSend(s_frame_q, &next, 0) == pdTRUE) return true;
    release_pool_slot((uint8_t)slot);
    s_dropped_frames++;
    return false;
}

bool camera_udp_send_jpeg(const uint8_t *jpeg, size_t len, uint32_t sequence,
                          int64_t tick_us, int64_t cap_us, uint16_t width, uint16_t height)
{
    return queue_frame(jpeg, len, sequence, tick_us, cap_us, width, height, false, true, false);
}

bool camera_udp_send_gray(const uint8_t *gray, size_t len, uint32_t sequence,
                          int64_t cap_us, uint16_t width, uint16_t height)
{
    return queue_frame(gray, len, sequence, 0, cap_us, width, height, true, true, false);
}

bool camera_udp_send_gray_preview(const uint8_t *gray, size_t len,
                                  uint32_t sequence, int64_t cap_us,
                                  uint16_t width, uint16_t height)
{
    /* Only the free-preview consumer uses this entry point. */
    if (width != 320 || height != 240) return false;
    return queue_frame(gray, len, sequence, 0, cap_us, width, height, true,
                       !s_raw_preview_no_replace && !s_raw_preview_demand, s_raw_preview_demand);
}

void camera_udp_print_stats(void)
{
    demand_print_stats();
    admission_stats_t admission;
    queue_age_stats_t queue_age;
    taskENTER_CRITICAL(&s_pool_lock);
    admission = s_admission;
    queue_age = s_queue_age;
    taskEXIT_CRITICAL(&s_pool_lock);
    printf("udp queue_age: samples=%lu total_us=%llu max_us=%llu invalid=%lu\n",
           (unsigned long)queue_age.samples, (unsigned long long)queue_age.total_us,
           (unsigned long long)queue_age.max_us, (unsigned long)queue_age.invalid);
    printf("udp admission: no_replace=%u skipped_before_copy=%lu copied=%lu copied_bytes=%llu replaced=%lu queue_failed=%lu\n",
           (unsigned)s_raw_preview_no_replace, (unsigned long)admission.skipped_before_copy,
           (unsigned long)admission.copied, (unsigned long long)admission.copied_bytes,
           (unsigned long)admission.replaced, (unsigned long)admission.queue_failed);
    printf("udp policy: pacer=%u retry_limit=%u backoff_cap_ms=%u\n",
           s_pacer_policy, s_retry_limit, s_backoff_cap_ms);
    printf("udp budget: bytes_per_second=%lu burst=%lu send_errors=%lu last_errno=%d stale_frames=%lu oversize_frames=%lu send_retries=%lu recovered_sends=%lu\n",
           (unsigned long)s_pacing_bytes_per_second, (unsigned long)s_pacing_burst,
           (unsigned long)s_send_errors, s_last_send_errno,
           (unsigned long)s_stale_frames, (unsigned long)s_oversize_frames,
           (unsigned long)s_send_retries, (unsigned long)s_recovered_sends);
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
