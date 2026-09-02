/*
 * SPDX-FileCopyrightText: 2022-2026 Espressif Systems (Shanghai) CO LTD
 *
 * SPDX-License-Identifier: Apache-2.0
 */
#include <string.h>
#include <inttypes.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "freertos/event_groups.h"
#include "esp_timer.h"
#include "esp_check.h"
#if CONFIG_TINYUSB_RHPORT_HS
#include "soc/hp_sys_clkrst_reg.h"
#include "soc/hp_system_reg.h"
#endif
#include "esp_private/usb_phy.h"
#include "tusb.h"
#include "device/usbd_pvt.h"
#include "usb_device_uvc.h"
#include "usb_descriptors.h"

static const char *TAG = "usbd_uvc";

#if CONFIG_UVC_SUPPORT_TWO_CAM
#define UVC_CAM_NUM 2
#else
#define UVC_CAM_NUM 1
#endif

#define TUSB_EVENT_EXIT         (1<<0)
#define TUSB_EVENT_EXIT_DONE    (1<<1)
#define UVC1_EVENT_EXIT         (1<<2)
#define UVC1_EVENT_EXIT_DONE    (1<<3)
#if CONFIG_UVC_SUPPORT_TWO_CAM
#define UVC2_EVENT_EXIT         (1<<4)
#define UVC2_EVENT_EXIT_DONE    (1<<5)
#endif

typedef struct {
    usb_phy_handle_t phy_hdl;
    bool uvc_init[UVC_CAM_NUM];
    uvc_format_t format[UVC_CAM_NUM];
    uvc_device_config_t user_config[UVC_CAM_NUM];
    TaskHandle_t uvc_task_hdl[UVC_CAM_NUM];
    TaskHandle_t tusb_task_hdl;
    uint32_t interval_100ns[UVC_CAM_NUM];
    EventGroupHandle_t event_group;
} uvc_device_t;

static uvc_device_t s_uvc_device;
static volatile uvc_device_stats_t s_uvc_stats;

/* The OV5640 JPEG engine can very occasionally emit SOI...EOI data with no
 * frame or scan header at high capture rates.  DirectShow then forwards a
 * formally bounded but undecodable frame.  Validate only the marker envelope
 * here: this is linear in the small JPEG header and avoids a costly decode. */
static bool jpeg_structure_valid(const uint8_t *data, size_t len)
{
    if (!data || len < 8 || data[0] != 0xff || data[1] != 0xd8 ||
        data[len - 2] != 0xff || data[len - 1] != 0xd9) {
        return false;
    }

    bool saw_sof = false;
    size_t pos = 2;
    while (pos + 1 < len) {
        if (data[pos] != 0xff) return false;
        while (pos < len && data[pos] == 0xff) ++pos;
        if (pos >= len) return false;

        uint8_t marker = data[pos++];
        if (marker == 0x00) return false;
        if (marker == 0xd9) return false; /* EOI before any scan. */
        if (marker == 0xd8 || marker == 0x01 ||
            (marker >= 0xd0 && marker <= 0xd7)) {
            continue; /* Standalone marker. */
        }
        if (pos + 2 > len) return false;
        size_t segment_len = ((size_t)data[pos] << 8) | data[pos + 1];
        if (segment_len < 2 || segment_len > len - pos) return false;

        if ((marker >= 0xc0 && marker <= 0xcf) &&
            marker != 0xc4 && marker != 0xc8 && marker != 0xcc) {
            saw_sof = true;
        }
        if (marker == 0xda) {
            return saw_sof; /* Entropy data runs from SOS to terminal EOI. */
        }
        pos += segment_len;
    }
    return false;
}

/* Carry capture timing through DirectShow without requiring a vendor-specific
 * USB interface. JPEG decoders ignore APP15, while Studio can recover the
 * exact global cadence tick and trigger time from the copied MJPEG packet. */
#define FTMCS_JPEG_TIMING_MARKER_SIZE 32U /* bytes inserted after SOI */
static size_t jpeg_copy_with_timing(uint8_t *dst, size_t capacity,
                                    const uvc_fb_t *pic)
{
    if (!dst || !pic || pic->len < 2 ||
        pic->buf[0] != 0xff || pic->buf[1] != 0xd8 ||
        pic->len + FTMCS_JPEG_TIMING_MARKER_SIZE > capacity) {
        return 0;
    }
    dst[0] = 0xff;
    dst[1] = 0xd8;
    dst[2] = 0xff;
    dst[3] = 0xef; /* APP15 */
    dst[4] = 0x00;
    dst[5] = 0x1e; /* segment length: two length bytes + 28-byte payload */
    memcpy(dst + 6, "FTM1", 4);
    dst[10] = 1; /* metadata version */
    dst[11] = pic->cadence_tick_us != 0 ? 1 : 0;
    dst[12] = 0;
    dst[13] = 0;
    uint8_t *out = dst + 14;
    uint32_t sequence = pic->sequence;
    for (unsigned i = 0; i < 4; ++i) out[i] = (uint8_t)(sequence >> (i * 8));
    out += 4;
    uint64_t tick = pic->cadence_tick_us;
    for (unsigned i = 0; i < 8; ++i) out[i] = (uint8_t)(tick >> (i * 8));
    out += 8;
    uint64_t capture = pic->capture_us;
    for (unsigned i = 0; i < 8; ++i) out[i] = (uint8_t)(capture >> (i * 8));
    memcpy(dst + 2U + FTMCS_JPEG_TIMING_MARKER_SIZE,
           pic->buf + 2, pic->len - 2);
    return pic->len + FTMCS_JPEG_TIMING_MARKER_SIZE;
}

static void usb_phy_init(void)
{
    // Configure USB PHY
    usb_phy_config_t phy_conf = {
        .controller = USB_PHY_CTRL_OTG,
        .otg_mode = USB_OTG_MODE_DEVICE,
        .target = USB_PHY_TARGET_INT,
#if CONFIG_TINYUSB_RHPORT_HS
        .otg_speed = USB_PHY_SPEED_HIGH,
#endif
    };
    usb_new_phy(&phy_conf, &s_uvc_device.phy_hdl);
}

static inline uint64_t get_time_100ns(void)
{
    return (uint64_t)esp_timer_get_time() * 10ULL;
}

static void tusb_device_task(void *arg)
{
    while (1) {
        EventBits_t uxBits = xEventGroupGetBits(s_uvc_device.event_group);
        if (uxBits & TUSB_EVENT_EXIT) {
            ESP_LOGI(TAG, "TUSB task exit");
            break;
        }
        /* The default tud_task() waits forever for an event, which prevents
         * UVC teardown from observing TUSB_EVENT_EXIT and forced every mode
         * switch through a five-second task-delete timeout. Poll with a short
         * bounded wait so disconnect/re-enumeration remains deterministic. */
        tud_task_ext(20, false);
    }
    xEventGroupSetBits(s_uvc_device.event_group, TUSB_EVENT_EXIT_DONE);
    vTaskDelete(NULL);
}

void tud_mount_cb(void)
{
    ESP_LOGI(TAG, "Mount");
}

// Invoked when device is unmounted
void tud_umount_cb(void)
{
    ESP_LOGI(TAG, "UN-Mount");
}

void tud_suspend_cb(bool remote_wakeup_en)
{
    (void)remote_wakeup_en;

    if (s_uvc_device.user_config[0].stop_cb) {
        s_uvc_device.user_config[0].stop_cb(s_uvc_device.user_config[0].cb_ctx);
    }
#if CONFIG_UVC_SUPPORT_TWO_CAM
    if (s_uvc_device.user_config[1].stop_cb) {
        s_uvc_device.user_config[1].stop_cb(s_uvc_device.user_config[1].cb_ctx);
    }
#endif
    ESP_LOGI(TAG, "Suspend");
}

// Invoked when usb bus is resumed
void tud_resume_cb(void)
{
    ESP_LOGI(TAG, "Resume");
}

#if (CFG_TUD_VIDEO)
//--------------------------------------------------------------------+
// USB Video
//--------------------------------------------------------------------+
static void video_task(void *arg)
{
    uint64_t next_frame_100ns = 0;
    uint32_t frame_num = 0;
    uint32_t frame_len = 0;
    uint32_t already_start = 0;
    uint32_t tx_busy = 0;
    uint8_t *uvc_buffer = s_uvc_device.user_config[0].uvc_buffer;
    uint32_t uvc_buffer_size = s_uvc_device.user_config[0].uvc_buffer_size;
    uvc_fb_t *pic = NULL;

    while (1) {
        EventBits_t uxBits = xEventGroupGetBits(s_uvc_device.event_group);
        if (uxBits & UVC1_EVENT_EXIT) {
            ESP_LOGI(TAG, "UVC task exit");
            break;
        }

        if (!tud_video_n_streaming(0, 0)) {
            if (pic) {
                s_uvc_device.user_config[0].fb_return_cb(
                    pic, s_uvc_device.user_config[0].cb_ctx);
                pic = NULL;
            }
            already_start = 0;
            next_frame_100ns = 0;
            frame_num = 0;
            /* Do not clear tx_busy merely because the host selected alt 0.
             * A later completion would remain queued and could release the
             * first frame after reopen. Completion or the class reset ACK is
             * the sole owner of this state transition. */
            vTaskDelay(1);
            continue;
        }

        if (!already_start) {
            already_start = 1;
            next_frame_100ns = get_time_100ns() +
                s_uvc_device.interval_100ns[0];
            ++s_uvc_stats.stream_starts;
        }

        uint64_t cur_100ns = get_time_100ns();
        if (cur_100ns < next_frame_100ns) {
            vTaskDelay(1);
            continue;
        }

        /* Native YUY2 is rendered directly into uvc_buffer, so it must wait
         * for the previous asynchronous transfer. JPEG capture uses a camera
         * framebuffer and can run while USB is still sending the immutable
         * previous snapshot; defer that wait until immediately before copy. */
        if (tx_busy && s_uvc_device.format[0] != UVC_FORMAT_JPEG) {
            uint32_t xfer_done = ulTaskNotifyTake(pdTRUE, 1);
            if (xfer_done == 0) {
                continue;
            }
            ++frame_num;
            tx_busy = 0;
        }

        /* Preserve the host's exact 100-ns cadence (e.g. 60 Hz is
         * 166,666 units, not a truncated 16 ms). If capture/USB transfer ran
         * late, skip missed opportunities instead of issuing catch-up bursts. */
        uint32_t period_100ns = s_uvc_device.interval_100ns[0];
        next_frame_100ns += period_100ns;
        cur_100ns = get_time_100ns();
        if (next_frame_100ns <= cur_100ns) {
            uint64_t missed = (cur_100ns - next_frame_100ns) /
                period_100ns + 1ULL;
            next_frame_100ns += missed * period_100ns;
        }
        ESP_LOGD(TAG, "frame %" PRIu32 " taking picture...", frame_num);
        ++s_uvc_stats.capture_attempts;
        pic = s_uvc_device.user_config[0].fb_get_cb(s_uvc_device.user_config[0].cb_ctx);
        if (pic) {
            ++s_uvc_stats.captured_frames;
            s_uvc_stats.last_frame_bytes = pic->len;
            ESP_LOGD(TAG, "Picture taken! Its size was: %zu bytes", pic->len);
        } else {
            ESP_LOGE(TAG, "Failed to capture picture");
            continue;
        }

        if (pic->len > uvc_buffer_size) {
            ESP_LOGW(TAG, "frame size is too big, dropping frame");
            s_uvc_device.user_config[0].fb_return_cb(pic, s_uvc_device.user_config[0].cb_ctx);
            pic = NULL;
            continue;
        }
        if (s_uvc_device.format[0] == UVC_FORMAT_JPEG &&
            !jpeg_structure_valid(pic->buf, pic->len)) {
            ++s_uvc_stats.source_rejects;
            ESP_LOGW(TAG, "camera returned a malformed JPEG header; dropping frame");
            s_uvc_device.user_config[0].fb_return_cb(
                pic, s_uvc_device.user_config[0].cb_ctx);
            pic = NULL;
            continue;
        }
        if (tx_busy) {
            /* Capture is complete and safely owned by `pic`. Wait only for
             * the prior USB snapshot to leave uvc_buffer, while still
             * observing graph close/teardown. This removes USB ACK latency
             * from the sensor's next-trigger critical path. */
            while (tx_busy) {
                uint32_t xfer_done = ulTaskNotifyTake(pdTRUE, 1);
                if (xfer_done != 0) {
                    ++frame_num;
                    tx_busy = 0;
                    break;
                }
                EventBits_t wait_bits = xEventGroupGetBits(s_uvc_device.event_group);
                if ((wait_bits & UVC1_EVENT_EXIT) ||
                    !tud_video_n_streaming(0, 0)) {
                    s_uvc_device.user_config[0].fb_return_cb(
                        pic, s_uvc_device.user_config[0].cb_ctx);
                    pic = NULL;
                    break;
                }
            }
            if (!pic) continue;
        }
        frame_len = pic->len;
        /* TinyUSB consumes the frame asynchronously.  The camera driver may
         * recycle a returned framebuffer while USB is still packetizing it,
         * which produces valid-looking UVC frames with corrupted JPEG scan
         * data.  Copy into the UVC-owned buffer, return the scarce camera
         * framebuffer immediately, then transfer from stable storage. */
        /* Some producers (notably native-Y8 to YUY2) render directly into
         * this transfer buffer. JPEG camera framebuffers still take the
         * immutable snapshot copy required for asynchronous USB delivery. */
        if (s_uvc_device.format[0] == UVC_FORMAT_JPEG) {
            size_t timed_len = jpeg_copy_with_timing(
                uvc_buffer, uvc_buffer_size, pic);
            if (timed_len == 0) {
                ++s_uvc_stats.source_rejects;
                s_uvc_device.user_config[0].fb_return_cb(
                    pic, s_uvc_device.user_config[0].cb_ctx);
                pic = NULL;
                ESP_LOGW(TAG, "could not attach JPEG timing metadata; dropping frame");
                continue;
            }
            frame_len = (uint32_t)timed_len;
        } else if (pic->buf != uvc_buffer) {
            memcpy(uvc_buffer, pic->buf, frame_len);
        }
        s_uvc_device.user_config[0].fb_return_cb(
            pic, s_uvc_device.user_config[0].cb_ctx);
        pic = NULL;
        if (tud_video_n_frame_xfer(0, 0, (void *)uvc_buffer, frame_len)) {
            tx_busy = 1;
            ++s_uvc_stats.transfer_starts;
            ESP_LOGD(TAG, "frame %" PRIu32 " transfer start, size %" PRIu32,
                     frame_num, frame_len);
        } else {
            ++s_uvc_stats.transfer_rejects;
            /* A host can close/reconfigure the graph between streaming() and
             * frame_xfer(). Never enter the completion wait unless TinyUSB
             * accepted the frame; otherwise this task wedges permanently. */
            ESP_LOGW(TAG, "frame transfer not accepted; retrying");
            vTaskDelay(1);
        }
    }

    if (pic) {
        s_uvc_device.user_config[0].fb_return_cb(
            pic, s_uvc_device.user_config[0].cb_ctx);
    }

    xEventGroupSetBits(s_uvc_device.event_group, UVC1_EVENT_EXIT_DONE);
    vTaskDelete(NULL);
}

#if CONFIG_UVC_SUPPORT_TWO_CAM
static void video_task2(void *arg)
{
    uint64_t next_frame_100ns = 0;
    uint32_t frame_num = 0;
    uint32_t frame_len = 0;
    uint32_t already_start = 0;
    uint32_t tx_busy = 0;
    uint8_t *uvc_buffer = s_uvc_device.user_config[1].uvc_buffer;
    uint32_t uvc_buffer_size = s_uvc_device.user_config[1].uvc_buffer_size;
    uvc_fb_t *pic = NULL;

    while (1) {
        EventBits_t uxBits = xEventGroupGetBits(s_uvc_device.event_group);
        if (uxBits & UVC2_EVENT_EXIT) {
            ESP_LOGI(TAG, "UVC2 task exit");
            break;
        }

        if (!tud_video_n_streaming(1, 0)) {
            already_start = 0;
            next_frame_100ns = 0;
            frame_num = 0;
            tx_busy = 0;
            vTaskDelay(1);
            continue;
        }

        if (!already_start) {
            already_start = 1;
            next_frame_100ns = get_time_100ns() +
                s_uvc_device.interval_100ns[1];
        }

        uint64_t cur_100ns = get_time_100ns();
        if (cur_100ns < next_frame_100ns) {
            vTaskDelay(1);
            continue;
        }

        if (tx_busy) {
            uint32_t xfer_done = ulTaskNotifyTake(pdTRUE, 1);
            if (xfer_done == 0) {
                continue;
            }
            ++frame_num;
            tx_busy = 0;
        }

        uint32_t period_100ns = s_uvc_device.interval_100ns[1];
        next_frame_100ns += period_100ns;
        cur_100ns = get_time_100ns();
        if (next_frame_100ns <= cur_100ns) {
            uint64_t missed = (cur_100ns - next_frame_100ns) /
                period_100ns + 1ULL;
            next_frame_100ns += missed * period_100ns;
        }
        ESP_LOGD(TAG, "frame %" PRIu32 " taking picture...", frame_num);
        pic = s_uvc_device.user_config[1].fb_get_cb(s_uvc_device.user_config[1].cb_ctx);
        if (pic) {
            ESP_LOGD(TAG, "Picture taken! Its size was: %zu bytes", pic->len);
        } else {
            ESP_LOGE(TAG, "Failed to capture picture");
            continue;
        }

        if (pic->len > uvc_buffer_size) {
            ESP_LOGW(TAG, "frame size is too big, dropping frame");
            s_uvc_device.user_config[1].fb_return_cb(pic, s_uvc_device.user_config[1].cb_ctx);
            continue;
        }
        frame_len = pic->len;
        memcpy(uvc_buffer, pic->buf, frame_len);
        s_uvc_device.user_config[1].fb_return_cb(pic, s_uvc_device.user_config[1].cb_ctx);
        if (tud_video_n_frame_xfer(1, 0, (void *)uvc_buffer, frame_len)) {
            tx_busy = 1;
            ESP_LOGD(TAG, "frame %" PRIu32 " transfer start, size %" PRIu32,
                     frame_num, frame_len);
        } else {
            ESP_LOGW(TAG, "UVC2 frame transfer not accepted; retrying");
            vTaskDelay(1);
        }
    }

    xEventGroupSetBits(s_uvc_device.event_group, UVC2_EVENT_EXIT_DONE);
    vTaskDelete(NULL);
}
#endif

void tud_video_frame_xfer_complete_cb(uint_fast8_t ctl_idx, uint_fast8_t stm_idx)
{
    (void)ctl_idx;
    (void)stm_idx;
    ++s_uvc_stats.transfer_completions;
    xTaskNotifyGive(s_uvc_device.uvc_task_hdl[ctl_idx]);
}

void tud_video_frame_xfer_error_cb(uint_fast8_t ctl_idx, uint_fast8_t stm_idx)
{
    (void)stm_idx;
    ++s_uvc_stats.packet_errors;
    /* Release the immutable UVC buffer just like a completed frame. */
    xTaskNotifyGive(s_uvc_device.uvc_task_hdl[ctl_idx]);
}

int tud_video_commit_cb(uint_fast8_t ctl_idx, uint_fast8_t stm_idx,
                        video_probe_and_commit_control_t const *parameters)
{
    (void)ctl_idx;
    (void)stm_idx;
    /* convert unit to ms from 100 ns */
    ESP_LOGI(TAG, "bFrameIndex: %u", parameters->bFrameIndex);
    ESP_LOGI(TAG, "dwFrameInterval: %" PRIu32 "", parameters->dwFrameInterval);
    ++s_uvc_stats.commits;
    s_uvc_stats.last_frame_index = parameters->bFrameIndex;
    s_uvc_stats.last_interval_100ns = parameters->dwFrameInterval;
    /* Native grayscale uses a runtime descriptor with one QVGA frame. The
     * compile-time UVC_FRAMES_INFO table describes the MJPEG descriptor, so
     * interpreting gray frame index 1 through that table incorrectly turns
     * the host's QVGA/6 request into VGA/30 and makes on_start reject it. */
    const bool gray = s_uvc_device.format[ctl_idx] == UVC_FORMAT_GRAY;
    if (parameters->bFrameIndex == 0 ||
        (gray ? parameters->bFrameIndex > 1 : parameters->bFrameIndex > UVC_FRAME_NUM)) {
        return VIDEO_ERROR_OUT_OF_RANGE;
    }
    int frame_index = parameters->bFrameIndex - 1;
    /* Stop before re-start to avoid sensor double-init on re-commit. */
    if (s_uvc_device.user_config[ctl_idx].stop_cb) {
        s_uvc_device.user_config[ctl_idx].stop_cb(s_uvc_device.user_config[ctl_idx].cb_ctx);
    }
    const int width = gray ? 320 : UVC_FRAMES_INFO[ctl_idx][frame_index].width;
    const int height = gray ? 240 : UVC_FRAMES_INFO[ctl_idx][frame_index].height;
    uint32_t requested_interval = parameters->dwFrameInterval;
    if (requested_interval == 0) {
        requested_interval = 10000000U /
            (gray ? 6 : UVC_FRAMES_INFO[ctl_idx][frame_index].rate);
    }
    s_uvc_device.interval_100ns[ctl_idx] = requested_interval;
    const int rate = gray ? 6 :
        (int)((10000000ULL + requested_interval / 2U) /
              requested_interval);
    esp_err_t ret = s_uvc_device.user_config[ctl_idx].start_cb(
        s_uvc_device.format[ctl_idx], width, height, rate,
        s_uvc_device.user_config[ctl_idx].cb_ctx);

    if (ret != ESP_OK) {
        ESP_LOGE(TAG, "camera init failed");
        return VIDEO_ERROR_OUT_OF_RANGE;
    }
    /* Windows reuses a bulk endpoint across DirectShow graph opens. Arm a
     * reset only after camera configuration succeeds; the video class consumes
     * it at CONTROL_STAGE_ACK, after EP0's COMMIT status transaction finishes. */
    if (!tud_video_n_streaming_reset_deferred(ctl_idx, stm_idx)) {
        ESP_LOGE(TAG, "could not arm UVC streaming endpoint reset");
        return VIDEO_ERROR_UNKNOWN;
    }
    return VIDEO_ERROR_NONE;
}
#endif

esp_err_t uvc_device_config(int index, uvc_device_config_t *config)
{
    ESP_RETURN_ON_FALSE(index < UVC_CAM_NUM, ESP_ERR_INVALID_ARG, TAG, "index is invalid");
    ESP_RETURN_ON_FALSE(config != NULL, ESP_ERR_INVALID_ARG, TAG, "config is NULL");
    ESP_RETURN_ON_FALSE(config->start_cb != NULL, ESP_ERR_INVALID_ARG, TAG, "start_cb is NULL");
    ESP_RETURN_ON_FALSE(config->fb_get_cb != NULL, ESP_ERR_INVALID_ARG, TAG, "fb_get_cb is NULL");
    ESP_RETURN_ON_FALSE(config->fb_return_cb != NULL, ESP_ERR_INVALID_ARG, TAG, "fb_return_cb is NULL");
    ESP_RETURN_ON_FALSE(config->stop_cb != NULL, ESP_ERR_INVALID_ARG, TAG, "stop_cb is NULL");
    ESP_RETURN_ON_FALSE(config->uvc_buffer != NULL, ESP_ERR_INVALID_ARG, TAG, "uvc_buffer is NULL");
    ESP_RETURN_ON_FALSE(config->uvc_buffer_size > 0, ESP_ERR_INVALID_ARG, TAG, "uvc_buffer_size is 0");

    s_uvc_device.user_config[index] = *config;
    s_uvc_device.interval_100ns[index] = 10000000U /
        (index == 0 ? UVC_CAM1_FRAME_RATE : UVC_CAM2_FRAME_RATE);
    s_uvc_device.uvc_init[index] = true;
    return ESP_OK;
}

esp_err_t uvc_device_init(void)
{
    ESP_RETURN_ON_FALSE(s_uvc_device.uvc_init[0], ESP_ERR_INVALID_STATE, TAG, "uvc device 0 not init");
#if CONFIG_UVC_SUPPORT_TWO_CAM
    ESP_RETURN_ON_FALSE(s_uvc_device.uvc_init[1], ESP_ERR_INVALID_STATE, TAG, "uvc device 1 not init, if not use, please disable CONFIG_UVC_SUPPORT_TWO_CAM");
#endif

    memset((void *)&s_uvc_stats, 0, sizeof(s_uvc_stats));
    s_uvc_device.format[0] = s_uvc_device.user_config[0].format;

#if CONFIG_UVC_SUPPORT_TWO_CAM
#if CONFIG_FORMAT_MJPEG_CAM2
    s_uvc_device.format[1] = UVC_FORMAT_JPEG;
#elif CONFIG_FORMAT_H264_CAM2
    s_uvc_device.format[1] = UVC_FORMAT_H264;
#endif
#endif

    s_uvc_device.event_group = xEventGroupCreate();
    if (s_uvc_device.event_group == NULL) {
        ESP_LOGE(TAG, "Failed to create event group");
        return ESP_FAIL;
    }

    // init device stack on configured roothub port
    usb_phy_init();
    bool usb_init = tusb_init();
    if (!usb_init) {
        ESP_LOGE(TAG, "USB Device Stack Init Fail");
        vEventGroupDelete(s_uvc_device.event_group);
        s_uvc_device.event_group = NULL;
        return ESP_FAIL;
    }

    BaseType_t core_id = (CONFIG_UVC_TINYUSB_TASK_CORE < 0) ? tskNO_AFFINITY : CONFIG_UVC_TINYUSB_TASK_CORE;
    xTaskCreatePinnedToCore(tusb_device_task, "TinyUSB", 4096, NULL, CONFIG_UVC_TINYUSB_TASK_PRIORITY, &s_uvc_device.tusb_task_hdl, core_id);
#if (CFG_TUD_VIDEO)
    core_id = (CONFIG_UVC_CAM1_TASK_CORE < 0) ? tskNO_AFFINITY : CONFIG_UVC_CAM1_TASK_CORE;
    xTaskCreatePinnedToCore(video_task, "UVC", 4096, NULL, CONFIG_UVC_CAM1_TASK_PRIORITY, &s_uvc_device.uvc_task_hdl[0], core_id);
#if CONFIG_UVC_SUPPORT_TWO_CAM
    core_id = (CONFIG_UVC_CAM2_TASK_CORE < 0) ? tskNO_AFFINITY : CONFIG_UVC_CAM2_TASK_CORE;
    xTaskCreatePinnedToCore(video_task2, "UVC2", 4096, NULL, CONFIG_UVC_CAM2_TASK_PRIORITY, &s_uvc_device.uvc_task_hdl[1], core_id);
#endif
#endif
    ESP_LOGI(TAG, "UVC Device Start, Version: %d.%d.%d", USB_DEVICE_UVC_VER_MAJOR, USB_DEVICE_UVC_VER_MINOR, USB_DEVICE_UVC_VER_PATCH);
    return ESP_OK;
}

uvc_format_t uvc_device_get_format(int index)
{
    if (index < 0 || index >= UVC_CAM_NUM) return UVC_FORMAT_JPEG;
    return s_uvc_device.user_config[index].format;
}

void uvc_device_get_stats(uvc_device_stats_t *stats)
{
    if (!stats) return;
    memcpy(stats, (const void *)&s_uvc_stats, sizeof(*stats));
}

esp_err_t uvc_device_deinit(void)
{
    ESP_RETURN_ON_FALSE(s_uvc_device.uvc_init[0], ESP_ERR_INVALID_STATE, TAG, "uvc device 0 not init");
#if CONFIG_UVC_SUPPORT_TWO_CAM
    ESP_RETURN_ON_FALSE(s_uvc_device.uvc_init[1], ESP_ERR_INVALID_STATE, TAG, "uvc device 1 not init, if not use, please disable CONFIG_UVC_SUPPORT_TWO_CAM");
#endif
    ESP_RETURN_ON_FALSE(s_uvc_device.event_group != NULL, ESP_ERR_INVALID_STATE, TAG, "event group is NULL");

    /* Tell the host before dismantling tasks/endpoints. This lets Windows tear
     * down its DirectShow graph promptly instead of retaining a stale handle. */
    tud_disconnect();

    // Stop UVC tasks first
    xEventGroupSetBits(s_uvc_device.event_group, UVC1_EVENT_EXIT);
    EventBits_t video_bits = xEventGroupWaitBits(
        s_uvc_device.event_group, UVC1_EVENT_EXIT_DONE, pdTRUE, pdTRUE,
        pdMS_TO_TICKS(6000));
    if (!(video_bits & UVC1_EVENT_EXIT_DONE)) {
        /* Do not delete the event group, USB stack, or camera storage while a
         * video callback may still own them. Return a bounded failure so the
         * caller can report/recover instead of hanging the control plane. */
        ESP_LOGE(TAG, "UVC video task did not stop within 6s");
        return ESP_ERR_TIMEOUT;
    }
#if CONFIG_UVC_SUPPORT_TWO_CAM
    xEventGroupSetBits(s_uvc_device.event_group, UVC2_EVENT_EXIT);
    video_bits = xEventGroupWaitBits(s_uvc_device.event_group,
                                     UVC2_EVENT_EXIT_DONE, pdTRUE, pdTRUE,
                                     pdMS_TO_TICKS(6000));
    if (!(video_bits & UVC2_EVENT_EXIT_DONE)) {
        ESP_LOGE(TAG, "UVC2 video task did not stop within 6s");
        return ESP_ERR_TIMEOUT;
    }
#endif

    // Call user stop callbacks
    if (s_uvc_device.user_config[0].stop_cb) {
        s_uvc_device.user_config[0].stop_cb(s_uvc_device.user_config[0].cb_ctx);
    }
#if CONFIG_UVC_SUPPORT_TWO_CAM
    if (s_uvc_device.user_config[1].stop_cb) {
        s_uvc_device.user_config[1].stop_cb(s_uvc_device.user_config[1].cb_ctx);
    }
#endif

    // Stop TinyUSB task
    xEventGroupSetBits(s_uvc_device.event_group, TUSB_EVENT_EXIT);
    EventBits_t bits = xEventGroupWaitBits(s_uvc_device.event_group, TUSB_EVENT_EXIT_DONE, pdTRUE, pdTRUE, pdMS_TO_TICKS(5000));
    if (!(bits & TUSB_EVENT_EXIT_DONE)) {
        ESP_LOGW(TAG, "TinyUSB task exit timeout (5s), force delete");
        if (s_uvc_device.tusb_task_hdl) {
            vTaskDelete(s_uvc_device.tusb_task_hdl);
            s_uvc_device.tusb_task_hdl = NULL;
        }
    }

    // Clean up event group
    vEventGroupDelete(s_uvc_device.event_group);
    s_uvc_device.event_group = NULL;

    // Teardown USB stack
    tusb_teardown();
    if (s_uvc_device.phy_hdl) {
        usb_del_phy(s_uvc_device.phy_hdl);
        s_uvc_device.phy_hdl = NULL;
    }

    // Reset initialization flags
    memset(s_uvc_device.uvc_init, 0, sizeof(s_uvc_device.uvc_init));

    ESP_LOGI(TAG, "UVC Device Deinit");
    return ESP_OK;
}
