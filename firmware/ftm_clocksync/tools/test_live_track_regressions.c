#include <assert.h>
#include <stdint.h>
#include <stdio.h>

#include "../main/strobe_clock.h"

int main(void)
{
    const int64_t mac_us = 0x100000000LL + 250;
    const int64_t timer_us = 1000000;
    const int64_t capture_timer_us = timer_us - 500;
    const double offset_ps = 123456000000.0;

    uint64_t capture_hub_us = strobe_capture_timer_to_hub_us(
        capture_timer_us, mac_us, timer_us, 1.0, offset_ps);
    assert(capture_hub_us == (uint64_t)(mac_us - 500 + 123456));

    uint64_t deadline_hub_ps = (capture_hub_us + 20000) * 1000000ULL;
    int64_t deadline_timer_us = strobe_hub_to_timer_us(
        deadline_hub_ps, mac_us, timer_us, 1.0, offset_ps);
    assert(deadline_timer_us == capture_timer_us + 20000);

    puts("tracking capture and deadline clock conversions passed");
    return 0;
}
