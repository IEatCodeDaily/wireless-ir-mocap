/*
 * strobe_gpio.h -- ONE GPIO, THREE mutually-exclusive operating modes.
 *
 * The same physical pin serves every purpose, switched at runtime:
 *
 *   STROBE_LIVE_TRACK : pulses once per captured frame during live centroid
 *                       tracking (the strobe/flash driver for passive IR, and
 *                       the LA-visible per-frame marker today).
 *   STROBE_1HZ        : toggles once per predicted global second -- the clock-
 *                       sync validation pulse for scope/LA node-to-node skew.
 *   STROBE_FRAME_SYNC : pulses once per sync-tick-aligned grab during the
 *                       frame-capture timesync test.
 *   STROBE_OFF        : idle, pin low.
 *
 * Only one mode is active at a time; setting a new mode stops the previous
 * mode's GPIO activity. The pin is claimed once at init.
 */
#ifndef STROBE_GPIO_H
#define STROBE_GPIO_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    STROBE_OFF = 0,
    STROBE_LIVE_TRACK,
    STROBE_1HZ,
    STROBE_FRAME_SYNC,
    STROBE_UVC,         /* USB webcam mode: no strobe, camera feeds UVC endpoint */
} strobe_mode_t;

/* Claim the GPIO and leave it low. Call once at startup. No-op if gpio<0. */
void strobe_gpio_init(int gpio_num);

/* The current mode. */
strobe_mode_t strobe_gpio_get_mode(void);

/* Switch mode. In LIVE_TRACK / FRAME_SYNC the pin is pulsed by strobe_gpio_fire()
 * from the grab path; in 1HZ an internal task drives the per-second edge; OFF
 * holds the pin low. Returns the previous mode. */
strobe_mode_t strobe_gpio_set_mode(strobe_mode_t mode);

/* Fire one pulse on the GPIO. Called by the camera grab path in LIVE_TRACK and
 * FRAME_SYNC modes. No-op in 1HZ (its own task pulses) or OFF. */
void strobe_gpio_fire(void);

/* Pulse width in microseconds (used by fire() and by the frame-sync pulse).
 * Default 10. The 1HZ mode uses its own fixed 50 ms half-period. */
void strobe_gpio_set_width_us(uint32_t us);
uint32_t strobe_gpio_get_width_us(void);

/* Human-readable mode name ("LIVE_TRACK", "1HZ", "FRAME_SYNC", "OFF"). */
const char *strobe_gpio_mode_name(strobe_mode_t mode);

#ifdef __cplusplus
}
#endif
#endif /* STROBE_GPIO_H */
