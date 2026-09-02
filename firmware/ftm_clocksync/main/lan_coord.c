/* lan_coord.c -- see lan_coord.h and docs/MOCAP_LAN_PROTOCOL.md. */
#include "lan_coord.h"

#include <errno.h>
#include <string.h>

#include "esp_log.h"
#include "esp_mac.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

#include "clock_model.h"
#include "lan_cmd.h"
#include "node_config.h"
#include "task_cores.h"
#include "wifi_setup.h"

#if CONFIG_FTMCS_LAN_COORD_ENABLE

static const char *TAG = "lan_coord";

#define LAN_VERSION             1u
#define LAN_TYPE_PRESENCE       1u
#define LAN_TYPE_ANNOUNCE       2u
#define LAN_TYPE_COMMAND        3u
#define LAN_HEADER_LEN          20u
#define LAN_CRC_LEN             4u
#define LAN_PRESENCE_LEN        (LAN_HEADER_LEN + LAN_CRC_LEN)
#define LAN_ANNOUNCE_LEN        (LAN_HEADER_LEN + 8u + LAN_CRC_LEN)
#define LAN_COMMAND_LEN         (LAN_HEADER_LEN + 4u + LAN_CRC_LEN)
#define LAN_MAX_PACKET          LAN_ANNOUNCE_LEN
#define MEMBER_TIMEOUT_US       3500000LL
#define ELECTION_SETTLE_MS      2500

static lan_announce_t s_last;
static bool s_have_master;
static uint8_t s_leader_id = 0xff;
static int64_t s_seen_us[16];
static uint32_t s_seen_boot[16];
static uint32_t s_seen_seq[16];
static bool s_seen_packet[16];
static int64_t s_last_announce_us;
static int s_sock = -1;
static uint32_t s_boot_nonce;
static uint32_t s_tx_seq;
static portMUX_TYPE s_state_lock = portMUX_INITIALIZER_UNLOCKED;

static uint16_t get_u16le(const uint8_t *p)
{
    return (uint16_t)p[0] | ((uint16_t)p[1] << 8);
}

static uint32_t get_u32le(const uint8_t *p)
{
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) |
           ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

static void put_u16le(uint8_t *p, uint16_t value)
{
    p[0] = (uint8_t)value;
    p[1] = (uint8_t)(value >> 8);
}

static void put_u32le(uint8_t *p, uint32_t value)
{
    p[0] = (uint8_t)value;
    p[1] = (uint8_t)(value >> 8);
    p[2] = (uint8_t)(value >> 16);
    p[3] = (uint8_t)(value >> 24);
}

static uint32_t crc32_ieee(const uint8_t *data, size_t len)
{
    uint32_t crc = 0xffffffffu;
    for (size_t i = 0; i < len; ++i) {
        crc ^= data[i];
        for (unsigned bit = 0; bit < 8; ++bit) {
            crc = (crc >> 1) ^ (0xedb88320u & (uint32_t)-(int32_t)(crc & 1u));
        }
    }
    return ~crc;
}

static size_t build_header(uint8_t *packet, uint8_t type, uint8_t length)
{
    memcpy(packet, "MLAN", 4);
    packet[4] = LAN_VERSION;
    packet[5] = type;
    packet[6] = length;
    packet[7] = 0;
    packet[8] = node_config_get_id();
    packet[9] = lan_coord_leader_id();
    packet[10] = 0;
    packet[11] = 0;
    taskENTER_CRITICAL(&s_state_lock);
    uint32_t seq = ++s_tx_seq;
    taskEXIT_CRITICAL(&s_state_lock);
    put_u32le(packet + 12, seq);
    put_u32le(packet + 16, s_boot_nonce);
    return LAN_HEADER_LEN;
}

static bool send_packet(uint8_t *packet, size_t length)
{
    if (s_sock < 0 || length < LAN_PRESENCE_LEN || length > LAN_MAX_PACKET) return false;
    put_u32le(packet + length - LAN_CRC_LEN, crc32_ieee(packet, length - LAN_CRC_LEN));
    struct sockaddr_in dst = {
        .sin_family = AF_INET,
        .sin_port = htons(CONFIG_FTMCS_LAN_COORD_PORT),
        .sin_addr.s_addr = inet_addr("255.255.255.255"),
    };
    int sent = sendto(s_sock, packet, length, 0,
                      (struct sockaddr *)&dst, sizeof(dst));
    if (sent != (int)length) {
        ESP_LOGW(TAG, "UDP broadcast failed (sent=%d errno=%d)", sent, errno);
        return false;
    }
    return true;
}

static bool packet_is_new(uint8_t sender, uint32_t boot_nonce, uint32_t seq)
{
    if (!s_seen_packet[sender] || s_seen_boot[sender] != boot_nonce) {
        s_seen_packet[sender] = true;
        s_seen_boot[sender] = boot_nonce;
        s_seen_seq[sender] = seq;
        return true;
    }
    int32_t delta = (int32_t)(seq - s_seen_seq[sender]);
    if (delta <= 0) return false;
    s_seen_seq[sender] = seq;
    return true;
}

static void receive_packet(const uint8_t *packet, size_t length)
{
    if (length < LAN_PRESENCE_LEN || length > LAN_MAX_PACKET ||
        memcmp(packet, "MLAN", 4) != 0 || packet[4] != LAN_VERSION ||
        packet[6] != length || packet[7] != 0 || packet[10] != 0 || packet[11] != 0) {
        return;
    }
    const uint8_t type = packet[5];
    const size_t expected = type == LAN_TYPE_PRESENCE ? LAN_PRESENCE_LEN :
                            type == LAN_TYPE_ANNOUNCE ? LAN_ANNOUNCE_LEN :
                            type == LAN_TYPE_COMMAND ? LAN_COMMAND_LEN : 0;
    if (!expected || length != expected ||
        get_u32le(packet + length - LAN_CRC_LEN) != crc32_ieee(packet, length - LAN_CRC_LEN)) {
        return;
    }

    const uint8_t sender = packet[8];
    const uint8_t claimed_leader = packet[9];
    const uint32_t seq = get_u32le(packet + 12);
    const uint32_t boot_nonce = get_u32le(packet + 16);
    if (sender >= 16 || (claimed_leader >= 16 && claimed_leader != 0xff) ||
        sender == node_config_get_id() || !packet_is_new(sender, boot_nonce, seq)) {
        return;
    }
    s_seen_us[sender] = esp_timer_get_time();

    if (type == LAN_TYPE_ANNOUNCE) {
        if (claimed_leader != sender ||
            (s_leader_id != 0xff && sender != s_leader_id) || packet[26] == 0 ||
            packet[26] > 14 || packet[27] > 1) {
            return;
        }
        lan_announce_t announce = {0};
        memcpy(announce.master_bssid, packet + 20, 6);
        announce.channel = packet[26];
        announce.master_captures = packet[27];
        announce.master_node_id = sender;
        announce.seq = seq;
        taskENTER_CRITICAL(&s_state_lock);
        s_last = announce;
        s_last_announce_us = esp_timer_get_time();
        bool first = !s_have_master;
        s_have_master = true;
        taskEXIT_CRITICAL(&s_state_lock);
        if (first) {
            ESP_LOGI(TAG, "FTM master id=%u bssid=" MACSTR " ch=%u seq=%lu",
                     sender, MAC2STR(announce.master_bssid), announce.channel,
                     (unsigned long)seq);
        }
    } else if (type == LAN_TYPE_COMMAND) {
        lan_command_t command = {
            .kind = packet[20],
            .mode = packet[21],
            .value = get_u16le(packet + 22),
            .seq = seq,
            .boot_nonce = boot_nonce,
            .sender_node_id = sender,
        };
        lan_cmd_on_recv(&command);
    }
}

static void update_election(int64_t now)
{
    const uint8_t own_id = node_config_get_id();
    uint8_t elected = own_id;
    for (uint8_t id = 0; id < 16; ++id) {
        if (s_seen_us[id] && now - s_seen_us[id] <= MEMBER_TIMEOUT_US && id < elected) {
            elected = id;
        }
    }
    if (elected == s_leader_id) return;
    const uint8_t previous = s_leader_id;
    taskENTER_CRITICAL(&s_state_lock);
    s_leader_id = elected;
    s_have_master = false;
    s_last_announce_us = 0;
    taskEXIT_CRITICAL(&s_state_lock);
    clock_model_reset();
    ESP_LOGW(TAG, "leader changed: %u -> %u", previous, elected);
    wifi_set_master(elected == own_id);
}

static void send_presence(void)
{
    uint8_t packet[LAN_PRESENCE_LEN] = {0};
    build_header(packet, LAN_TYPE_PRESENCE, sizeof(packet));
    send_packet(packet, sizeof(packet));
}

static void send_announce(void)
{
    uint8_t bssid[6];
    wifi_get_master_ap_bssid(bssid);
    bool ready = false;
    for (unsigned i = 0; i < sizeof(bssid); ++i) ready |= bssid[i] != 0;
    if (!ready) return;

    lan_announce_t announce;
    lan_coord_build_announce(&announce);
    uint8_t packet[LAN_ANNOUNCE_LEN] = {0};
    build_header(packet, LAN_TYPE_ANNOUNCE, sizeof(packet));
    memcpy(packet + 20, announce.master_bssid, 6);
    packet[26] = announce.channel;
    packet[27] = announce.master_captures;
    send_packet(packet, sizeof(packet));
}

static void coord_task(void *arg)
{
    (void)arg;
    uint8_t packet[LAN_MAX_PACKET];
    int64_t next_announce = 0;
    const int64_t election_after = esp_timer_get_time() + ELECTION_SETTLE_MS * 1000LL;
    while (1) {
        int64_t now = esp_timer_get_time();
        if (now >= next_announce) {
            s_seen_us[node_config_get_id()] = now;
            send_presence();
            if (now >= election_after) update_election(now);
            if (wifi_is_master()) send_announce();
            next_announce = now + CONFIG_FTMCS_LAN_COORD_ANNOUNCE_MS * 1000LL;
        }

        struct sockaddr_in source;
        socklen_t source_len = sizeof(source);
        int n = recvfrom(s_sock, packet, sizeof(packet), 0,
                         (struct sockaddr *)&source, &source_len);
        if (n > 0) receive_packet(packet, (size_t)n);
        else if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK) {
            ESP_LOGW(TAG, "recvfrom failed (errno=%d)", errno);
            vTaskDelay(pdMS_TO_TICKS(100));
        }
    }
}

bool lan_coord_start(void)
{
    s_sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s_sock < 0) {
        ESP_LOGE(TAG, "socket failed (errno=%d)", errno);
        return false;
    }
    int enabled = 1;
    struct timeval timeout = { .tv_sec = 0, .tv_usec = 100000 };
    setsockopt(s_sock, SOL_SOCKET, SO_REUSEADDR, &enabled, sizeof(enabled));
    if (setsockopt(s_sock, SOL_SOCKET, SO_BROADCAST, &enabled, sizeof(enabled)) != 0 ||
        setsockopt(s_sock, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) != 0) {
        ESP_LOGE(TAG, "socket options failed (errno=%d)", errno);
        close(s_sock);
        s_sock = -1;
        return false;
    }
    struct sockaddr_in local = {
        .sin_family = AF_INET,
        .sin_port = htons(CONFIG_FTMCS_LAN_COORD_PORT),
        .sin_addr.s_addr = htonl(INADDR_ANY),
    };
    if (bind(s_sock, (struct sockaddr *)&local, sizeof(local)) != 0) {
        ESP_LOGE(TAG, "bind UDP :%d failed (errno=%d)",
                 CONFIG_FTMCS_LAN_COORD_PORT, errno);
        close(s_sock);
        s_sock = -1;
        return false;
    }

    memset(s_seen_us, 0, sizeof(s_seen_us));
    memset(s_seen_packet, 0, sizeof(s_seen_packet));
    s_boot_nonce = esp_random();
    if (!s_boot_nonce) s_boot_nonce = 1;
    s_seen_us[node_config_get_id()] = esp_timer_get_time();
    if (xTaskCreatePinnedToCore(coord_task, "lan_coord", 5120, NULL, 4, NULL,
                                FTMCS_CONTROL_CORE) != pdPASS) {
        close(s_sock);
        s_sock = -1;
        ESP_LOGE(TAG, "could not create coordination task");
        return false;
    }
    ESP_LOGI(TAG, "UDP :%d candidate id=%u; election settles in %d ms",
             CONFIG_FTMCS_LAN_COORD_PORT, node_config_get_id(), ELECTION_SETTLE_MS);
    vTaskDelay(pdMS_TO_TICKS(ELECTION_SETTLE_MS + 250));
    return true;
}

bool lan_coord_get_master(lan_announce_t *out)
{
    if (wifi_is_master()) return false;
    const int64_t now = esp_timer_get_time();
    taskENTER_CRITICAL(&s_state_lock);
    bool valid = s_have_master &&
                 now - s_last_announce_us <= MEMBER_TIMEOUT_US &&
                 s_last.master_node_id == s_leader_id;
    if (valid && out) *out = s_last;
    if (!valid) s_have_master = false;
    taskEXIT_CRITICAL(&s_state_lock);
    return valid;
}

void lan_coord_build_announce(lan_announce_t *out)
{
    if (!out) return;
    memset(out, 0, sizeof(*out));
    wifi_get_master_ap_bssid(out->master_bssid);
    wifi_get_joined(NULL, &out->channel);
    out->master_captures = CONFIG_FTMCS_MASTER_CAPTURES ? 1 : 0;
    out->master_node_id = node_config_get_id();
}

uint8_t lan_coord_leader_id(void)
{
    taskENTER_CRITICAL(&s_state_lock);
    uint8_t leader = s_leader_id;
    taskEXIT_CRITICAL(&s_state_lock);
    return leader;
}

bool lan_coord_broadcast_command(uint8_t kind, uint8_t mode, uint16_t value)
{
    uint8_t packet[LAN_COMMAND_LEN] = {0};
    build_header(packet, LAN_TYPE_COMMAND, sizeof(packet));
    packet[20] = kind;
    packet[21] = mode;
    put_u16le(packet + 22, value);
    bool ok = send_packet(packet, sizeof(packet));
    if (ok) {
        ESP_LOGI(TAG, "broadcast command kind=%u mode=%u value=%u", kind, mode, value);
    }
    return ok;
}

#else

bool lan_coord_start(void) { ESP_LOGI("lan_coord", "LAN coordination disabled"); return true; }
bool lan_coord_get_master(lan_announce_t *out) { (void)out; return false; }
void lan_coord_build_announce(lan_announce_t *out) { if (out) memset(out, 0, sizeof(*out)); }
uint8_t lan_coord_leader_id(void) { return 0xff; }
bool lan_coord_broadcast_command(uint8_t kind, uint8_t mode, uint16_t value)
{ (void)kind; (void)mode; (void)value; return false; }

#endif
