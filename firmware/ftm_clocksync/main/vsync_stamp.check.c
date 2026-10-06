/* Host self-check for vsync_stamp.c's edge selection (the only branchy logic).
 * Build: cc -O2 -o /tmp/t main/vsync_stamp.check.c && /tmp/t
 * It mirrors stamp(): pick the latest latched edge at or before the driver's
 * VSYNC interrupt stamp, within MAX_ISR_LAG_US; counter is an 80 MHz u32. */
#include <assert.h>
#include <stdint.h>
#include <stdio.h>

#define MAX_ISR_LAG_US 1000
#define PAIR_SLACK_NS 2000
static const int64_t TPU = 80;

static int pick(const uint32_t edge[2], uint32_t ref, int64_t mid_us, int64_t isr_us, int64_t *out_ns)
{
    int best = -1;
    int64_t best_ns = 0;
    for (int i = 0; i < 2; i++) {
        const int64_t age_ns = (int64_t)(uint32_t)(ref - edge[i]) * 1000 / TPU;
        const int64_t t_ns = mid_us * 1000 - age_ns;
        if (t_ns > isr_us * 1000 + PAIR_SLACK_NS || isr_us * 1000 - t_ns > MAX_ISR_LAG_US * 1000LL) continue;
        if (best < 0 || t_ns > best_ns) { best_ns = t_ns; best = i; }
    }
    *out_ns = best_ns;
    return best;
}

int main(void)
{
    int64_t ns;
    /* Edge 10 us before the ISR stamp, ref read 150 us after it. */
    const int64_t isr = 5000000, mid = isr + 150;
    uint32_t ref = 123456789u;
    uint32_t fall = ref - (uint32_t)((mid - (isr - 10)) * TPU);
    uint32_t rise = fall - 600 * TPU;            /* previous edge: 600 us earlier */
    uint32_t e[2] = {rise, fall};
    assert(pick(e, ref, mid, isr, &ns) == 1 && ns == (isr - 10) * 1000);

    /* Counter wrapped between edge and reference read. */
    ref = 100;
    fall = ref - (uint32_t)(160 * TPU);          /* wraps below zero */
    e[0] = fall - 600 * TPU; e[1] = fall;
    assert(pick(e, ref, mid, isr, &ns) == 1 && ns == (mid - 160) * 1000);

    /* Edge that came after the ISR (next VSYNC) is rejected; stale one too. */
    ref = 50000000u;
    e[0] = ref - (uint32_t)(100 * TPU);          /* isr+50: after the interrupt */
    e[1] = ref - (uint32_t)(2000 * TPU);         /* 1850 us before the ISR: stale */
    assert(pick(e, ref, mid, isr, &ns) == -1);

    puts("vsync_stamp edge selection: OK");
    return 0;
}
