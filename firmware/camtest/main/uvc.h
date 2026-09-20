/* uvc.h -- the OTG-side webcam. Video only; knobs live on the UART console. */
#ifndef CAMTEST_UVC_H
#define CAMTEST_UVC_H

#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>

#include "esp_err.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Enumerate as a UVC webcam. The sensor must already be running. */
esp_err_t uvc_start(void);
bool      uvc_started(void);
void      uvc_print_stats(void);

#ifdef __cplusplus
}
#endif
#endif /* CAMTEST_UVC_H */
