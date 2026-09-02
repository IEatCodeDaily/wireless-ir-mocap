/*
 * intrinsic_store.h -- persistent camera intrinsic parameters (NVS blob).
 *
 * Intrinsics are computed on the PC (OpenCV cv2.calibrateCamera) and written
 * back to the node, because the node is the device that must apply them when
 * undistorting detected marker centroids. Extrinsic parameters are NOT stored
 * here -- they stay on the PC and are jointly optimised across cameras.
 *
 * One blob per resolution (QVGA, VGA, HD, FHD, SXGA) since intrinsics are
 * resolution-specific.
 * The blob holds the 3x3 camera matrix K, the distortion vector D (up to 8
 * coefficients, rational model), the image size, sensor orientation, the
 * detected sensor PID, and the calibration timestamp.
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
#define INTR_PROFILE_STOCK_V1          1
#define INTR_PROFILE_TRACKING_QVGA_V1  2

/* On-disk layout (packed, little-endian, doubles are IEEE-754 on Xtensa). */
typedef struct {
    uint32_t magic;          /* INTR_MAGIC so we can detect corruption/old fmt */
    uint8_t  valid;          /* 1 = a real calibration is stored */
    uint8_t  orientation_valid; /* hmirror/vflip metadata is populated */
    uint8_t  hmirror;        /* sensor horizontal mirror used for calibration */
    uint8_t  vflip;          /* sensor vertical flip used for calibration */
    uint16_t width;          /* image width the calib was done at */
    uint16_t height;
    uint16_t sensor_pid;     /* sensor PID register (OV5640=0x5640 ...) */
    uint16_t profile_id;     /* exact sensor crop/scaler geometry revision */
    int64_t  calib_time_us;  /* esp_timer at write time */
    double   K[INTR_K_LEN];  /* fx,0,cx, 0,fy,cy, 0,0,1 */
    double   D[INTR_D_LEN];  /* distortion coeffs; unused trailing = 0 */
    double   reproj_err_px;  /* final RMS reprojection error, for logging */
} intrinsic_t;

#define INTR_MAGIC 0x494E5452   /* 'INTR' */

/* Load the intrinsic for a resolution. Returns true if a valid calibration is
 * present (out filled). Returns false (out zeroed) if none / corrupt. */
bool intrinsic_get(cam_res_t res, intrinsic_t *out);

/* Stable checksum of the exact persisted blob, used for host write/readback
 * verification. Padding is deterministic because writers zero the blob. */
uint32_t intrinsic_checksum(const intrinsic_t *blob);

/* Persist a calibration. The caller fills K, D, width, height, sensor_pid,
 * hmirror, vflip, and reproj_err_px; valid is set and calib_time_us stamped
 * automatically. */
bool intrinsic_set(cam_res_t res, const double K[INTR_K_LEN],
                   const double D[INTR_D_LEN], uint16_t w, uint16_t h,
                   uint16_t sensor_pid, bool hmirror, bool vflip,
                   double reproj_err_px);

/* Erase the stored intrinsic for a resolution. */
bool intrinsic_clear(cam_res_t res);

/* Human-readable print of the stored intrinsic (or "none") to stdout. */
void intrinsic_print(cam_res_t res);

/* Float runtime form used by the high-rate centroid path. The persisted blob
 * stays double precision; conversion happens once when tracking starts. */
typedef struct {
    bool valid;
    uint16_t width;
    uint16_t height;
    uint16_t sensor_pid;
    uint16_t profile_id;
    bool hmirror;
    bool vflip;
    float fx, fy, cx, cy;
    float D[INTR_D_LEN];
} intrinsic_runtime_t;

bool intrinsic_runtime_load(cam_res_t res, uint16_t sensor_pid,
                            uint16_t profile_id, bool hmirror, bool vflip,
                            intrinsic_runtime_t *out);

/* Invert OpenCV's Brown-Conrady/rational distortion model and replace a Q4
 * distorted pixel coordinate with its undistorted pixel coordinate. */
bool intrinsic_undistort_q4(const intrinsic_runtime_t *model,
                            uint16_t *x_q4, uint16_t *y_q4);

#ifdef __cplusplus
}
#endif
#endif /* INTRINSIC_STORE_H */
