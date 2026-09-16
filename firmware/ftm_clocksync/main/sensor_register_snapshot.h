/* Bounded task-only OV5640 observation. No register-write callback exists. */
#pragma once
#include <stddef.h>
#include <stdint.h>

static const uint16_t sensor_snapshot_addresses[] = {
    0x3039, 0x3103, 0x4201, 0x4202, 0x4901, 0x4902,
    /* JPEG/DVP cadence and automatic exposure ceilings: observation only. */
    0x3824, 0x3a00, 0x3a02, 0x3a03, 0x3a08, 0x3a09, 0x3a0a, 0x3a0b,
    0x3a0d, 0x3a0e, 0x3a14, 0x3a15,
    0x4400, 0x4401, 0x4404, 0x4407,
    0x4600, 0x4601, 0x4602, 0x4603, 0x4604, 0x4605,
    0x460b, 0x460c, 0x460d, 0x4713, 0x471f,
    0x3008, 0x3034, 0x3035, 0x3036, 0x3037, 0x3108,
    0x3400, 0x3401, 0x3402, 0x3403, 0x3404, 0x3405, 0x3406,
    0x3500, 0x3501, 0x3502, 0x3503, 0x350a, 0x350b,
    0x3800, 0x3801, 0x3802, 0x3803, 0x3804, 0x3805, 0x3806, 0x3807,
    0x3808, 0x3809, 0x380a, 0x380b, 0x380c, 0x380d, 0x380e, 0x380f,
    0x3810, 0x3811, 0x3812, 0x3813, 0x3814, 0x3815, 0x3820, 0x3821,
    0x4000, 0x4001, 0x4004, 0x4005, 0x4300, 0x4514, 0x4520,
    0x5000, 0x5001, 0x5003, 0x501f, 0x503d,
    0x5300, 0x5301, 0x5302, 0x5303, 0x5304, 0x5305, 0x5306,
    0x5307, 0x5308, 0x5309, 0x530a, 0x530b, 0x530c,
    0x530d, 0x530e, 0x530f, /* Read-only automatic edge/denoise/sharpen outputs. */
    0x5480, 0x5481, 0x5482, 0x5483, 0x5484, 0x5485, 0x5486,
    0x5487, 0x5488, 0x5489, 0x548a, 0x548b, 0x548c, 0x548d,
    0x548e, 0x548f, 0x5490,
    0x5580, 0x5583, 0x5584, 0x5586, 0x5587, 0x5588,
    0x5601, 0x5602, 0x5603, 0x5604, 0x5605, 0x5606
};
#define SENSOR_SNAPSHOT_COUNT (sizeof(sensor_snapshot_addresses) / sizeof(sensor_snapshot_addresses[0]))
typedef struct {
    int64_t before_us, after_us;
    uint8_t values[SENSOR_SNAPSHOT_COUNT];
} sensor_register_snapshot_t;
typedef enum { SENSOR_SNAPSHOT_OK, SENSOR_SNAPSHOT_INVALID,
               SENSOR_SNAPSHOT_CLOCK, SENSOR_SNAPSHOT_READ } sensor_snapshot_status_t;

/* The caller owns the camera throughout. Sensor auto-controls can still change
 * between reads: this is explicitly NOT an atomic image-state snapshot.
 * On failure, out remains unchanged; failed_address is set only on read failure. */
static inline sensor_snapshot_status_t sensor_snapshot_collect(
    void *context, int (*read_byte)(void *, uint16_t), int64_t (*now_us)(void *),
    sensor_register_snapshot_t *out, uint16_t *failed_address)
{
    if (!read_byte || !now_us || !out || !failed_address) return SENSOR_SNAPSHOT_INVALID;
    sensor_register_snapshot_t next = {0};
    next.before_us = now_us(context);
    if (next.before_us < 0) return SENSOR_SNAPSHOT_CLOCK;
    for (size_t i = 0; i < SENSOR_SNAPSHOT_COUNT; ++i) {
        int value = read_byte(context, sensor_snapshot_addresses[i]);
        if (value < 0 || value > 255) {
            *failed_address = sensor_snapshot_addresses[i];
            return SENSOR_SNAPSHOT_READ;
        }
        next.values[i] = (uint8_t)value;
    }
    next.after_us = now_us(context);
    if (next.after_us < next.before_us) return SENSOR_SNAPSHOT_CLOCK;
    *out = next;
    return SENSOR_SNAPSHOT_OK;
}
