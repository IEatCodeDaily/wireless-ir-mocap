/*
 * live_track.h -- LIVE_TRACK mode: on-node centroid extraction pipeline.
 *
 *   grab grayscale frame (YUV422 Y-plane)
 *     -> fire strobe GPIO
 *     -> run RLE centroid detector
 *     -> emit IRP1 centroid packet over UDP
 *
 * No image leaves the node; only compact centroid data. This is the thesis's
 * "smart feature sensor" design (ESP32_S3_LOW_LATENCY_MARKER_PIPELINE.md).
 */
#ifndef LIVE_TRACK_H
#define LIVE_TRACK_H

#include <stdbool.h>
#include <stdint.h>

#include "camera_capture.h"
#include "centroid_detector.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Start the LIVE_TRACK loop at the requested target FPS (paced; the actual
 * rate is bounded by exposure + readout + detection time). Uses the given
 * detector config (threshold / area bounds). */
bool live_track_start(uint32_t target_fps, cam_res_t res, const centroid_cfg_t *cfg);

/* Stop the LIVE_TRACK loop (leaves the camera running for a mode switch). */
void live_track_stop(void);

/* Whether the loop is running. */
bool live_track_running(void);

#ifdef __cplusplus
}
#endif
#endif /* LIVE_TRACK_H */
