/* lan_coord.c -- server-hosted coordination; see lan_coord.h and
 * docs/MOCAP_LAN_PROTOCOL.md. Wire format v1 unchanged; election/promotion
 * removed (no node master), announce echoes the server responder. */
#include "lan_coord.h"

#include <errno.h>
#include <string.h>

#include "esp_log.h"
#include "esp_mac.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_private/wifi.h"
#include "strobe_clock.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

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
#define LAN_TYPE_CLOCK_EPOCH    4u
#define LAN_HEADER_LEN          20u
#define LAN_CRC_LEN             4u
#define LAN_PRESENCE_LEN        (LAN_HEADER_LEN + LAN_CRC_LEN)
#define LAN_ANNOUNCE_LEN        (LAN_HEADER_LEN + 8u + LAN_CRC_LEN)
#define LAN_COMMAND_LEN         (LAN_HEADER_LEN + 4u + LAN_CRC_LEN)
#define LAN_CLOCK_EPOCH_LEN     (LAN_HEADER_LEN + 16u + LAN_CRC_LEN)
#define LAN_MAX_PACKET          LAN_CLOCK_EPOCH_LEN
#define MEMBER_TIMEOUT_US       3500000LL

static lan_announce_t s_last;
static bool s_have_master;
static int64_t s_seen_us[16];
static uint32_t s_seen_boot[16];
static uint32_t s_seen_seq[16];
static bool s_seen_packet[16];
static int64_t s_last_announce_us;
static int s_sock = -1;
static uint32_t s_boot_nonce;
static uint32_t s_tx_seq;
static portMUX_TYPE s_state_lock = portMUX_INITIALIZER_UNLOCKED;
static uint64_t s_epoch_mac_us;
static uint32_t s_epoch_boot;
static uint8_t s_epoch_bssid[6];
static int64_t s_epoch_seen_us;
static uint8_t s_lower_responder_seen = 0xff; /* responder vote */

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
    /* ANNOUNCE identifies its designated responder, as required by the relay. */
    packet[9] = type == LAN_TYPE_ANNOUNCE ? packet[8] : 0xff;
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
                            type == LAN_TYPE_CLOCK_EPOCH ? LAN_CLOCK_EPOCH_LEN :
                            type == LAN_TYPE_COMMAND ? LAN_COMMAND_LEN : 0;
    if (!expected || length != expected ||
        get_u32le(packet + length - LAN_CRC_LEN) != crc32_ieee(packet, length - LAN_CRC_LEN)) {
        return;
    }

    const uint8_t sender = packet[8];
    const uint32_t seq = get_u32le(packet + 12);
    const uint32_t boot_nonce = get_u32le(packet + 16);
    if (sender >= 16 ||
        sender == node_config_get_id() || !packet_is_new(sender, boot_nonce, seq)) {
        return;
    }
    s_seen_us[sender] = esp_timer_get_time();

    if (type == LAN_TYPE_CLOCK_EPOCH) {
        uint64_t mac=(uint64_t)get_u32le(packet+28)|((uint64_t)get_u32le(packet+32)<<32);
        taskENTER_CRITICAL(&s_state_lock);
        s_epoch_mac_us=mac; s_epoch_boot=boot_nonce;
        memcpy(s_epoch_bssid,packet+20,6); s_epoch_seen_us=esp_timer_get_time();
        taskEXIT_CRITICAL(&s_state_lock);
    } else if (type == LAN_TYPE_ANNOUNCE) {
        /* The announce is an echo of the server responder; accept it from any
         * live peer (they all hear the same association). */
        lan_announce_t announce = {0};
        memcpy(announce.master_bssid, packet + 20, 6);
        announce.channel = packet[26];
        announce.master_captures = packet[27];
        announce.master_node_id = sender;
        if (sender < node_config_get_id()) s_lower_responder_seen = sender;
        announce.seq = seq;
        taskENTER_CRITICAL(&s_state_lock);
        s_last = announce;
        s_last_announce_us = esp_timer_get_time();
        s_have_master = true;
        taskEXIT_CRITICAL(&s_state_lock);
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

static void coord_task(void *arg);

static void send_presence(void)
{
    uint8_t packet[LAN_PRESENCE_LEN] = {0};
    build_header(packet, LAN_TYPE_PRESENCE, sizeof(packet));
    send_packet(packet, sizeof(packet));
}

static void send_announce(void)
{
    if (!wifi_responder_ready()) return;
    uint8_t packet[LAN_ANNOUNCE_LEN] = {0};
    lan_announce_t announce;
    lan_coord_build_announce(&announce);
    if (!wifi_get_responder_info(announce.master_bssid, &announce.channel)) return;
    build_header(packet, LAN_TYPE_ANNOUNCE, sizeof(packet));
    memcpy(packet + 20, announce.master_bssid, 6);
    packet[26] = announce.channel;
    send_packet(packet, sizeof(packet));
    /* Additional packet preserves the original 32-byte announce and all
     * Studio/legacy parsers. Only new firmware consumes this coarse epoch. */
    uint8_t epoch[LAN_CLOCK_EPOCH_LEN]={0};
    build_header(epoch,LAN_TYPE_CLOCK_EPOCH,sizeof(epoch));
    memcpy(epoch+20,announce.master_bssid,6);
    int64_t mac=strobe_mac_extend(esp_wifi_internal_get_mac_clock_time(),(uint64_t)esp_timer_get_time());
    put_u32le(epoch+28,(uint32_t)mac); put_u32le(epoch+32,(uint32_t)((uint64_t)mac>>32));
    send_packet(epoch,sizeof(epoch));
}

bool lan_coord_get_clock_epoch_diagnostic(const uint8_t bssid[6], uint64_t *mac_us,
    uint32_t *boot_nonce, int64_t *age_us, bool *age_valid)
{
    taskENTER_CRITICAL(&s_state_lock);
    bool matching=s_epoch_seen_us>0 && !memcmp(bssid,s_epoch_bssid,6);
    int64_t age=matching ? esp_timer_get_time()-s_epoch_seen_us : 0;
    bool ok=matching && age<=MEMBER_TIMEOUT_US;
    if(ok) { *mac_us=s_epoch_mac_us; *boot_nonce=s_epoch_boot; }
    if(age_us) *age_us=age;
    if(age_valid) *age_valid=matching;
    taskEXIT_CRITICAL(&s_state_lock);
    return ok;
}

bool lan_coord_get_clock_epoch(const uint8_t bssid[6], uint64_t *mac_us, uint32_t *boot_nonce)
{
    return lan_coord_get_clock_epoch_diagnostic(bssid,mac_us,boot_nonce,NULL,NULL);
}

/* Responder vote, no host or AP needed: with no responder announce for
 * VOTE_SILENCE_US, the lowest-id live node takes the role; a responder that
 * hears a lower-id responder yields. Role changes persist and restart,
 * because the AP netif exists only when the role is set at boot.
 * ponytail: lowest-id rule; add a health score if a low id keeps flapping. */
#define VOTE_SILENCE_US 30000000LL
#define VOTE_BOOT_GRACE_US 60000000LL
static bool vote_should_lead(uint8_t me, const int64_t seen[16], int64_t now)
{
    bool peer = false;  /* hearing nobody means our broadcast path is broken */
    for (uint8_t id = 0; id < 16; id++) {
        if (id == me || !seen[id]) continue;
        /* A lower node restarting to take the role is silent ~5 s; only a
         * full silence window counts as gone, else everyone votes at once. */
        if (id < me && now - seen[id] <= VOTE_SILENCE_US) return false;
        if (now - seen[id] <= MEMBER_TIMEOUT_US) peer = true;
    }
    return peer;
}
static void responder_vote(int64_t now)
{
    const uint8_t me = node_config_get_id();
    if (me >= 16 || now < VOTE_BOOT_GRACE_US) return;
    if (node_config_get_ftm_role() == 1) {
        if (s_lower_responder_seen < me) {
            ESP_LOGW(TAG, "responder vote: node %u is responder; yielding", s_lower_responder_seen);
            node_config_set_ftm_role(0);
            esp_restart();
        }
        return;
    }
    taskENTER_CRITICAL(&s_state_lock);
    int64_t last = s_last_announce_us;
    taskEXIT_CRITICAL(&s_state_lock);
    if (last && now - last < VOTE_SILENCE_US) return;
    if (!last && now < VOTE_BOOT_GRACE_US + VOTE_SILENCE_US) return;
    if (!vote_should_lead(me, s_seen_us, now)) return;
    ESP_LOGW(TAG, "responder vote: no responder for %lld s; node %u takes the role",
             (long long)((now - (last ? last : 0)) / 1000000), me);
    node_config_set_ftm_role(1);
    esp_restart();
}

static void coord_task(void *arg)
{
    (void)arg;
    uint8_t packet[LAN_MAX_PACKET];
    int64_t next_announce = 0;
    while (1) {
        int64_t now = esp_timer_get_time();
        if (now >= next_announce) {
            s_seen_us[node_config_get_id()] = now;
            send_presence();
            if (node_config_get_ftm_role() == 1) send_announce();
            responder_vote(now);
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
    /* A successful instance survives temporary loss of the interface. */
    if (s_sock >= 0) return true;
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
    ESP_LOGI(TAG, "UDP :%d node id=%u (server-hosted responder)",
             CONFIG_FTMCS_LAN_COORD_PORT, node_config_get_id());
    return true;
}

bool lan_coord_get_master(lan_announce_t *out)
{
    const int64_t now = esp_timer_get_time();
    taskENTER_CRITICAL(&s_state_lock);
    bool valid = s_have_master &&
                 now - s_last_announce_us <= MEMBER_TIMEOUT_US;
    if (valid && out) *out = s_last;
    if (!valid) s_have_master = false;
    taskEXIT_CRITICAL(&s_state_lock);
    return valid;
}

void lan_coord_build_announce(lan_announce_t *out)
{
    if (!out) return;
    memset(out, 0, sizeof(*out));
    wifi_get_responder_bssid(out->master_bssid);
    wifi_get_joined(NULL, &out->channel);
    out->master_captures = 0;
    out->master_node_id = node_config_get_id();
}

uint8_t lan_coord_leader_id(void)
{
    return 0xff;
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

#endif /* CONFIG_FTMCS_LAN_COORD_ENABLE */
