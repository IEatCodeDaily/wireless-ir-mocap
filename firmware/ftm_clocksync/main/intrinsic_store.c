/*
 * intrinsic_store.c -- see intrinsic_store.h.
 *
 * Stores each resolution's calibration as an NVS blob in namespace "ftmcs",
 * mirroring the node_config pattern. The blob is a fixed-size intrinsic_t.
 */
#include "intrinsic_store.h"

#include <math.h>
#include <string.h>

#include "esp_err.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "nvs.h"

static const char *TAG = "intrinsic_store";
#define NVS_NAMESPACE "ftmcs"

static const char *key_for(cam_res_t res)
{
    switch (res) {
        case CAM_RES_QVGA: return "intrinsic_QVGA";
        case CAM_RES_SXGA: return "intrinsic_SXGA";
        case CAM_RES_HD: return "intrinsic_HD";
        case CAM_RES_FHD: return "intrinsic_FHD";
        case CAM_RES_VGA:
        default:           return "intrinsic_VGA";
    }
}

static const char *name_for(cam_res_t res)
{
    switch (res) {
        case CAM_RES_QVGA: return "QVGA";
        case CAM_RES_SXGA: return "SXGA";
        case CAM_RES_HD: return "HD";
        case CAM_RES_FHD: return "FHD";
        case CAM_RES_VGA:
        default:           return "VGA";
    }
}

static void expected_size(cam_res_t res, uint16_t *width, uint16_t *height)
{
    switch (res) {
        case CAM_RES_QVGA: *width = 320; *height = 240; break;
        case CAM_RES_SXGA: *width = 1280; *height = 1024; break;
        case CAM_RES_HD: *width = 1280; *height = 720; break;
        case CAM_RES_FHD: *width = 1920; *height = 1080; break;
        case CAM_RES_VGA:
        default: *width = 640; *height = 480; break;
    }
}

static bool model_domain_valid(const intrinsic_t *blob)
{
    if (fabs(blob->K[1]) > 1.0e-9 || fabs(blob->K[3]) > 1.0e-9 ||
        fabs(blob->K[6]) > 1.0e-9 || fabs(blob->K[7]) > 1.0e-9 ||
        fabs(blob->D[2]) > 1.0 || fabs(blob->D[3]) > 1.0) return false;
    const double x_min = -blob->K[2] / blob->K[0];
    const double x_max = (blob->width - 1.0 - blob->K[2]) / blob->K[0];
    const double y_min = -blob->K[5] / blob->K[4];
    const double y_max = (blob->height - 1.0 - blob->K[5]) / blob->K[4];
    for (int yi = 0; yi <= 4; yi++) {
        const double y = y_min + (y_max - y_min) * yi / 4.0;
        for (int xi = 0; xi <= 4; xi++) {
            const double x = x_min + (x_max - x_min) * xi / 4.0;
            const double r2 = x * x + y * y;
            const double r4 = r2 * r2;
            const double r6 = r4 * r2;
            const double numerator = 1.0 + blob->D[0] * r2 +
                                     blob->D[1] * r4 + blob->D[4] * r6;
            const double denominator = 1.0 + blob->D[5] * r2 +
                                       blob->D[6] * r4 + blob->D[7] * r6;
            if (!isfinite(numerator) || !isfinite(denominator) ||
                fabs(denominator) < 0.05) return false;
            const double radial = numerator / denominator;
            if (!isfinite(radial) || radial < 0.05 || radial > 20.0) return false;
        }
    }
    return true;
}

static bool blob_valid(cam_res_t res, const intrinsic_t *blob)
{
    uint16_t width = 0, height = 0;
    expected_size(res, &width, &height);
    if (!blob || blob->magic != INTR_MAGIC || blob->valid != 1 ||
        blob->width != width || blob->height != height ||
        blob->orientation_valid != 1 || blob->hmirror > 1 || blob->vflip > 1 ||
        blob->sensor_pid == 0 ||
        blob->profile_id != (res == CAM_RES_QVGA ?
            INTR_PROFILE_TRACKING_QVGA_V1 : INTR_PROFILE_STOCK_V1) ||
        !isfinite(blob->reproj_err_px) || blob->reproj_err_px < 0.0 ||
        blob->reproj_err_px > 10.0) return false;
    for (int i = 0; i < INTR_K_LEN; i++) {
        if (!isfinite(blob->K[i])) return false;
    }
    for (int i = 0; i < INTR_D_LEN; i++) {
        if (!isfinite(blob->D[i]) || fabs(blob->D[i]) > 10.0) return false;
    }
    return blob->K[0] > width * 0.2 && blob->K[0] < width * 10.0 &&
           blob->K[4] > width * 0.2 && blob->K[4] < width * 10.0 &&
           blob->K[2] > -width * 0.1 && blob->K[2] < width * 1.1 &&
           blob->K[5] > -height * 0.1 && blob->K[5] < height * 1.1 &&
           fabs(blob->K[8] - 1.0) < 1.0e-6 &&
           model_domain_valid(blob);
}

uint32_t intrinsic_checksum(const intrinsic_t *blob)
{
    if (!blob) return 0;
    const uint8_t *bytes = (const uint8_t *)blob;
    uint32_t hash = 2166136261u;
    for (size_t i = 0; i < sizeof(*blob); i++) {
        hash = (hash ^ bytes[i]) * 16777619u;
    }
    return hash;
}

bool intrinsic_get(cam_res_t res, intrinsic_t *out)
{
    if (out) memset(out, 0, sizeof(*out));
    nvs_handle_t nh;
    if (nvs_open(NVS_NAMESPACE, NVS_READONLY, &nh) != ESP_OK) return false;

    size_t len = 0;
    bool ok = false;
    if (nvs_get_blob(nh, key_for(res), NULL, &len) == ESP_OK &&
        len == sizeof(intrinsic_t)) {
        intrinsic_t tmp;
        if (nvs_get_blob(nh, key_for(res), &tmp, &len) == ESP_OK &&
            blob_valid(res, &tmp)) {
            if (out) *out = tmp;
            ok = true;
        }
    }
    nvs_close(nh);
    return ok;
}

bool intrinsic_set(cam_res_t res, const double K[INTR_K_LEN],
                   const double D[INTR_D_LEN], uint16_t w, uint16_t h,
                   uint16_t sensor_pid, bool hmirror, bool vflip,
                   double reproj_err_px)
{
    intrinsic_t blob;
    memset(&blob, 0, sizeof(blob));
    blob.magic = INTR_MAGIC;
    blob.valid = 1;
    blob.orientation_valid = 1;
    blob.hmirror = hmirror ? 1 : 0;
    blob.vflip = vflip ? 1 : 0;
    blob.width = w;
    blob.height = h;
    blob.sensor_pid = sensor_pid;
    blob.profile_id = res == CAM_RES_QVGA ?
        INTR_PROFILE_TRACKING_QVGA_V1 : INTR_PROFILE_STOCK_V1;
    blob.calib_time_us = (int64_t)esp_timer_get_time();
    if (K) memcpy(blob.K, K, sizeof(blob.K));
    if (D) memcpy(blob.D, D, sizeof(blob.D));
    blob.reproj_err_px = reproj_err_px;
    if (!blob_valid(res, &blob)) {
        ESP_LOGE(TAG, "refusing invalid %s intrinsic", name_for(res));
        return false;
    }

    nvs_handle_t nh;
    esp_err_t err = nvs_open(NVS_NAMESPACE, NVS_READWRITE, &nh);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "nvs_open(RW) failed: %s", esp_err_to_name(err));
        return false;
    }
    err = nvs_set_blob(nh, key_for(res), &blob, sizeof(blob));
    if (err == ESP_OK) err = nvs_commit(nh);
    nvs_close(nh);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "nvs set/commit failed: %s", esp_err_to_name(err));
        return false;
    }
    ESP_LOGI(TAG, "stored %s intrinsic: %ux%u hmirror=%u vflip=%u reproj=%.4fpx",
             name_for(res), w, h, blob.hmirror, blob.vflip, reproj_err_px);
    return true;
}

bool intrinsic_runtime_load(cam_res_t res, uint16_t sensor_pid,
                            uint16_t profile_id, bool hmirror, bool vflip,
                            intrinsic_runtime_t *out)
{
    if (!out) return false;
    memset(out, 0, sizeof(*out));
    intrinsic_t stored;
    if (!intrinsic_get(res, &stored)) return false;
    if (stored.sensor_pid != sensor_pid || stored.profile_id != profile_id ||
        (stored.hmirror != 0) != hmirror || (stored.vflip != 0) != vflip) {
        return false;
    }
    out->valid = true;
    out->width = stored.width;
    out->height = stored.height;
    out->sensor_pid = stored.sensor_pid;
    out->profile_id = stored.profile_id;
    out->hmirror = stored.hmirror != 0;
    out->vflip = stored.vflip != 0;
    out->fx = (float)stored.K[0];
    out->fy = (float)stored.K[4];
    out->cx = (float)stored.K[2];
    out->cy = (float)stored.K[5];
    for (int i = 0; i < INTR_D_LEN; i++) out->D[i] = (float)stored.D[i];
    return true;
}

bool intrinsic_undistort_q4(const intrinsic_runtime_t *model,
                            uint16_t *x_q4, uint16_t *y_q4)
{
    if (!model || !model->valid || !x_q4 || !y_q4 ||
        model->fx <= 0.0f || model->fy <= 0.0f) return false;
    const float xd = ((float)*x_q4 / 16.0f - model->cx) / model->fx;
    const float yd = ((float)*y_q4 / 16.0f - model->cy) / model->fy;
    float x = xd;
    float y = yd;
    for (int iteration = 0; iteration < 6; iteration++) {
        const float x2 = x * x;
        const float y2 = y * y;
        const float xy = x * y;
        const float r2 = x2 + y2;
        const float r4 = r2 * r2;
        const float r6 = r4 * r2;
        const float numerator = 1.0f + model->D[0] * r2 +
                                model->D[1] * r4 + model->D[4] * r6;
        const float denominator = 1.0f + model->D[5] * r2 +
                                  model->D[6] * r4 + model->D[7] * r6;
        if (fabsf(denominator) < 1.0e-6f) return false;
        const float radial = numerator / denominator;
        if (!isfinite(radial) || fabsf(radial) < 1.0e-6f) return false;
        const float delta_x = 2.0f * model->D[2] * xy +
                              model->D[3] * (r2 + 2.0f * x2);
        const float delta_y = model->D[2] * (r2 + 2.0f * y2) +
                              2.0f * model->D[3] * xy;
        x = (xd - delta_x) / radial;
        y = (yd - delta_y) / radial;
    }
    float pixel_x = model->fx * x + model->cx;
    float pixel_y = model->fy * y + model->cy;
    if (!isfinite(pixel_x) || !isfinite(pixel_y)) return false;
    const float x2 = x * x, y2 = y * y, xy = x * y;
    const float r2 = x2 + y2, r4 = r2 * r2, r6 = r4 * r2;
    const float denominator = 1.0f + model->D[5] * r2 +
                              model->D[6] * r4 + model->D[7] * r6;
    if (fabsf(denominator) < 1.0e-6f) return false;
    const float radial = (1.0f + model->D[0] * r2 +
                          model->D[1] * r4 + model->D[4] * r6) / denominator;
    const float projected_x = x * radial + 2.0f * model->D[2] * xy +
                              model->D[3] * (r2 + 2.0f * x2);
    const float projected_y = y * radial + model->D[2] * (r2 + 2.0f * y2) +
                              2.0f * model->D[3] * xy;
    const float residual_x_px = (projected_x - xd) * model->fx;
    const float residual_y_px = (projected_y - yd) * model->fy;
    if (!isfinite(residual_x_px) || !isfinite(residual_y_px) ||
        residual_x_px * residual_x_px + residual_y_px * residual_y_px > 0.0625f ||
        pixel_x < 0.0f || pixel_y < 0.0f ||
        pixel_x > model->width - 1 || pixel_y > model->height - 1) {
        return false;
    }
    *x_q4 = (uint16_t)lroundf(pixel_x * 16.0f);
    *y_q4 = (uint16_t)lroundf(pixel_y * 16.0f);
    return true;
}

bool intrinsic_clear(cam_res_t res)
{
    nvs_handle_t nh;
    if (nvs_open(NVS_NAMESPACE, NVS_READWRITE, &nh) != ESP_OK) return false;
    esp_err_t err = nvs_erase_key(nh, key_for(res));
    if (err == ESP_OK) err = nvs_commit(nh);
    nvs_close(nh);
    ESP_LOGI(TAG, "cleared %s intrinsic (%s)", name_for(res),
             err == ESP_OK ? "ok" : esp_err_to_name(err));
    return err == ESP_OK || err == ESP_ERR_NVS_NOT_FOUND;
}

void intrinsic_print(cam_res_t res)
{
    intrinsic_t b;
    if (!intrinsic_get(res, &b)) {
        printf("%s: no intrinsic stored\n", name_for(res));
        return;
    }
    printf("%s intrinsic: %ux%u sensor_pid=0x%04x profile=%u hmirror=%u vflip=%u reproj=%.4fpx crc=%08lx\n",
           name_for(res), b.width, b.height, b.sensor_pid,
           b.profile_id,
           b.orientation_valid ? b.hmirror : 1,
           b.orientation_valid ? b.vflip : 1,
           b.reproj_err_px, (unsigned long)intrinsic_checksum(&b));
    printf("  K = [%.3f %.3f %.3f ; %.3f %.3f %.3f ; %.3f %.3f %.3f]\n",
           b.K[0], b.K[1], b.K[2], b.K[3], b.K[4], b.K[5], b.K[6], b.K[7], b.K[8]);
    printf("  D = [%.5f %.5f %.5f %.5f %.5f %.5f %.5f %.5f]\n",
           b.D[0], b.D[1], b.D[2], b.D[3], b.D[4], b.D[5], b.D[6], b.D[7]);
}
