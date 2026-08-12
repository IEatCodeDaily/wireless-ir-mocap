/*
 * centroid_detector.h -- 8-connected run-length centroid detector.
 *
 * A faithful C port of RunLengthCentroidDetector in
 *   code/mocap/irtracking/centroid_detection.py
 *
 * Algorithm (identical to the Python reference so sim and hardware agree):
 *   1. For each image row, find horizontal runs of pixels >= threshold.
 *   2. Connect each run to overlapping runs in the previous row (8-connectivity:
 *      x overlap within +/-1) via a union-find table.
 *   3. Accumulate per-component geometric moments (area, sum_x/y/xx/yy/xy,
 *      sum_luma, bounding box) analytically as runs are added.
 *   4. After the full pass, resolve union-find roots, merge moments, reject by
 *      min/max area (and optional max eccentricity), and emit fixed-point
 *      centroids: x_q4 = round(16 * sum_x / area).
 *
 * All integer arithmetic (int32 for moments on VGA, int64 for the second-moment
 * sums). No per-component heap allocation -- a fixed table sized by the maximum
 * number of runs across two consecutive rows. O(pixels + runs).
 */
#ifndef CENTROID_DETECTOR_H
#define CENTROID_DETECTOR_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A single detected marker centroid. Coordinates are in 1/16-pixel units
 * (q4 fixed point), matching the IRP1 wire protocol. */
typedef struct {
    uint16_t x_q4;       /* x centroid * 16 */
    uint16_t y_q4;       /* y centroid * 16 */
    uint16_t area;       /* pixel count */
    uint8_t  peak_luma;  /* brightest pixel in the component (0..255) */
    uint8_t  flags;      /* bit0: eccentricity-ok; reserved otherwise */
    uint16_t min_x, min_y, max_x, max_y;  /* bounding box (debug/PC viz) */
} centroid_t;

/* Detector parameters. */
typedef struct {
    uint8_t  threshold;      /* pixels >= this are "bright" (default 220) */
    uint16_t min_area;       /* reject components smaller than this (default 4) */
    uint16_t max_area;       /* reject components larger than this (default 4096) */
    bool     check_eccentricity;   /* if true, reject eccentricity > max_ecc */
    float    max_eccentricity;     /* only used when check_eccentricity is true */
} centroid_cfg_t;

/* Sensible defaults (match the Python detector). */
#define CENTROID_CFG_DEFAULT() { \
    .threshold = 220, .min_area = 4, .max_area = 4096, \
    .check_eccentricity = false, .max_eccentricity = 0.9f }

/* Detect centroids in a grayscale image.
 *
 *   gray       : grayscale pixel buffer, row-major, one byte per pixel.
 *   width,height: image dimensions.
 *   cfg        : detector parameters.
 *   out        : caller-provided array of centroid_t (capacity out_cap).
 *   out_cap    : max number of centroids that fit in out[].
 *
 * Returns the number of centroids written to out[] (<= out_cap). Components
 * beyond out_cap are silently dropped (the brightest/smallest-y first, because
 * the sort is by (y,x) -- see the implementation). */
int centroid_detect(const uint8_t *gray, uint16_t width, uint16_t height,
                    const centroid_cfg_t *cfg,
                    centroid_t *out, int out_cap);

#ifdef __cplusplus
}
#endif
#endif /* CENTROID_DETECTOR_H */
