/*
 * cam_console.c -- the UART knobs.
 *
 * One `cam` command with subcommands rather than a dozen top-level commands:
 * it keeps the help output readable and matches how the tracker's console is
 * already driven, so scripts look the same on both.
 */

#include "cam_console.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cam.h"
#include "esp_console.h"
#include "esp_err.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "soc/rtc_cntl_reg.h"
#include "uvc.h"

static void print_settings(void)
{
    cam_settings_t s;
    esp_err_t err = cam_settings(&s);
    if (err != ESP_OK) {
        printf("camera not running (%s)\n", esp_err_to_name(err));
        return;
    }
    printf("sensor:   %s (PID 0x%02x) detected on %s\n",
           s.sensor, s.pid, s.preset);
    printf("frame:    %ux%u  xclk=%" PRIu32 " Hz\n",
           s.width, s.height, s.xclk_hz);
    printf("quality:  %d  (0-63, LOWER is better)\n", s.quality);
    if (s.exposure < 0) printf("exposure: auto (AEC on)\n");
    else                printf("exposure: %d rows\n", s.exposure);
    if (s.gain < 0) printf("gain:     auto (AGC on)\n");
    else            printf("gain:     %d\n", s.gain);
    if (s.wb < 0) printf("wb:       auto (AWB on)\n");
    else          printf("wb:       mode %d\n", s.wb);
}

static void print_pins(void)
{
    int found = cam_detected_preset();
    for (size_t i = 0; i < cam_pins_count(); i++) {
        const cam_pins_t *p = cam_pins_at(i);
        printf("%c %u  %-20s xclk=%d sda=%d scl=%d pclk=%d\n",
               (int)i == found ? '*' : ' ',
               (unsigned)i, p->name, p->xclk, p->sda, p->scl, p->pclk);
    }
    if (found < 0) printf("(no sensor detected on any preset)\n");
}

/* Parse "auto" or an integer. Returns false when the token is neither, so a
 * typo is reported instead of silently becoming 0 - "cam gain 0" and a
 * mistyped "cam gain o" must not mean the same thing. */
static bool parse_auto_or_int(const char *s, int *out)
{
    if (strcmp(s, "auto") == 0) { *out = -1; return true; }
    char *end = NULL;
    long v = strtol(s, &end, 10);
    if (end == s || *end != '\0') return false;
    *out = (int)v;
    return true;
}

static int report(const char *what, esp_err_t err)
{
    if (err == ESP_OK) { printf("%s ok\n", what); return 0; }
    printf("%s FAILED: %s\n", what, esp_err_to_name(err));
    return 1;
}

/* Emit the JPEG as base64 between markers so a script can pull the image off
 * the console. Chunked because a 60 KB single write overruns the UART FIFO. */
static void emit_base64(const uint8_t *jpeg, size_t len, void *ctx)
{
    (void)ctx;
    static const char B64[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    printf("-----BEGIN JPEG %u-----\n", (unsigned)len);
    char line[77];
    size_t col = 0;
    for (size_t i = 0; i < len; i += 3) {
        uint32_t v = (uint32_t)jpeg[i] << 16;
        if (i + 1 < len) v |= (uint32_t)jpeg[i + 1] << 8;
        if (i + 2 < len) v |= jpeg[i + 2];

        line[col++] = B64[(v >> 18) & 0x3f];
        line[col++] = B64[(v >> 12) & 0x3f];
        line[col++] = i + 1 < len ? B64[(v >> 6) & 0x3f] : '=';
        line[col++] = i + 2 < len ? B64[v & 0x3f] : '=';

        if (col >= 76) {
            line[col] = '\0';
            printf("%s\n", line);
            fflush(stdout);
            col = 0;
        }
    }
    if (col) {
        line[col] = '\0';
        printf("%s\n", line);
    }
    printf("-----END JPEG-----\n");
    fflush(stdout);
}

static int cmd_cam(int argc, char **argv)
{
    if (argc < 2) { print_settings(); return 0; }
    const char *sub = argv[1];

    if (strcmp(sub, "show") == 0) { print_settings(); return 0; }
    if (strcmp(sub, "stats") == 0) { uvc_print_stats(); return 0; }

    if (strcmp(sub, "pins") == 0) { print_pins(); return 0; }

    if (strcmp(sub, "grab") == 0) {
        return report("grab", camtest_grab(emit_base64, NULL));
    }

    if (strcmp(sub, "res") == 0) {
        if (argc < 3) { printf("usage: cam res <qvga|vga|svga|hd>\n"); return 1; }
        uint16_t w = 0, h = 0;
        if      (strcmp(argv[2], "qvga") == 0) { w = 320;  h = 240; }
        else if (strcmp(argv[2], "vga")  == 0) { w = 640;  h = 480; }
        else if (strcmp(argv[2], "svga") == 0) { w = 800;  h = 600; }
        else if (strcmp(argv[2], "hd")   == 0) { w = 1280; h = 720; }
        else { printf("unknown resolution `%s`\n", argv[2]); return 1; }
        cam_settings_t s;
        int quality = cam_settings(&s) == ESP_OK ? s.quality : 12;
        return report("res", cam_restart(w, h, quality));
    }

    if (strcmp(sub, "quality") == 0) {
        if (argc < 3) { printf("usage: cam quality <0-63, lower is better>\n"); return 1; }
        return report("quality", cam_set_quality(atoi(argv[2])));
    }

    if (strcmp(sub, "exposure") == 0) {
        int v;
        if (argc < 3 || !parse_auto_or_int(argv[2], &v)) {
            printf("usage: cam exposure <auto|rows>\n"); return 1;
        }
        return report("exposure", cam_set_exposure(v));
    }

    if (strcmp(sub, "gain") == 0) {
        int v;
        if (argc < 3 || !parse_auto_or_int(argv[2], &v)) {
            printf("usage: cam gain <auto|0-30>\n"); return 1;
        }
        return report("gain", cam_set_gain(v));
    }

    if (strcmp(sub, "wb") == 0) {
        int v;
        if (argc < 3 || !parse_auto_or_int(argv[2], &v)) {
            printf("usage: cam wb <auto|0-4>\n"); return 1;
        }
        return report("wb", cam_set_wb(v));
    }

    printf("usage: cam [show|stats|pins|grab|res|quality|exposure|gain|wb]\n");
    return 1;
}

/* Reboot into ROM download mode so the board can be reflashed over the same
 * OTG cable. Without this, flashing needs physical BOOT-button access:
 * TinyUSB's CDC ignores the 1200-baud touch, and esptool's DTR/RTS sequence
 * does nothing on a USB-CDC port that the app itself implements.
 *
 * RTC_CNTL_FORCE_DOWNLOAD_BOOT survives the reset and makes the ROM enter the
 * serial downloader instead of the app. Same register IDF's own usb_console
 * writes for its "reboot to bootloader" path. */
static int cmd_reboot(int argc, char **argv)
{
    bool download = argc > 1 && strcmp(argv[1], "download") == 0;
    printf("rebooting%s...\n", download ? " into download mode" : "");
    fflush(stdout);
    vTaskDelay(pdMS_TO_TICKS(300));

    if (download) {
        REG_WRITE(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
    }
    esp_restart();
    return 0;
}

void cam_console_register(void)
{
    const esp_console_cmd_t cmd = {
        .command = "cam",
        .help = "Camera knobs: show|stats|pins|res|quality|exposure|gain|wb",
        .hint = "<subcommand> [value]",
        .func = &cmd_cam,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&cmd));

    const esp_console_cmd_t reboot = {
        .command = "reboot",
        .help = "Restart; `reboot download` enters ROM download mode for flashing",
        .hint = "[download]",
        .func = &cmd_reboot,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&reboot));
}
