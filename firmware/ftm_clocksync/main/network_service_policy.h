/* Pure lifecycle policy shared with host fault tests. One supervisor owns it. */
#ifndef FTMCS_NETWORK_SERVICE_POLICY_H
#define FTMCS_NETWORK_SERVICE_POLICY_H
#include <stdbool.h>
#include <stdint.h>
typedef struct {
    int64_t retry_at_us;
    int64_t ready_since_us;
    uint32_t generation;
    bool timing_ready;
    bool confirmed;
} network_service_policy_t;
/* Generation changes include brief outages that occur entirely between polls. */
static inline bool network_policy_update(network_service_policy_t *p, int64_t now,
                                         bool usable, uint32_t generation, bool all_ready)
{
    if (!usable || !all_ready || generation != p->generation) {
        p->timing_ready = false;
    }
    p->generation = generation;
    if (usable && all_ready && !p->timing_ready) {
        p->ready_since_us = now;
        p->timing_ready = true;
    }
    return !p->confirmed && p->timing_ready && now >= p->ready_since_us &&
           now - p->ready_since_us >= 15000000;
}
static inline bool network_policy_attempt(network_service_policy_t *p, int64_t now, bool usable)
{
    if (!usable || now < p->retry_at_us) return false;
    p->retry_at_us = now + 1000000;
    return true;
}
#endif
