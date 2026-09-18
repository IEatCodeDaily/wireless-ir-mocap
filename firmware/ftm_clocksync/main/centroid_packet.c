/*
 * centroid_packet.c -- see centroid_packet.h.
 *
 * Pack + send the IRP1 datagram. Little-endian throughout (native on Xtensa).
 */
#include "centroid_packet.h"

#include <string.h>
#include <errno.h>

#include "esp_log.h"
#include "esp_random.h"
#include "esp_timer.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

static const char *TAG = "centroid_pkt";

static int               s_sock = -1;
static struct sockaddr_in s_dst;
static uint8_t            s_camera_id = 0;
static uint32_t           s_seq = 0;
static uint32_t           s_boot_nonce = 0;

void centroid_packet_init(uint8_t camera_id)
{
    s_camera_id = camera_id;
    if (s_boot_nonce == 0) {
        s_boot_nonce = esp_random();
        if (s_boot_nonce == 0) s_boot_nonce = 1;
    }
    s_dst.sin_family = AF_INET;
    s_dst.sin_port = htons(CONFIG_FTMCS_TELEMETRY_UDP_PORT);
    s_dst.sin_addr.s_addr = inet_addr(CONFIG_FTMCS_TELEMETRY_UDP_HOST);

    s_sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s_sock < 0) {
        ESP_LOGW(TAG, "socket() failed (errno=%d); centroid UDP disabled", errno);
        return;
    }
    int nb = 1;
    ioctl(s_sock, FIONBIO, &nb);   /* non-blocking: never stall the detector */
    ESP_LOGI(TAG, "IRP1 centroid packets -> %s:%d (cam=%u)",
             CONFIG_FTMCS_TELEMETRY_UDP_HOST, CONFIG_FTMCS_TELEMETRY_UDP_PORT, camera_id);
}

void centroid_packet_set_host(const char *ip)
{
    if (s_sock < 0 || !ip) return;
    s_dst.sin_addr.s_addr = inet_addr(ip);
    ESP_LOGI(TAG, "re-targeted -> %s:%d", ip, CONFIG_FTMCS_TELEMETRY_UDP_PORT);
}

static inline void put_u16le(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}
static inline void put_u32le(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16); p[3] = (uint8_t)(v >> 24);
}
static inline void put_u64le(uint8_t *p, uint64_t v)
{
    for (int i = 0; i < 8; i++) p[i] = (uint8_t)(v >> (8 * i));
}

bool centroid_packet_send(const centroid_t *centroids, int count,
                          uint8_t flags,
                          uint64_t capture_us,
                          uint16_t frame_ready_us, uint16_t preprocess_us,
                          uint16_t detection_us,
                          uint16_t clock_rev, uint16_t clock_uncertainty_us,
                          uint32_t row_period_ns)
{
    if (s_sock < 0) return false;
    if (count > IRP1_MAX_MARKERS) count = IRP1_MAX_MARKERS;

    /* Stack buffer: header + up to 31 markers. */
    uint8_t buf[IRP1_HEADER_LEN + IRP1_MAX_MARKERS * IRP1_MARKER_LEN];
    uint8_t *p = buf;

    put_u32le(p, IRP1_MAGIC);                       p += 4;
    *p++ = IRP1_VERSION;
    *p++ = s_camera_id;
    *p++ = flags;
    *p++ = (uint8_t)count;
    put_u32le(p, s_seq++);                          p += 4;
    put_u64le(p, capture_us);                       p += 8;
    put_u16le(p, frame_ready_us);                   p += 2;
    put_u16le(p, detection_us);                     p += 2;
    put_u16le(p, preprocess_us);                     /* JPEG decode + RGB->Y */
    p += 2;
    put_u16le(p, clock_rev);                        p += 2;
    put_u16le(p, clock_uncertainty_us);             p += 2;
    put_u32le(p, s_boot_nonce);                     /* sender boot identity */
    p += 4;
    put_u32le(p, row_period_ns);                    /* rolling-shutter row time */
    p += 4;

    for (int i = 0; i < count; i++) {
        put_u16le(p, centroids[i].x_q4);            p += 2;
        put_u16le(p, centroids[i].y_q4);            p += 2;
        put_u16le(p, centroids[i].area);            p += 2;
        *p++ = centroids[i].peak_luma;
        *p++ = centroids[i].flags;
    }

    size_t total = (size_t)(p - buf);
    int sent = sendto(s_sock, buf, total, 0,
                      (struct sockaddr *)&s_dst, sizeof(s_dst));
    return sent == (int)total;
}
