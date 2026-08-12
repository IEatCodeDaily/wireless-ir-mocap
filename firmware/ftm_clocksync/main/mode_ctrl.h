/*
 * mode_ctrl.h -- the single switch that the `mode` console command and the
 *                mesh command both call.
 *
 * mode_ctrl_apply(mode, value):
 *   LIVE_TRACK : value = target fps (0 = default 30)
 *   FRAME_SYNC : value = period_ms (0 = default)
 *   1HZ / OFF  : value ignored
 *
 * Switching stops the previous mode's task + camera format, starts the new one.
 */
#ifndef MODE_CTRL_H
#define MODE_CTRL_H

#include <stdbool.h>
#include <stdint.h>

#include "strobe_gpio.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Apply a mode locally (no mesh broadcast). Called by the console handler and
 * by mesh_cmd on receive. Returns true on success. */
bool mode_ctrl_apply(strobe_mode_t mode, uint16_t value);

/* Runtime-tunable centroid threshold (used by LIVE_TRACK). */
void mode_ctrl_set_threshold(uint8_t threshold);
uint8_t mode_ctrl_get_threshold(void);

#ifdef __cplusplus
}
#endif
#endif /* MODE_CTRL_H */
