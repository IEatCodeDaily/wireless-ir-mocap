/* Pure clock-domain arithmetic, also exercised by host tests. */
#pragma once
#include <stdint.h>

/* FTM over-the-air timestamps carry 48 picosecond bits (281.474976710656 s).
 * A coarse, recent peer epoch selects the cycle; it does NOT set fine timing. */
static inline uint64_t strobe_ftm_extend(uint64_t raw_ps, uint64_t anchor_ps)
{
    /* FTM picosecond stamps are the 32-bit MAC microsecond counter times 1e6,
     * so they wrap every 2^32 us (71.6 min), not at 2^48 ps. Measured: raw
     * t2 = 788084917778125 exceeds 2^48. With a 2^48 period every node past
     * 71.6 min of uptime was off by (2^32*1e6) mod 2^48 = 72.84 s, which the
     * staleness guard rejected, so tracking and sync capture went silent on
     * every non-reference node. */
    const uint64_t period=(1ULL<<32)*1000000ULL;
    uint64_t delta=((raw_ps%period)+period-(anchor_ps%period))%period;
    int64_t signed_delta=delta<(period>>1)?(int64_t)delta:(int64_t)delta-(int64_t)period;
    return (uint64_t)((int64_t)anchor_ps+signed_delta);
}

/* Extend a 32-bit Wi-Fi MAC microsecond counter near a recent 64-bit anchor.
 * The anchor must be within 2^31 us (35.8 minutes) of the counter reading. */
static inline int64_t strobe_mac_extend(uint32_t raw, uint64_t anchor_us)
{
    uint32_t delta = raw - (uint32_t)anchor_us;
    int64_t signed_delta = delta < 0x80000000U ? (int64_t)delta
                                             : (int64_t)delta - 0x100000000LL;
    return (int64_t)anchor_us + signed_delta;
}

/* Translate timestamps between a contemporaneously paired Wi-Fi MAC clock and
 * esp_timer. The offset is local to the pair; durations and rollover survive. */
static inline int64_t strobe_timer_to_mac(int64_t timer_value_us,
                                          int64_t paired_mac_us,
                                          int64_t paired_timer_us)
{
    return paired_mac_us + (timer_value_us - paired_timer_us);
}

static inline int64_t strobe_mac_to_timer(int64_t mac_value_us,
                                          int64_t paired_mac_us,
                                          int64_t paired_timer_us)
{
    return paired_timer_us + (mac_value_us - paired_mac_us);
}

static inline uint64_t strobe_model_to_hub_ps(uint64_t local_ps,
                                               double slope, double offset_ps)
{
    return (uint64_t)(slope * (double)local_ps + offset_ps);
}

static inline uint64_t strobe_model_to_local_ps(uint64_t hub_ps,
                                                 double slope, double offset_ps)
{
    return (uint64_t)(((double)hub_ps - offset_ps) / slope);
}

/* Production tracking conversions: camera stamps/deadlines are esp_timer,
 * while the affine model's local coordinate is the paired Wi-Fi MAC clock. */
static inline uint64_t strobe_capture_timer_to_hub_us(
    int64_t capture_timer_us, int64_t paired_mac_us, int64_t paired_timer_us,
    double slope, double offset_ps)
{
    int64_t capture_mac_us = strobe_timer_to_mac(
        capture_timer_us, paired_mac_us, paired_timer_us);
    return strobe_model_to_hub_ps((uint64_t)capture_mac_us * 1000000ULL,
                                  slope, offset_ps) / 1000000ULL;
}

static inline int64_t strobe_hub_to_timer_us(
    uint64_t hub_ps, int64_t paired_mac_us, int64_t paired_timer_us,
    double slope, double offset_ps)
{
    int64_t mac_us = (int64_t)(strobe_model_to_local_ps(
        hub_ps, slope, offset_ps) / 1000000ULL);
    return strobe_mac_to_timer(mac_us, paired_mac_us, paired_timer_us);
}
