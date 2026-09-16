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
 *   3. Accumulate per-component geometric moments (area, sum_x/y and optional
 *      xx/yy/xy for eccentricity, plus bounding box) analytically per run.
 *   4. After the full pass, resolve union-find roots, merge moments, reject by
 *      min/max area (and optional max eccentricity), and emit fixed-point
 *      centroids: x_q4 = round(16 * sum_x / area).
 *
 * All integer arithmetic (int32 for area/bounds, int64 for sums). Reusable
 * fixed-capacity tables are prepared before tracking; no per-frame allocation.
 * O(pixels + runs).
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
    uint8_t  flags;      /* bit0: eccentricity-ok; bit1: intrinsic-undistorted */
    uint16_t min_x, min_y, max_x, max_y;  /* bounding box (debug/PC viz) */
} centroid_t;

/* Detector parameters. */
typedef struct {
    uint8_t  threshold;      /* pixels >= this are "bright" (default 220) */
    uint16_t min_area;       /* reject components smaller than this (default 4) */
    uint16_t max_area;       /* reject components larger than this (default 4096) */
    uint16_t border;         /* ignore this many pixels at each image edge (0 = off) */
    bool     check_eccentricity;   /* if true, reject eccentricity > max_ecc */
    float    max_eccentricity;     /* only used when check_eccentricity is true */
} centroid_cfg_t;

/* Sensible defaults (match the Python detector). */
#define CENTROID_CFG_DEFAULT() { \
    .threshold = 220, .min_area = 4, .max_area = 4096, .border = 0, \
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

/* Detect directly from little-endian RGB565, fusing RGB->luma with the RLE
 * scan so no full-frame grayscale conversion/buffer is needed. */
int centroid_detect_rgb565(const uint8_t *rgb565, uint16_t width, uint16_t height,
                           const centroid_cfg_t *cfg,
                           centroid_t *out, int out_cap);

/* Allocate and validate the reusable detector workspace before a camera task
 * starts. This keeps heap work out of the first leased framebuffer and lets a
 * mode transition fail closed instead of emitting a plausible empty frame. */
bool centroid_detector_prepare(uint16_t width);
/* Exclusive owner only, after detection has stopped. Active row streams refuse
 * release. Reclaims retained workspace before camera/preview reconfiguration. */
bool centroid_detector_release(void);

/* Incremental row API for DMA/JPEG block pipelines. Rows must be supplied in
 * consecutive y order, starting at zero. Invalid ordering or an incomplete
 * frame aborts the operation without emitting partial-frame centroids.
 * Uses the same detector workspace and output semantics. */
bool centroid_stream_begin(uint16_t width, uint16_t height,
                           const centroid_cfg_t *cfg);
bool centroid_stream_row(uint16_t y, const uint8_t *gray_row);
int centroid_stream_end(centroid_t *out, int out_cap);

/* True when the most recent detect/stream operation exceeded its fixed run
 * workspace. Callers must distinguish this from a legitimate zero-marker
 * frame; noisy or badly exposed input can otherwise look deceptively fast. */
bool centroid_detector_last_overflow(void);

/* Valid components the last detect call dropped because the caller's output
 * array was full. Non-zero means the frame was truncated: on the wire it is
 * indistinguishable from a frame that genuinely held that many markers. */
uint32_t centroid_detector_last_discarded(void);

/* Deterministic command-time regression test for the packed threshold scanner.
 * Exercises every optimized threshold (128..255) on aligned and deliberately
 * unaligned rows and verifies exact component geometry/moments. Do not call
 * concurrently with centroid_detect(); both intentionally reuse one workspace. */
bool centroid_detector_selftest(void);
bool centroid_detector_set_algorithm(unsigned algorithm);

#ifdef __cplusplus
}
#endif
#endif /* CENTROID_DETECTOR_H */
