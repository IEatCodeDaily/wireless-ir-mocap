/* Pure clock-domain arithmetic, also exercised by host tests. */
#pragma once
#include <stdint.h>

/* FTM picosecond stamps are the 32-bit MAC microsecond counter times 1e6,
 * which wraps every P = 2^32 us (71.6 min). The responder's t1/t4 are
 * additionally cut to the 48-bit over-the-air field, so they also wrap every
 * 2^48 ps (281.47 s):
 *   local  t2/t3: raw = t mod P              (measured raw t2 = 788084917778125 > 2^48)
 *   remote t1/t4: raw = (t mod P) mod 2^48   (measured raw t1 = 252005508456531
 *                                             with the responder at 9123.4 s)
 * Extending t1 by P alone put it exactly 2^48 ps (281.47 s) early for about
 * 281 s in every P cycle whenever (t mod P) >= 2^48: every initiator fitted a
 * model 281 s off at the same moment and the whole fleet's capture stamps
 * jumped together (the shared all-camera stall). Candidates of the form
 * k*P + j*2^48 + raw (j*2^48 + raw < P) cover both encodings; the one nearest
 * the anchor wins. The anchor only needs to be within +-140 s: a coarse, recent
 * epoch selects the cycle; it does NOT set fine timing. */
static inline uint64_t strobe_ftm_extend(uint64_t raw_ps, uint64_t anchor_ps)
{
    const int64_t period=(int64_t)((1ULL<<32)*1000000ULL), air=(int64_t)(1ULL<<48);
    const int64_t anchor=(int64_t)anchor_ps, base=anchor-anchor%period;
    int64_t best=(int64_t)raw_ps, best_dist=INT64_MAX;
    for (int64_t k=-1; k<=1; ++k)
        for (int64_t low=(int64_t)(raw_ps%(uint64_t)period); low<period; low+=air) {
            int64_t v=base+k*period+low, d=v>anchor ? v-anchor : anchor-v;
            if (v>=0 && d<best_dist) { best=v; best_dist=d; }
            if (raw_ps>=(uint64_t)air) break;  /* >= 2^48: not cut to the air field */
        }
    return (uint64_t)best;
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
