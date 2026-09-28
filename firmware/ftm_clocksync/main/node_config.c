/*
 * node_config.c -- see node_config.h.
 *
 * Console commands (registered via the esp_console component):
 *   node_id [N]   with no arg: print the current id; with N: persist it.
 *   status        print role, node id, SSID, channel, current model summary.
 *   restart       esp_restart() (needed for node_id / channel changes to apply).
 */
#include "node_config.h"
#include "ftm_clock_diag.h"

#include <string.h>

#include "argtable3/argtable3.h"
#include "esp_console.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_system.h"
#include "nvs.h"

#include "clock_model.h"
#include "firmware_protocol.h"
#include "strobe_gpio.h"
#include "wifi_setup.h"
#include "lan_coord.h"
#include "ftm_sync.h"

static const char *TAG = "node_config";
#define NVS_NAMESPACE "ftmcs"
#define NVS_KEY_NODE_ID "node_id"
#define NVS_KEY_BOOT_MODE "boot_mode"
#define NVS_KEY_BOOT_VAL  "boot_val"
#define NVS_KEY_FTM_ROLE  "ftm_role"

/* Never expose the zero-initialized build fallback before NVS succeeds. */
static uint8_t  s_node_id = NODE_CONFIG_ID_UNAVAILABLE;
static uint8_t  s_ftm_role;   /* 0 = initiator, 1 = responder */
/* 0 is an explicit OFF selection. 0xff means no persisted preference, which
 * permits USB auto-detection. Keeping these states distinct is essential for
 * OTA probation: `boot_mode off` must not silently re-arm UVC on reboot. */
static uint8_t  s_boot_mode = 0xff;
static uint16_t s_boot_value = 0;  /* fps or period_ms */

esp_err_t node_config_init(void)
{
    s_node_id = NODE_CONFIG_ID_UNAVAILABLE;
    s_ftm_role = 0;
    nvs_handle_t h;
    esp_err_t err = nvs_open(NVS_NAMESPACE, NVS_READONLY, &h);
    if (err == ESP_OK) {
        uint8_t stored = NODE_CONFIG_ID_UNAVAILABLE;
        err = nvs_get_u8(h, NVS_KEY_NODE_ID, &stored);
        if (err == ESP_OK) {
            uint8_t role = 0;
            esp_err_t role_err = nvs_get_u8(h, NVS_KEY_FTM_ROLE, &role);
            nvs_close(h);
            if (stored > 15 || (role_err == ESP_OK && role > 1)) {
                return ESP_ERR_INVALID_ARG;
            }
            if (role_err != ESP_OK && role_err != ESP_ERR_NVS_NOT_FOUND) {
                return role_err;
            }
            s_ftm_role = role_err == ESP_OK ? role : 0;
            s_node_id = stored;
            ESP_LOGI(TAG, "loaded node_id=%u from NVS", s_node_id);
            return ESP_OK;
        }
        nvs_close(h);
    }
    /* Only a missing namespace/key permits seeding. Corrupt/inaccessible
     * storage must retain an unavailable identity and must not be overwritten. */
    if (err != ESP_ERR_NVS_NOT_FOUND) {
        ESP_LOGE(TAG, "identity load failed: %s", esp_err_to_name(err));
        return err;
    }
    return node_config_set_id((uint8_t)CONFIG_FTMCS_NODE_ID);
}

bool node_config_identity_ready(void)
{
    return s_node_id != NODE_CONFIG_ID_UNAVAILABLE;
}

/* Load boot mode + value from NVS (stored during a prior `boot_mode` command). */
uint8_t node_config_get_boot_mode(void)
{
    nvs_handle_t h;
    if (nvs_open(NVS_NAMESPACE, NVS_READONLY, &h) == ESP_OK) {
        uint8_t mode = 0;
        uint16_t val = 0;
        if (nvs_get_u8(h, NVS_KEY_BOOT_MODE, &mode) == ESP_OK) s_boot_mode = mode;
        if (nvs_get_u16(h, NVS_KEY_BOOT_VAL, &val) == ESP_OK) s_boot_value = val;
        nvs_close(h);
    }
    return s_boot_mode;
}

uint16_t node_config_get_boot_value(void) { return s_boot_value; }

void node_config_set_boot_mode(uint8_t mode, uint16_t value)
{
    nvs_handle_t h;
    if (nvs_open(NVS_NAMESPACE, NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGE(TAG, "nvs_open(RW) for boot_mode failed"); return;
    }
    esp_err_t e1 = nvs_set_u8(h, NVS_KEY_BOOT_MODE, mode);
    esp_err_t e2 = nvs_set_u16(h, NVS_KEY_BOOT_VAL, value);
    if (e1 == ESP_OK && e2 == ESP_OK) nvs_commit(h);
    nvs_close(h);
    s_boot_mode = mode;
    s_boot_value = value;
    ESP_LOGI(TAG, "boot_mode=%u value=%u persisted (applies next boot)", mode, value);
}

uint8_t node_config_get_id(void)
{
    return s_node_id;
}

uint8_t node_config_get_ftm_role(void)
{
    return s_ftm_role;
}

void node_config_set_ftm_role(uint8_t role)
{
    nvs_handle_t h;
    if (nvs_open(NVS_NAMESPACE, NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGE(TAG, "nvs_open(RW) for ftm_role failed");
        return;
    }
    if (nvs_set_u8(h, NVS_KEY_FTM_ROLE, role) == ESP_OK && nvs_commit(h) == ESP_OK) {
        s_ftm_role = role;
        ESP_LOGI(TAG, "ftm_role=%u persisted (reboot to apply)", role);
    } else {
        ESP_LOGE(TAG, "ftm_role persist failed");
    }
    nvs_close(h);
}

esp_err_t node_config_set_id(uint8_t id)
{
    if (id > 15) {
        ESP_LOGE(TAG, "node_id %u out of range (0..15)", id);
        return ESP_ERR_INVALID_ARG;
    }
    nvs_handle_t h;
    esp_err_t err = nvs_open(NVS_NAMESPACE, NVS_READWRITE, &h);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "nvs_open(RW) failed: %s", esp_err_to_name(err));
        return err;
    }
    err = nvs_set_u8(h, NVS_KEY_NODE_ID, id);
    if (err == ESP_OK) err = nvs_commit(h);
    nvs_close(h);
    if (err == ESP_OK) {
        s_node_id = id;
        ESP_LOGI(TAG, "persisted node_id=%u (reboot to apply fully)", id);
    } else {
        ESP_LOGE(TAG, "nvs set/commit failed: %s", esp_err_to_name(err));
    }
    return err;
}

/* ---- console commands ---------------------------------------------------- */

static struct {
    struct arg_int *id;
    struct arg_end *end;
} s_node_id_args;

static int cmd_node_id(int argc, char **argv)
{
    int nerrors = arg_parse(argc, argv, (void **)&s_node_id_args);
    if (nerrors != 0 || s_node_id_args.id->count == 0) {
        if (!node_config_identity_ready()) {
            printf("ERROR: node identity unavailable; check NVS and restart\n");
            return 1;
        }
        /* no arg: just print */
        printf("node_id = %u  (lowest live id is elected hub)\n", node_config_get_id());
        return 0;
    }
    int v = s_node_id_args.id->ival[0];
    if (v < 0 || v > 15 || node_config_set_id((uint8_t)v) != ESP_OK) {
        return 1;
    }
    printf("node_id set to %u. Run 'restart' to apply.\n", v);
    return 0;
}

/* ---- ftm_role command ---- */
static struct {
    struct arg_str *role;
    struct arg_end *end;
} ftm_role_args;

static int cmd_ftm_role(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&ftm_role_args);
    const char *names[] = {"initiator", "responder"};
    if (nerr != 0 || ftm_role_args.role->count == 0) {
        uint8_t r = node_config_get_ftm_role();
        printf("ftm_role = %s\n", r == 1 ? "responder" : "initiator");
        return 0;
    }
    const char *s = ftm_role_args.role->sval[0];
    for (int i = 0; i < 2; i++) {
        if (strcmp(s, names[i]) == 0) {
            node_config_set_ftm_role((uint8_t)i);
            printf("ftm_role set to %s. Run 'restart' to apply.\n", s);
            return 0;
        }
    }
    printf("usage: ftm_role <initiator|responder>\n");
    return 1;
}

static int cmd_status(int argc, char **argv)
{
    (void)argc; (void)argv;
    if (!node_config_identity_ready()) {
        printf("ERROR: node identity unavailable; check NVS and restart\n");
        return 1;
    }
    uint8_t mac[6] = {0};
    esp_efuse_mac_get_default(mac); /* board identity: Studio names and pairs rows by it */
    printf("role=%s node_id=%u leader_id=%u fw_proto=%u mac=%02x%02x%02x%02x%02x%02x\n",
           node_config_get_ftm_role() == 1 ? "RESPONDER" : "NODE",
           node_config_get_id(), 0xff, FTMCS_FIRMWARE_PROTOCOL,
           mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]);
    clock_model_t m = clock_model_get();
    printf("model: valid=%d rev=%u inliers=%lu/%lu drift_ppm=%.3f resid_ns_std=%.2f resid_ns_max=%.2f r2=%.6f rtt_med_ns=%.1f\n",
           m.valid, m.model_rev, (unsigned long)m.n_inlier, (unsigned long)m.n_total,
           m.drift_ppm, m.resid_ns_std, m.resid_ns_max, m.r2, m.rtt_med_ns);
    printf("sync: last_report_age_ms=%lld rearms=%lu\n",
           (long long)ftm_sync_last_report_age_ms(), (unsigned long)wifi_rearm_count());
    return 0;
}

static int cmd_restart(int argc, char **argv)
{
    (void)argc; (void)argv;
    printf("restarting...\n");
    fflush(stdout);
    esp_restart();
    return 0;   /* unreachable */
}

static int cmd_identify(int argc, char **argv)
{
    (void)argc; (void)argv;
    printf("identify: blinking onboard RGB GPIO%d\n", CONFIG_FTMCS_IDENTIFY_RGB_GPIO);
    fflush(stdout);
    if (!strobe_gpio_identify()) {
        printf("identify failed: output disabled\n");
        return 1;
    }
    printf("identify complete\n");
    return 0;
}

/* ---- boot_mode command ---- */
static struct {
    struct arg_str *mode;
    struct arg_int *value;
    struct arg_end *end;
} boot_mode_args;

static int cmd_boot_mode(int argc, char **argv)
{
    int nerr = arg_parse(argc, argv, (void **)&boot_mode_args);
    const char *names[] = {"off", "live", "frame", "1hz", "auto"};
    uint8_t modes[] = {0, 1, 2, 3, 0xff};
    if (nerr != 0 || boot_mode_args.mode->count == 0) {
        uint8_t bm = node_config_get_boot_mode();
        printf("boot_mode = %s (value=%u)\n",
               bm < 4 ? names[bm] : (bm == 0xff ? "auto" : "?"),
               node_config_get_boot_value());
        return 0;
    }
    const char *s = boot_mode_args.mode->sval[0];
    for (int i = 0; i < 5; i++) {
        if (strcmp(s, names[i]) == 0) {
            uint16_t val = boot_mode_args.value->count
                         ? (uint16_t)boot_mode_args.value->ival[0] : 0;
            node_config_set_boot_mode(modes[i], val);
            printf("boot_mode set to %s %u. Applies next boot.\n", s, val);
            return 0;
        }
    }
    printf("usage: boot_mode <off|live [fps]|frame [ms]|1hz|auto>\n");
    return 1;
}

void node_config_register_commands(void)
{
    const esp_console_cmd_t clockdiag_cmd = {
        .command = "clockdiag", .help = "Read last raw FTM tuple and clock epochs",
        .func = &ftm_clock_diag_command,
    };
    esp_err_t diag_err = esp_console_cmd_register(&clockdiag_cmd);
    if (diag_err != ESP_OK) ESP_LOGE(TAG, "clockdiag registration: %s", esp_err_to_name(diag_err));
    s_node_id_args.id = arg_int0(NULL, NULL, "<id>", "new unique node id (0..15)");
    s_node_id_args.end = arg_end(2);

    const esp_console_cmd_t node_id_cmd = {
        .command = "node_id",
        .help = "Show or set the node id. With <id>: persist to NVS, then 'restart'.",
        .hint = NULL,
        .func = &cmd_node_id,
        .argtable = &s_node_id_args,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&node_id_cmd));

    const esp_console_cmd_t status_cmd = {
        .command = "status",
        .help = "Print role, node id, and current clock-model summary.",
        .hint = NULL,
        .func = &cmd_status,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&status_cmd));

    const esp_console_cmd_t restart_cmd = {
        .command = "restart",
        .help = "Restart the device (applies a new node id).",
        .hint = NULL,
        .func = &cmd_restart,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&restart_cmd));

    const esp_console_cmd_t identify_cmd = {
        .command = "identify",
        .help = "Blink the board identify LED four times (separate from timing strobe).",
        .hint = NULL,
        .func = &cmd_identify,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&identify_cmd));

    ftm_role_args.role = arg_str0(NULL, NULL, "<initiator|responder>", "FTM role");
    ftm_role_args.end  = arg_end(2);
    const esp_console_cmd_t ftm_role_cmd = {
        .command = "ftm_role",
        .help = "Show or set this board's FTM role. Designate exactly one "
                "board per rig as responder; it boots as AP + FTM responder.",
        .hint = NULL,
        .func = &cmd_ftm_role,
        .argtable = &ftm_role_args,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&ftm_role_cmd));

    boot_mode_args.mode  = arg_str0(NULL, NULL, "<off|live|frame|1hz|auto>", "auto-start mode");
    boot_mode_args.value = arg_int0(NULL, NULL, "<fps|period_ms>", "value for the mode");
    boot_mode_args.end   = arg_end(3);
    const esp_console_cmd_t boot_mode_cmd = {
        .command = "boot_mode",
        .help = "Auto-start mode at boot (after Wi-Fi + clock sync). "
                "off | live [fps] | frame [period_ms] | 1hz.",
        .hint = NULL,
        .func = &cmd_boot_mode,
        .argtable = &boot_mode_args,
    };
    ESP_ERROR_CHECK(esp_console_cmd_register(&boot_mode_cmd));
}
