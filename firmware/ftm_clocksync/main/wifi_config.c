/*
 * wifi_config.c -- see wifi_config.h.
 *
 * Credentials stored as two NVS strings in namespace "ftmcs": keys "sta_ssid"
 * and "sta_pass". Channel is auto-detected on join (stored as 0 = auto).
 */
#include "wifi_config.h"

#include <stdio.h>
#include <string.h>
#include <strings.h>

#include "argtable3/argtable3.h"
#include "esp_console.h"
#include "esp_err.h"
#include "esp_log.h"
#include "nvs.h"

static const char *TAG = "wifi_config";
#define NVS_NAMESPACE "ftmcs"

static char    s_ssid[FTMCS_MAX_SSID_LEN];
static char    s_pass[FTMCS_MAX_PASS_LEN];
static uint8_t s_channel;       /* 0 = auto-detect */
static bool    s_present = false;

static void seed_from_defaults(void)
{
    strncpy(s_ssid, CONFIG_FTMCS_STA_SSID, sizeof(s_ssid) - 1);
    s_ssid[sizeof(s_ssid) - 1] = '\0';
    strncpy(s_pass, CONFIG_FTMCS_STA_PASS, sizeof(s_pass) - 1);
    s_pass[sizeof(s_pass) - 1] = '\0';
    s_channel = 0;
    s_present = (s_ssid[0] != '\0');
}

void wifi_config_init(void)
{
    nvs_handle_t h;
    if (nvs_open(NVS_NAMESPACE, NVS_READONLY, &h) != ESP_OK) {
        seed_from_defaults();
        ESP_LOGI(TAG, "no creds in NVS; using Kconfig defaults ssid=\"%s\"", s_ssid);
        return;
    }
    size_t len = sizeof(s_ssid);
    esp_err_t e1 = nvs_get_str(h, "sta_ssid", s_ssid, &len);
    len = sizeof(s_pass);
    esp_err_t e2 = nvs_get_str(h, "sta_pass", s_pass, &len);
    nvs_close(h);
    if (e1 == ESP_OK && e2 == ESP_OK && s_ssid[0] != '\0') {
        s_channel = 0;
        s_present = true;
        ESP_LOGI(TAG, "loaded creds from NVS: ssid=\"%s\"", s_ssid);
    } else {
        seed_from_defaults();
        ESP_LOGI(TAG, "incomplete creds in NVS; using Kconfig defaults ssid=\"%s\"", s_ssid);
    }
}

bool wifi_config_present(void) { return s_present; }

bool wifi_config_get(char ssid[FTMCS_MAX_SSID_LEN],
                     char pass[FTMCS_MAX_PASS_LEN],
                     uint8_t *channel)
{
    if (!s_present) return false;
    if (ssid) { strncpy(ssid, s_ssid, FTMCS_MAX_SSID_LEN - 1); ssid[FTMCS_MAX_SSID_LEN - 1] = '\0'; }
    if (pass) { strncpy(pass, s_pass, FTMCS_MAX_PASS_LEN - 1); pass[FTMCS_MAX_PASS_LEN - 1] = '\0'; }
    if (channel) *channel = s_channel;
    return true;
}

bool wifi_config_set(const char *ssid, const char *pass, uint8_t channel)
{
    if (!ssid || ssid[0] == '\0' || strlen(ssid) >= FTMCS_MAX_SSID_LEN) {
        printf("invalid ssid\n");
        return false;
    }
    if (pass && strlen(pass) >= FTMCS_MAX_PASS_LEN) {
        printf("password too long\n");
        return false;
    }
    nvs_handle_t h;
    if (nvs_open(NVS_NAMESPACE, NVS_READWRITE, &h) != ESP_OK) {
        ESP_LOGE(TAG, "nvs_open(RW) failed");
        return false;
    }
    esp_err_t e = nvs_set_str(h, "sta_ssid", ssid);
    if (e == ESP_OK) e = nvs_set_str(h, "sta_pass", pass ? pass : "");
    if (e == ESP_OK) e = nvs_commit(h);
    nvs_close(h);
    if (e != ESP_OK) {
        ESP_LOGE(TAG, "nvs set/commit failed: %s", esp_err_to_name(e));
        return false;
    }
    /* update in-memory copy */
    strncpy(s_ssid, ssid, sizeof(s_ssid) - 1);
    s_ssid[sizeof(s_ssid) - 1] = '\0';
    strncpy(s_pass, pass ? pass : "", sizeof(s_pass) - 1);
    s_pass[sizeof(s_pass) - 1] = '\0';
    s_channel = channel;
    s_present = true;
    ESP_LOGI(TAG, "persisted creds: ssid=\"%s\" (run 'restart' to join)", s_ssid);
    return true;
}

void wifi_config_print(void)
{
    if (!s_present) {
        printf("wifi: no credentials configured. Use: wifi <ssid> <pass>\n");
        return;
    }
    /* mask the password */
    char masked[FTMCS_MAX_PASS_LEN];
    int plen = strlen(s_pass);
    if (plen == 0) {
        masked[0] = '\0';
    } else if (plen <= 4) {
        snprintf(masked, sizeof(masked), "****");
    } else {
        snprintf(masked, sizeof(masked), "%.*s****", plen - 4, s_pass);
    }
    printf("wifi ssid=\"%s\" pass=\"%s\" channel=%s\n",
           s_ssid, masked, s_channel ? "(fixed)" : "auto");
}

/* ---- console command ---- */
static struct {
    struct arg_str *ssid;
    struct arg_str *pass;
    struct arg_int *channel;
    struct arg_end *end;
} wifi_args;

static int cmd_wifi(int argc, char **argv)
{
    /* Writing credentials REQUIRES the explicit `set` verb.
     *
     * This command used to treat any first argument as an SSID, so the
     * natural read-only guesses - `wifi status`, `wifi show`, `wifi rssi` -
     * silently persisted the subcommand name as the network to join. The node
     * kept running on its existing association, so nothing looked wrong until
     * the next restart, at which point it could not rejoin and needed a UART
     * rescue. That cost two live incidents.
     *
     * A reserved-word blocklist only covers the words someone thought of
     * first; requiring the verb makes the destructive path unreachable by
     * accident, whatever the user types. */
    if (argc < 2) {
        wifi_config_print();
        return 0;
    }
    if (strcasecmp(argv[1], "set") != 0) {
        printf("usage: wifi                      show current credentials\n"
               "       wifi set <ssid> [pass] [ch]  set them (needs 'restart')\n");
        if (strcasecmp(argv[1], "help") != 0) {
            printf("refusing '%s': writing credentials requires 'wifi set'.\n",
                   argv[1]);
        }
        wifi_config_print();
        return 0;
    }
    /* Re-parse from the argument after `set` so argtable sees the same shape
     * it always did. */
    int nerr = arg_parse(argc - 1, argv + 1, (void **)&wifi_args);
    if (nerr != 0 || wifi_args.ssid->count == 0) {
        printf("usage: wifi set <ssid> [pass] [ch]\n");
        return 1;
    }
    const char *ssid = wifi_args.ssid->sval[0];
    const char *pass = wifi_args.pass->count ? wifi_args.pass->sval[0] : "";
    uint8_t ch = 0;
    if (wifi_args.channel->count) {
        int v = wifi_args.channel->ival[0];
        if (v < 0 || v > 14) {
            printf("channel must be 0 (auto) or 1..14\n");
            return 1;
        }
        ch = (uint8_t)v;
    }
    if (wifi_config_set(ssid, pass, ch)) {
        printf("wifi set. Run 'restart' to join \"%s\".\n", ssid);
        return 0;
    }
    return 1;
}

void wifi_config_register_command(void)
{
    wifi_args.ssid    = arg_str1(NULL, NULL, "<ssid>", "PC AP SSID (case-sensitive)");
    wifi_args.pass    = arg_str0(NULL, NULL, "<pass>", "WPA2 password (use \"\" for open)");
    wifi_args.channel = arg_int0(NULL, NULL, "<ch>", "channel 1..14 or 0=auto (default 0)");
    wifi_args.end     = arg_end(4);
    const esp_console_cmd_t cmd = {
        .command = "wifi",
        .help = "wifi = show credentials; wifi set <ssid> [pass] [ch] = change them (persisted to NVS).",
        .func = &cmd_wifi,
        .argtable = &wifi_args,
    };
    esp_err_t e = esp_console_cmd_register(&cmd);
    if (e != ESP_OK) ESP_LOGW(TAG, "wifi cmd register: %s", esp_err_to_name(e));
}
