/*
 * camera_cmd.c -- see camera_cmd.h.
 *
 * Console commands:
 *   cam detect                 probe all pin presets, report sensor
 *   cam on [vga|sxga]          start JPEG TCP server at the resolution
 *   cam off                    stop server + camera
 *   cam exp <level>            manual exposure (-1 = auto)
 *   intrinsic get [vga|sxga]   print stored K,D
 *   intrinsic clear [vga|sxga] erase stored intrinsic
 *   intrinsic set <res> <K:9> <D:8> <w> <h> <pid> <reproj>
 *                             (used by the PC calibration tool; K and D are
 *                              comma-separated doubles)
 */
#include "camera_cmd.h"

// The camera subsystem is always enabled on the thesis ESP32-S3 boards (all
// have PSRAM + a DVP sensor). The original Kconfig guard
// (#if CONFIG_FTMCS_CAMERA_ENABLE) was being dropped by the build system
// despite being =y in sdkconfig, so the command never registered. The
// hardware is fixed, so compile the camera console commands unconditionally.
#include <stdlib.h>
#include <string.h>

#include "argtable3/argtable3.h"
#include "esp_console.h"
#include "esp_log.h"
#include "esp_wifi.h"

#include "camera_capture.h"
#include "camera_server.h"
#include "centroid_packet.h"
#include "mesh_cmd.h"
#include "mode_ctrl.h"
#include "strobe_gpio.h"
#include "sync_capture.h"
#include "intrinsic_store.h"

static const char *TAG = "camera_cmd";

/* ---- cam command (subcommand-style via first string arg) ---- */
static struct {
    struct arg_str *sub;
    struct arg_str *a1;
    struct arg_int *a1i;
    struct arg_end *end;
} cam_args;

static int cmd_cam(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&cam_args);
    if (nerr != 0 || cam_args.sub->count == 0) {
        printf("usage: cam <detect|on|off|exp>\n");
        return 1;
    }
    const char *sub = cam_args.sub->sval[0];

    if (strcmp(sub, "detect") == 0) {
        cam_detect_result_t r = camera_detect();
        printf("detect: ok=%d sensor=%s pid=0x%04x preset=%d (%s)\n",
               r.ok, r.sensor_name, r.pid, r.preset, r.preset_name);
        return r.ok ? 0 : 1;
    }
    if (strcmp(sub, "on") == 0) {
        cam_res_t res = CAM_RES_VGA;
        if (cam_args.a1->count >= 1 && strcmp(cam_args.a1->sval[0], "sxga") == 0) {
            res = CAM_RES_SXGA;
        }
        bool ok = camera_server_start(res);
        printf("cam on %s: %s\n", res == CAM_RES_SXGA ? "sxga" : "vga",
               ok ? "started" : "FAILED");
        return ok ? 0 : 1;
    }
    if (strcmp(sub, "off") == 0) {
        camera_server_stop();
        printf("cam off\n");
        return 0;
    }
    if (strcmp(sub, "exp") == 0) {
        if (cam_args.a1i->count < 1) {
            printf("usage: cam exp <level>   (-1 = auto)\n");
            return 1;
        }
        camera_set_exposure(cam_args.a1i->ival[0]);
        return 0;
    }
    printf("unknown cam subcommand: %s\n", sub);
    return 1;
}

/* ---- intrinsic command ---- */
static struct {
    struct arg_str *sub;
    struct arg_str *res;
    struct arg_str *K;     /* "fx,0,cx,0,fy,cy,0,0,1" */
    struct arg_str *D;     /* "k1,k2,p1,p2,k3,k4,k5,k6" */
    struct arg_int *w;
    struct arg_int *h;
    struct arg_int *pid;
    struct arg_dbl *reproj;
    struct arg_end *end;
} intr_args;

static cam_res_t parse_res(const char *s)
{
    return (s && strcmp(s, "sxga") == 0) ? CAM_RES_SXGA : CAM_RES_VGA;
}

/* parse "a,b,c,..." into double[]; returns count or -1 */
static int parse_doubles(const char *s, double *out, int max)
{
    int n = 0;
    char buf[256];
    strncpy(buf, s, sizeof(buf) - 1);
    buf[sizeof(buf) - 1] = '\0';
    char *tok = strtok(buf, ",");
    while (tok && n < max) {
        out[n++] = strtod(tok, NULL);
        tok = strtok(NULL, ",");
    }
    return n;
}

static int cmd_intrinsic(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&intr_args);
    if (nerr != 0 || intr_args.sub->count == 0) {
        printf("usage: intrinsic <get|clear|set ...>\n");
        return 1;
    }
    const char *sub = intr_args.sub->sval[0];

    if (strcmp(sub, "get") == 0) {
        cam_res_t r = intr_args.res->count ? parse_res(intr_args.res->sval[0])
                                            : CAM_RES_VGA;
        intrinsic_print(r);
        /* also print the other one if no res was given */
        if (!intr_args.res->count) intrinsic_print(CAM_RES_SXGA);
        return 0;
    }
    if (strcmp(sub, "clear") == 0) {
        cam_res_t r = intr_args.res->count ? parse_res(intr_args.res->sval[0])
                                            : CAM_RES_VGA;
        intrinsic_clear(r);
        return 0;
    }
    if (strcmp(sub, "set") == 0) {
        if (intr_args.K->count == 0 || intr_args.D->count == 0 ||
            intr_args.w->count == 0 || intr_args.h->count == 0 ||
            intr_args.pid->count == 0) {
            printf("usage: intrinsic set <vga|sxga> <K:9csv> <D:8csv> "
                   "<w> <h> <pid> [reproj]\n");
            return 1;
        }
        cam_res_t r = parse_res(intr_args.res->sval[0]);
        double K[9] = {0}, D[8] = {0};
        int nk = parse_doubles(intr_args.K->sval[0], K, 9);
        int nd = parse_doubles(intr_args.D->sval[0], D, 8);
        if (nk != 9) {
            printf("K must have 9 values (got %d)\n", nk);
            return 1;
        }
        if (nd > 8) nd = 8;
        double reproj = intr_args.reproj->count ? intr_args.reproj->dval[0] : 0.0;
        bool ok = intrinsic_set(r, K, D,
                                (uint16_t)intr_args.w->ival[0],
                                (uint16_t)intr_args.h->ival[0],
                                (uint16_t)intr_args.pid->ival[0],
                                reproj);
        return ok ? 0 : 1;
    }
    printf("unknown intrinsic subcommand: %s\n", sub);
    return 1;
}

/* ---- collector command: set the PC UDP destination at runtime ---- */
static struct {
    struct arg_str *ip;
    struct arg_end *end;
} collector_args;

static int cmd_collector(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&collector_args);
    if (nerr != 0 || collector_args.ip->count == 0) {
        printf("collector: see current target in boot log (default %s:%d)\n",
               CONFIG_FTMCS_TELEMETRY_UDP_HOST, CONFIG_FTMCS_TELEMETRY_UDP_PORT);
        return 0;
    }
    centroid_packet_set_host(collector_args.ip->sval[0]);
    return 0;
}

/* ---- rssi command: print current STA RSSI to the joined AP (antenna/link diagnostic) ---- */
static int cmd_rssi(int argc, char **argv)
{
    (void)argc; (void)argv;
    wifi_ap_record_t ap;
    if (esp_wifi_sta_get_ap_info(&ap) == ESP_OK) {
        printf("rssi=%d dBm  bssid=%02x:%02x:%02x:%02x:%02x:%02x  ch=%d\n",
               (int)ap.rssi, ap.bssid[0], ap.bssid[1], ap.bssid[2],
               ap.bssid[3], ap.bssid[4], ap.bssid[5], (int)ap.primary);
    } else {
        printf("rssi: STA not associated\n");
    }
    return 0;
}

/* ---- mode command: the single mode switch (local + mesh broadcast) ---- */
static struct {
    struct arg_str *m;       /* live | 1hz | frame | off */
    struct arg_int *value;   /* fps (live) or period_ms (frame) */
    struct arg_lit *nomesh;  /* --nomesh: apply locally only, don't broadcast */
    struct arg_end *end;
} mode_args;

static int str_to_mode(const char *s, strobe_mode_t *out)
{
    if (!s) return 0;
    if (strcmp(s, "live") == 0) { *out = STROBE_LIVE_TRACK; return 1; }
    if (strcmp(s, "1hz") == 0 || strcmp(s, "timesync") == 0) { *out = STROBE_1HZ; return 1; }
    if (strcmp(s, "frame") == 0) { *out = STROBE_FRAME_SYNC; return 1; }
    if (strcmp(s, "uvc") == 0) { *out = STROBE_UVC; return 1; }
    if (strcmp(s, "off") == 0 || strcmp(s, "idle") == 0) { *out = STROBE_OFF; return 1; }
    return 0;
}

static int cmd_mode(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&mode_args);
    if (nerr != 0 || mode_args.m->count == 0) {
        printf("mode: %s (threshold=%u width=%luus)\n",
               strobe_gpio_mode_name(strobe_gpio_get_mode()),
               mode_ctrl_get_threshold(),
               (unsigned long)strobe_gpio_get_width_us());
        return 0;
    }
    strobe_mode_t m;
    if (!str_to_mode(mode_args.m->sval[0], &m)) {
        printf("usage: mode <live [fps]|1hz|frame [period_ms]|uvc|off> [--nomesh]\n");
        return 1;
    }
    uint16_t value = mode_args.value->count ? (uint16_t)mode_args.value->ival[0] : 0;

    /* Apply locally first. */
    if (!mode_ctrl_apply(m, value)) return 1;

    /* Broadcast to all other nodes unless --nomesh. */
    if (!(mode_args.nomesh && mode_args.nomesh->count)) {
        mesh_cmd_broadcast(MESH_CMD_MODE, (uint8_t)m, value);
    }
    return 0;
}

/* ---- strobe command: GPIO pulse-width tuning (and manual mode query) ---- */
static struct {
    struct arg_str *sub;     /* width | on | off */
    struct arg_int *width;
    struct arg_end *end;
} strobe_args;

static int cmd_strobe(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&strobe_args);
    if (nerr != 0 || strobe_args.sub->count == 0) {
        printf("strobe mode=%s width=%luus\n",
               strobe_gpio_mode_name(strobe_gpio_get_mode()),
               (unsigned long)strobe_gpio_get_width_us());
        return 0;
    }
    const char *sub = strobe_args.sub->sval[0];
    if (strcmp(sub, "width") == 0) {
        if (strobe_args.width->count == 0) {
            printf("width = %lu us\n", (unsigned long)strobe_gpio_get_width_us());
        } else {
            strobe_gpio_set_width_us((uint32_t)strobe_args.width->ival[0]);
        }
    } else if (strcmp(sub, "thresh") == 0) {
        if (strobe_args.width->count == 0) {
            printf("threshold = %u\n", mode_ctrl_get_threshold());
        } else {
            mode_ctrl_set_threshold((uint8_t)strobe_args.width->ival[0]);
        }
    } else {
        printf("usage: strobe <width [us]|thresh [0-255]>\n");
        return 1;
    }
    return 0;
}

/* ---- sync_cap command: time-synchronized capture scheduler (kept for compat) ---- */
static struct {
    struct arg_str *sub;     /* on | off */
    struct arg_int *period;
    struct arg_str *res;
    struct arg_end *end;
} scap_args;

static int cmd_sync_cap(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&scap_args);
    if (nerr != 0 || scap_args.sub->count == 0) {
        printf("sync_cap %s\n", sync_capture_running() ? "RUNNING" : "stopped");
        return 0;
    }
    const char *sub = scap_args.sub->sval[0];
    if (strcmp(sub, "on") == 0) {
        uint32_t period = (scap_args.period->count)
                        ? (uint32_t)scap_args.period->ival[0]
                        : CONFIG_FTMCS_SYNC_CAPTURE_DEFAULT_PERIOD_MS;
        cam_res_t res = CAM_RES_VGA;
        if (scap_args.res->count && strcmp(scap_args.res->sval[0], "sxga") == 0) {
            res = CAM_RES_SXGA;
        }
        bool ok = sync_capture_start(period, res);
        printf("sync_cap on %lu%s: %s\n", (unsigned long)period,
               res == CAM_RES_SXGA ? " sxga" : " vga",
               ok ? "started" : "FAILED");
        return ok ? 0 : 1;
    }
    if (strcmp(sub, "off") == 0) {
        sync_capture_stop();
        printf("sync_cap off\n");
        return 0;
    }
    printf("usage: sync_cap <on [period_ms] [vga|sxga]|off>\n");
    return 1;
}

void camera_cmd_register_commands(void)
{
    ESP_LOGI(TAG, "registering camera commands...");
    cam_args.sub  = arg_str1(NULL, NULL, "<detect|on|off|exp>", "subcommand");
    cam_args.a1   = arg_str0(NULL, NULL, "<vga|sxga|level>", "argument");
    cam_args.a1i  = arg_int0(NULL, NULL, "<level>", "exposure level");
    cam_args.end  = arg_end(4);
    const esp_console_cmd_t cam_cmd = {
        .command = "cam",
        .help = "Camera control: detect, on/off JPEG stream, exposure.",
        .func = &cmd_cam,
        .argtable = &cam_args,
    };
    esp_err_t e1 = esp_console_cmd_register(&cam_cmd);
    ESP_LOGI(TAG, "cam register: %s", e1 == ESP_OK ? "OK" : esp_err_to_name(e1));

    intr_args.sub    = arg_str1(NULL, NULL, "<get|clear|set>", "subcommand");
    intr_args.res    = arg_str0(NULL, NULL, "<vga|sxga>", "resolution");
    intr_args.K      = arg_str0(NULL, NULL, "<Kcsv>", "9 csv doubles (fx,0,cx,...)");
    intr_args.D      = arg_str0(NULL, NULL, "<Dcsv>", "8 csv distortion coeffs");
    intr_args.w      = arg_int0(NULL, NULL, "<w>", "calib image width");
    intr_args.h      = arg_int0(NULL, NULL, "<h>", "calib image height");
    intr_args.pid    = arg_int0(NULL, NULL, "<pid>", "sensor pid (hex ok)");
    intr_args.reproj = arg_dbl0(NULL, NULL, "<reproj>", "RMS reprojection error px");
    intr_args.end    = arg_end(8);
    const esp_console_cmd_t intr_cmd = {
        .command = "intrinsic",
        .help = "Show / clear / set camera intrinsics stored in NVS.",
        .func = &cmd_intrinsic,
        .argtable = &intr_args,
    };
    esp_err_t e2 = esp_console_cmd_register(&intr_cmd);
    ESP_LOGI(TAG, "intrinsic register: %s", e2 == ESP_OK ? "OK" : esp_err_to_name(e2));

    mode_args.m      = arg_str0(NULL, NULL, "<live|1hz|frame|uvc|off>", "operating mode");
    mode_args.value  = arg_int0(NULL, NULL, "<fps|period_ms>", "fps (live) or period (frame)");
    mode_args.nomesh = arg_lit0(NULL, "nomesh", "apply locally only, don't broadcast");
    mode_args.end    = arg_end(4);
    const esp_console_cmd_t mode_cmd = {
        .command = "mode",
        .help = "Switch operating mode (propagates to all nodes via ESP-NOW "
                "unless --nomesh). live [fps] | 1hz | frame [period_ms] | uvc | off.",
        .func = &cmd_mode,
        .argtable = &mode_args,
    };
    esp_err_t e3 = esp_console_cmd_register(&mode_cmd);
    ESP_LOGI(TAG, "mode register: %s", e3 == ESP_OK ? "OK" : esp_err_to_name(e3));

    strobe_args.sub   = arg_str0(NULL, NULL, "<width|thresh>", "tuning subcommand");
    strobe_args.width = arg_int0(NULL, NULL, "<value>", "us (width) or 0-255 (thresh)");
    strobe_args.end   = arg_end(3);
    const esp_console_cmd_t strobe_cmd = {
        .command = "strobe",
        .help = "Strobe GPIO tuning: width <us> | thresh <0-255>.",
        .func = &cmd_strobe,
        .argtable = &strobe_args,
    };
    esp_err_t e3b = esp_console_cmd_register(&strobe_cmd);
    ESP_LOGI(TAG, "strobe register: %s", e3b == ESP_OK ? "OK" : esp_err_to_name(e3b));

    scap_args.sub    = arg_str1(NULL, NULL, "<on|off>", "subcommand");
    scap_args.period = arg_int0(NULL, NULL, "<period_ms>", "sync period (default 100)");
    scap_args.res    = arg_str0(NULL, NULL, "<vga|sxga>", "resolution");
    scap_args.end    = arg_end(4);
    const esp_console_cmd_t scap_cmd = {
        .command = "sync_cap",
        .help = "Time-synchronized capture: all nodes grab at the same global tick.",
        .func = &cmd_sync_cap,
        .argtable = &scap_args,
    };
    esp_err_t e4 = esp_console_cmd_register(&scap_cmd);
    ESP_LOGI(TAG, "sync_cap register: %s", e4 == ESP_OK ? "OK" : esp_err_to_name(e4));

    collector_args.ip = arg_str0(NULL, NULL, "<ip>", "PC collector IP for IRP1 packets");
    collector_args.end = arg_end(2);
    const esp_console_cmd_t coll_cmd = {
        .command = "collector",
        .help = "Set the PC UDP destination for centroid packets (runtime).",
        .func = &cmd_collector,
        .argtable = &collector_args,
    };
    esp_err_t e5 = esp_console_cmd_register(&coll_cmd);
    ESP_LOGI(TAG, "collector register: %s", e5 == ESP_OK ? "OK" : esp_err_to_name(e5));

    const esp_console_cmd_t rssi_cmd = {
        .command = "rssi",
        .help = "Print current STA RSSI (dBm), BSSID, channel to the joined AP.",
        .func = &cmd_rssi,
    };
    esp_err_t e6 = esp_console_cmd_register(&rssi_cmd);
    ESP_LOGI(TAG, "rssi register: %s", e6 == ESP_OK ? "OK" : esp_err_to_name(e6));
}
