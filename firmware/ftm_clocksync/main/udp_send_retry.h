#ifndef UDP_SEND_RETRY_H
#define UDP_SEND_RETRY_H
#include <stdbool.h>
/* Only the adapter may classify an unaccepted datagram as retryable. A
 * successful send is never repeated. The pause callback enforces stop/age. */
static inline bool udp_send_retry_policy(void *context,
                                 bool (*attempt)(void *, bool *),
                                 bool (*pause_ms)(void *, unsigned),
                                 unsigned *retries, unsigned limit, unsigned backoff_cap_ms)
{
    *retries = 0;
    if (limit > 8 || !backoff_cap_ms || backoff_cap_ms > 128) return false;
    for (unsigned n = 0; ; ++n) {
        bool retryable = false;
        if (attempt(context, &retryable)) return true;
        if (!retryable || n == limit) return false;
        unsigned delay = 1U << n;
        if (delay > backoff_cap_ms) delay = backoff_cap_ms;
        if (!pause_ms(context, delay)) return false;
        ++*retries;
    }
}
static inline bool udp_send_retry_limit(void *context,
                                 bool (*attempt)(void *, bool *),
                                 bool (*pause_ms)(void *, unsigned),
                                 unsigned *retries, unsigned limit)
{
    return udp_send_retry_policy(context, attempt, pause_ms, retries, limit, 128);
}
static inline bool udp_send_retry(void *context,
                                 bool (*attempt)(void *, bool *),
                                 bool (*pause_ms)(void *, unsigned),
                                 unsigned *retries)
{
    return udp_send_retry_limit(context, attempt, pause_ms, retries, 4);
}
#endif
