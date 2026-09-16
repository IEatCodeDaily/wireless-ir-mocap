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
    STROBE_UVC,         /* USB webcam mode: one pulse per captured UVC frame */
} strobe_mode_t;

/* Claim the GPIO and leave it low. Call once at startup. No-op if gpio<0. */
void strobe_gpio_init(int gpio_num);

/* The current mode. */
strobe_mode_t strobe_gpio_get_mode(void);

/* Switch mode. Camera capture paths pulse the pin through strobe_gpio_fire();
 * in 1HZ an internal task exclusively drives the per-second edge. Returns the
 * previous mode. */
strobe_mode_t strobe_gpio_set_mode(strobe_mode_t mode);

/* Fire one pulse on the GPIO for any camera capture mode, including UVC and
 * direct TCP preview. No-op only in 1HZ, whose own task exclusively pulses. */
void strobe_gpio_fire(void);

/* Pulse width in microseconds (used by fire() and by the frame-sync pulse).
 * Default 10. The 1HZ mode uses its own fixed 50 ms half-period. */
void strobe_gpio_set_width_us(uint32_t us);
uint32_t strobe_gpio_get_width_us(void);

/* Blink the separate identify LED; dedicated strobe timing is undisturbed. */
bool strobe_gpio_identify(void);
/* Expose the MAC/esp_timer pairing used by the timing test. */
void strobe_gpio_print_clock_status(void);
int strobe_gpio_timing_command(int argc, char **argv);

/* Human-readable mode name ("LIVE_TRACK", "1HZ", "FRAME_SYNC", "OFF"). */
const char *strobe_gpio_mode_name(strobe_mode_t mode);

#ifdef __cplusplus
}
#endif
#endif /* STROBE_GPIO_H */
