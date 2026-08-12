/*
 * intrinsic_store.h -- persistent camera intrinsic parameters (NVS blob).
 *
 * Intrinsics are computed on the PC (OpenCV cv2.calibrateCamera) and written
 * back to the node, because the node is the device that must apply them when
 * undistorting detected marker centroids. Extrinsic parameters are NOT stored
 * here -- they stay on the PC and are jointly optimised across cameras.
 *
 * One blob per resolution (VGA, SXGA) since intrinsics are resolution-specific.
 * The blob holds the 3x3 camera matrix K, the distortion vector D (up to 8
 * coefficients, rational model), the image size, the detected sensor PID, and
 * the calibration timestamp.
 */
#ifndef INTRINSIC_STORE_H
#define INTRINSIC_STORE_H

#include <stdbool.h>
#include <stdint.h>

#include "camera_capture.h"

#ifdef __cplusplus
extern "C" {
#endif

#define INTR_K_LEN   9     /* 3x3 camera matrix, row-major */
#define INTR_D_LEN   8     /* k1,k2,p1,p2,k3,k4,k5,k6 (rational model) */

/* On-disk layout (packed, little-endian, doubles are IEEE-754 on Xtensa). */
typedef struct {
    uint32_t magic;          /* INTR_MAGIC so we can detect corruption/old fmt */
    uint8_t  valid;          /* 1 = a real calibration is stored */
    uint8_t  _pad[3];
    uint16_t width;          /* image width the calib was done at */
    uint16_t height;
    uint16_t sensor_pid;     /* sensor PID register (OV5640=0x5640 ...) */
    uint16_t _pad2;
    int64_t  calib_time_us;  /* esp_timer at write time */
    double   K[INTR_K_LEN];  /* fx,0,cx, 0,fy,cy, 0,0,1 */
    double   D[INTR_D_LEN];  /* distortion coeffs; unused trailing = 0 */
    double   reproj_err_px;  /* final RMS reprojection error, for logging */
} intrinsic_t;

#define INTR_MAGIC 0x494E5452   /* 'INTR' */

/* Load the intrinsic for a resolution. Returns true if a valid calibration is
 * present (out filled). Returns false (out zeroed) if none / corrupt. */
bool intrinsic_get(cam_res_t res, intrinsic_t *out);

/* Persist a calibration. The caller fills K, D, width, height, sensor_pid,
 * reproj_err_px; valid is set and calib_time_us stamped automatically. */
bool intrinsic_set(cam_res_t res, const double K[INTR_K_LEN],
                   const double D[INTR_D_LEN], uint16_t w, uint16_t h,
                   uint16_t sensor_pid, double reproj_err_px);

/* Erase the stored intrinsic for a resolution. */
bool intrinsic_clear(cam_res_t res);

/* Human-readable print of the stored intrinsic (or "none") to stdout. */
void intrinsic_print(cam_res_t res);

#ifdef __cplusplus
}
#endif
#endif /* INTRINSIC_STORE_H */
