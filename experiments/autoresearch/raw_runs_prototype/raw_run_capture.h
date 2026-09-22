/* Host-tested experiment only. The caller owns each DMA chunk throughout feed;
 * this interface never retains an input pointer. It does not establish that a
 * DMA ring has not overwritten data: the driver must enforce that separately.
 * Run storage must not overlap any supplied input chunk and remains owned by
 * this frame until the consumer releases it; begin is not an ownership check. */
#ifndef FTMCS_RAW_RUN_CAPTURE_PROTOTYPE_H
#define FTMCS_RAW_RUN_CAPTURE_PROTOTYPE_H
#include "raw_runs.h"

typedef struct {
    raw_run_encoder_t encoder;
    uint64_t frame_id;
    size_t accepted_bytes, next_chunk;
    bool finalized;
} raw_run_capture_t;

static inline bool raw_run_capture_begin(raw_run_capture_t *s, uint64_t frame_id,
    raw_run_t *runs, size_t capacity, uint16_t width, uint16_t height,
    uint8_t threshold)
{
    if (!s) return false;
    *s = (raw_run_capture_t){ .frame_id = frame_id };
    return raw_run_begin(&s->encoder, runs, capacity, width, height, threshold);
}

/* Only complete native-Y8 rows are supported. Reject unsupported geometry
 * before reading the chunk, rather than silently staging or dropping a tail. */
static inline bool raw_run_capture_feed(raw_run_capture_t *s, uint64_t frame_id,
    size_t chunk_index, size_t input_offset, const uint8_t *data, size_t bytes)
{
    if (!s || s->finalized || !s->encoder.started ||
        s->encoder.invalid || s->encoder.overflow) return false;
    size_t expected = (size_t)s->encoder.width * s->encoder.height;
    if (frame_id != s->frame_id || chunk_index != s->next_chunk ||
        input_offset != s->accepted_bytes || !data || !bytes ||
        bytes % s->encoder.width || s->accepted_bytes > expected ||
        bytes > expected - s->accepted_bytes) {
        s->encoder.invalid = true;
        return false;
    }
    for (size_t offset = 0; offset < bytes; offset += s->encoder.width) {
        if (!raw_run_row(&s->encoder, s->encoder.next_y, data + offset))
            return false;
        s->accepted_bytes += s->encoder.width;
    }
    ++s->next_chunk;
    return true;
}

/* Exactly one publication attempt per frame. The driver's independently
 * observed byte count and event-loss state are mandatory validation inputs. */
static inline bool raw_run_capture_finish(raw_run_capture_t *s, uint64_t frame_id,
    size_t observed_input_bytes, bool event_loss)
{
    if (!s || s->finalized) return false;
    s->finalized = true;
    size_t expected = (size_t)s->encoder.width * s->encoder.height;
    if (frame_id != s->frame_id || event_loss ||
        observed_input_bytes != expected || s->accepted_bytes != expected) {
        s->encoder.invalid = true;
        return false;
    }
    return raw_run_finish(&s->encoder);
}
#endif
