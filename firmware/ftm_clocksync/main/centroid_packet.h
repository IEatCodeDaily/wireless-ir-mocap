/*
 * centroid_packet.h -- IRP1 wire protocol (one UDP datagram per frame).
 *
 * From ESP32_S3_LOW_LATENCY_MARKER_PIPELINE.md "Wire protocol":
 *
 *   Header (38 bytes):
 *     magic "IRP1"           uint32  4
 *     protocol version       uint8   1
 *     camera id              uint8   1
 *     flags                  uint8   1
 *     marker count           uint8   1
 *     sequence               uint32  4
 *     capture timestamp      uint64  8   (hub-clock us, row 0 of this frame)
 *     frame-ready delta      uint16  2   (us)
 *     detection delta        uint16  2   (us)
 *     transmit-enqueue delta uint16  2   (us)
 *     clock-model revision   uint16  2
 *     clock uncertainty      uint16  2   (us)
 *     boot nonce             uint32  4  (random, stable until reboot)
 *     row period             uint32  4   (ns; 0 = unknown)
 *
 * The sensor is rolling shutter: row r is exposed `r * row_period` after
 * row 0, so a marker's own capture instant is capture_timestamp +
 * y_px * row_period. At VGA that spread is ~12 ms across the frame -
 * comparable to the host's whole 20 ms sync window - so the consumer must
 * apply it before grouping observations from different cameras.
 *
 *   Each marker (8 bytes):
 *     x centroid (1/16 px)   uint16  2
 *     y centroid (1/16 px)   uint16  2
 *     component area         uint16  2
 *     peak intensity         uint8   1
 *     flags/confidence       uint8   1
 *
 * ~15 markers ~= 152 bytes. One UDP datagram per frame.
 */
#ifndef CENTROID_PACKET_H
#define CENTROID_PACKET_H

#include <stdint.h>

#include "centroid_detector.h"

#ifdef __cplusplus
extern "C" {
#endif

#define IRP1_MAGIC          0x31505249u   /* 'IRP1' little-endian */
#define IRP1_VERSION        2
#define IRP1_HEADER_LEN     38
#define IRP1_MARKER_LEN     8
#define IRP1_MAX_MARKERS    31            /* keeps a datagram < 280 bytes */
#define IRP1_FLAG_CLOCK_VALID 0x01U

/* Open the UDP socket to the configured PC collector (CONFIG_FTMCS_TELEMETRY_UDP_HOST:PORT). */
void centroid_packet_init(uint8_t camera_id);

/* Re-target the UDP destination at runtime (e.g. after learning the PC's IP
 * on the joined subnet). No-op if the socket isn't open. */
void centroid_packet_set_host(const char *ip);

/* Build + enqueue one IRP1 datagram. False means the non-blocking socket
 * rejected/dropped it; tracking must count that separately from detection. */
bool centroid_packet_send(const centroid_t *centroids, int count,
                          uint8_t flags,
                          uint64_t capture_us,
                          uint16_t frame_ready_us, uint16_t preprocess_us,
                          uint16_t detection_us,
                          uint16_t clock_rev, uint16_t clock_uncertainty_us,
                          uint32_t row_period_ns);

#ifdef __cplusplus
}
#endif
#endif /* CENTROID_PACKET_H */
