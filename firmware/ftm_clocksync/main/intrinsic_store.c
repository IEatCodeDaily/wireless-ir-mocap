/*
 * intrinsic_store.c -- see intrinsic_store.h.
 *
 * Stores each resolution's calibration as an NVS blob in namespace "ftmcs",
 * mirroring the node_config pattern. The blob is a fixed-size intrinsic_t.
 */
#include "intrinsic_store.h"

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
        case CAM_RES_SXGA: return "intrinsic_SXGA";
        case CAM_RES_VGA:
        default:           return "intrinsic_VGA";
    }
}

static const char *name_for(cam_res_t res)
{
    return res == CAM_RES_SXGA ? "SXGA" : "VGA";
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
            tmp.magic == INTR_MAGIC && tmp.valid) {
            if (out) *out = tmp;
            ok = true;
        }
    }
    nvs_close(nh);
    return ok;
}

bool intrinsic_set(cam_res_t res, const double K[INTR_K_LEN],
                   const double D[INTR_D_LEN], uint16_t w, uint16_t h,
                   uint16_t sensor_pid, double reproj_err_px)
{
    intrinsic_t blob;
    memset(&blob, 0, sizeof(blob));
    blob.magic = INTR_MAGIC;
    blob.valid = 1;
    blob.width = w;
    blob.height = h;
    blob.sensor_pid = sensor_pid;
    blob.calib_time_us = (int64_t)esp_timer_get_time();
    if (K) memcpy(blob.K, K, sizeof(blob.K));
    if (D) memcpy(blob.D, D, sizeof(blob.D));
    blob.reproj_err_px = reproj_err_px;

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
    ESP_LOGI(TAG, "stored %s intrinsic: %ux%u reproj=%.4fpx",
             name_for(res), w, h, reproj_err_px);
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
    printf("%s intrinsic: %ux%u sensor_pid=0x%04x reproj=%.4fpx\n",
           name_for(res), b.width, b.height, b.sensor_pid, b.reproj_err_px);
    printf("  K = [%.3f %.3f %.3f ; %.3f %.3f %.3f ; %.3f %.3f %.3f]\n",
           b.K[0], b.K[1], b.K[2], b.K[3], b.K[4], b.K[5], b.K[6], b.K[7], b.K[8]);
    printf("  D = [%.5f %.5f %.5f %.5f %.5f %.5f %.5f %.5f]\n",
           b.D[0], b.D[1], b.D[2], b.D[3], b.D[4], b.D[5], b.D[6], b.D[7]);
}
