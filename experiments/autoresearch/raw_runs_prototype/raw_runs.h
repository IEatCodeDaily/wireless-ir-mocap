/* Experimental prototype only; not linked into the deployed camera firmware.
 * Preserve exact threshold geometry and component peak luminance using eight
 * bytes per maximal bright run. An overflow/incomplete frame is never valid.
 */
#ifndef FTMCS_RAW_RUNS_PROTOTYPE_H
#define FTMCS_RAW_RUNS_PROTOTYPE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    uint16_t y, x0, x1;
    uint8_t peak, reserved;
} raw_run_t;
_Static_assert(sizeof(raw_run_t) == 8, "Run record must be eight bytes");

typedef struct {
    raw_run_t *runs;
    size_t capacity, count;
    uint16_t width, height, next_y;
    uint8_t threshold;
    bool started, invalid, overflow;
} raw_run_encoder_t;

static inline bool raw_run_begin(raw_run_encoder_t *state, raw_run_t *runs,
                                 size_t capacity, uint16_t width,
                                 uint16_t height, uint8_t threshold)
{
    if (!state) return false;
    *state = (raw_run_encoder_t){ .runs = runs, .capacity = capacity,
        .width = width, .height = height, .threshold = threshold };
    state->invalid = (!runs && capacity) || !width || !height ||
                     width > 4095 || height > 4095 || capacity > 8192;
    state->started = !state->invalid;
    return !state->invalid;
}

static inline uint32_t raw_run_mask4(const uint8_t *pixels, uint8_t threshold)
{
    uint32_t word;
    /* memcpy has defined alignment/aliasing semantics. A target integration
     * must benchmark its generated code before choosing an aligned fast path. */
    memcpy(&word, pixels, sizeof(word));
    if (threshold >= 128) {
        uint32_t add = UINT32_C(0x01010101) * (256U-threshold);
        return (word & UINT32_C(0x80808080)) &
               (((word & UINT32_C(0x7f7f7f7f)) + add) & UINT32_C(0x80808080));
    }
    return ((uint32_t)(pixels[0] >= threshold) << 7) |
           ((uint32_t)(pixels[1] >= threshold) << 15) |
           ((uint32_t)(pixels[2] >= threshold) << 23) |
           ((uint32_t)(pixels[3] >= threshold) << 31);
}

static inline bool raw_run_row(raw_run_encoder_t *state, uint16_t y,
                               const uint8_t *row)
{
    if (!state || !state->started || state->invalid || state->overflow) return false;
    if (!row || y != state->next_y || y >= state->height) {
        state->invalid = true;
        return false;
    }
    unsigned x = 0;
    while (x < state->width) {
        if (x + 4 <= state->width && !raw_run_mask4(row+x, state->threshold)) {
            x += 4;
            continue;
        }
        if (row[x] < state->threshold) {
            ++x;
            continue;
        }
        unsigned x0 = x;
        uint8_t peak = row[x++];
        while (x < state->width && row[x] >= state->threshold) {
            if (row[x] > peak) peak = row[x];
            ++x;
        }
        if (state->count >= state->capacity) {
            state->overflow = true;
            return false;
        }
        state->runs[state->count++] = (raw_run_t){ .y=y, .x0=(uint16_t)x0,
            .x1=(uint16_t)(x-1), .peak=peak, .reserved=0 };
    }
    ++state->next_y;
    return true;
}

static inline bool raw_run_finish(const raw_run_encoder_t *state)
{
    return state && state->started && !state->invalid && !state->overflow &&
           state->next_y == state->height;
}
#endif
