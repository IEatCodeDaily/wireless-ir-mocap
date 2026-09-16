#ifndef UDP_BYTE_PACER_H
#define UDP_BYTE_PACER_H
#include <stdbool.h>
#include <stdint.h>
#include <limits.h>

/* Sender-task owned token bucket. Credits use byte-microseconds so fractional
 * packet intervals survive RTOS tick rounding. Never reset at frame boundaries. */
typedef struct {
    uint32_t bytes_per_second;
    uint64_t capacity_q, credit_q;
    int64_t last_us;
} udp_byte_pacer_t;

static inline bool udp_byte_pacer_init(udp_byte_pacer_t *p, uint32_t rate,
                                     uint32_t burst, uint32_t packet_bytes,
                                     int64_t now_us)
{
    *p = (udp_byte_pacer_t){0};
    if (!rate || !burst || !packet_bytes ||
        (uint64_t)burst * packet_bytes > UINT32_MAX) return false;
    p->bytes_per_second = rate;
    p->capacity_q = (uint64_t)burst * packet_bytes * 1000000;
    p->credit_q = p->capacity_q;
    p->last_us = now_us;
    return true;
}

static inline void udp_byte_pacer_refill(udp_byte_pacer_t *p, int64_t now_us)
{
    if (now_us <= p->last_us) return;
    uint64_t elapsed = (uint64_t)now_us - (uint64_t)p->last_us;
    uint64_t missing = p->capacity_q - p->credit_q;
    /* Compare before multiplication, including after arbitrarily long idle. */
    if (elapsed >= (missing + p->bytes_per_second - 1) / p->bytes_per_second)
        p->credit_q = p->capacity_q;
    else
        p->credit_q += elapsed * p->bytes_per_second;
    p->last_us = now_us;
}

static inline uint32_t udp_byte_pacer_wait_us(udp_byte_pacer_t *p,
                                             int64_t now_us, uint32_t bytes)
{
    uint64_t needed = (uint64_t)bytes * 1000000;
    if (!p->bytes_per_second || needed > p->capacity_q) return UINT32_MAX;
    udp_byte_pacer_refill(p, now_us);
    if (needed <= p->credit_q) return 0;
    uint64_t wait = (needed - p->credit_q + p->bytes_per_second - 1) / p->bytes_per_second;
    return wait > UINT32_MAX ? UINT32_MAX : (uint32_t)wait;
}

static inline bool udp_byte_pacer_consume(udp_byte_pacer_t *p,
                                         int64_t now_us, uint32_t bytes)
{
    if (udp_byte_pacer_wait_us(p, now_us, bytes)) return false;
    p->credit_q -= (uint64_t)bytes * 1000000;
    return true;
}
#endif
