#ifndef PREVIEW_CADENCE_H
#define PREVIEW_CADENCE_H

#include <stdint.h>

/* Advance a due send deadline along its fixed grid. Missed slots are dropped;
 * the caller submits at most the current frame and never a catch-up burst.
 * Using now+period instead would halve the output when source FPS is only
 * slightly above the requested cap. Times are monotonic microseconds. */
static inline int64_t preview_next_deadline(int64_t now, int64_t deadline,
                                            uint32_t period)
{
    if (period == 0 || now < deadline) return deadline;
    if (deadline == 0) deadline = now;
    return deadline + ((now - deadline) / period + 1) * period;
}

#endif
