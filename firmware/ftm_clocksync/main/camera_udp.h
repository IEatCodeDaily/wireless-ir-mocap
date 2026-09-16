/*
 * camera_udp.h -- lossy synchronized MJPEG transport for preview experiments.
 *
 * Every JPEG is split into independent MTU-safe UDP datagrams. There is no
 * acknowledgement or retransmission of accepted datagrams. Transient local
 * send-buffer exhaustion gets bounded retries before acceptance; the host
 * either reassembles every fragment for a sequence or drops the whole frame.
 */
#ifndef CAMERA_UDP_H
#define CAMERA_UDP_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SCF1_MAGIC          0x31464353u /* "SCF1" little-endian */
#define SCF1_VERSION        1u
#define SCF1_HEADER_LEN     40u
#define SCF1_DATAGRAM_LEN   1200u
#define SCF1_PAYLOAD_LEN    (SCF1_DATAGRAM_LEN - SCF1_HEADER_LEN)
#define SCF1_FLAG_JPEG      0x01u
#define SCF1_FLAG_SYNCED    0x02u
#define SCF1_FLAG_Y8        0x04u

bool camera_udp_set_raw_preview_demand(bool enabled);
bool camera_udp_get_raw_preview_demand(void);
bool camera_udp_set_raw_preview_no_replace(bool enabled);
bool camera_udp_get_raw_preview_no_replace(void);
bool camera_udp_send_gray_preview(const uint8_t *gray, size_t len,
                                 uint32_t sequence, int64_t cap_us,
                                 uint16_t width, uint16_t height);
bool camera_udp_start(void);
void camera_udp_stop(void);
bool camera_udp_running(void);
void camera_udp_set_host(const char *ip);
bool camera_udp_set_pacing(uint32_t kbps, uint32_t burst);
bool camera_udp_set_pacer(unsigned policy);
bool camera_udp_set_retry_limit(unsigned limit);
bool camera_udp_set_backoff_cap(unsigned milliseconds);
void camera_udp_set_rate_limit(uint32_t source_fps, uint32_t max_send_fps);

bool camera_udp_send_jpeg(const uint8_t *jpeg, size_t len,
                          uint32_t sequence, int64_t tick_us, int64_t cap_us,
                          uint16_t width, uint16_t height);
bool camera_udp_send_gray(const uint8_t *gray, size_t len,
                          uint32_t sequence, int64_t cap_us,
                          uint16_t width, uint16_t height);

typedef struct {
    uint32_t sent;
    uint32_t dropped;
    uint32_t replaced;
    uint32_t pending;
    uint32_t inflight;
} camera_udp_stats_t;

void camera_udp_get_stats(camera_udp_stats_t *out);
void camera_udp_print_stats(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMERA_UDP_H */
