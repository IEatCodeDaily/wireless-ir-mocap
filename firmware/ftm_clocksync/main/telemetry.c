/*
 * telemetry.c -- see telemetry.h.
 *
 * Serial output goes through the standard stdout -> UART0 mapping that ESP-IDF
 * sets up for console apps, so a plain printf is sufficient and is captured by
 * collect.py over the USB-serial port. We tag every row with a single-letter
 * prefix so the collector can parse without ambiguity.
 *
 * UDP is optional (config). We keep one pre-allocated PCB and one buffer; FTM
 * sessions are infrequent (default 1/s) so this is a tiny extra airtime load.
 */
#include "telemetry.h"

#include <stdio.h>
#include <string.h>

#include "esp_log.h"
#include "esp_timer.h"
#include "lwip/inet.h"
#include "lwip/sockets.h"

/* TAG is only referenced in the node UDP path; mark unused-safe for hub builds. */
__attribute__((unused)) static const char *TAG = "telemetry";

static uint8_t      s_node_id;
static bool         s_header_printed = false;
static bool         s_udp_init_done = false;
static int          s_udp_sock = -1;
static struct sockaddr_in s_udp_dst;

static const char *current_role(void)
{
    return "NODE";
}

/* Bound on a single printf buffer; rows are short. */
#define ROW_BUF 320

static void print_header_once(void)
{
    if (s_header_printed) return;
    s_header_printed = true;
    /* '# ' prefix marks a comment line the collector should echo into the file. */
    printf("# ftm_clocksync telemetry start role=%s node_id=%u "
           "build_utc=%s esp_idf=%d.%d.%d\n",
           current_role(), s_node_id, __DATE__,
           ESP_IDF_VERSION_MAJOR, ESP_IDF_VERSION_MINOR, ESP_IDF_VERSION_PATCH);
    printf("# F=frame role,node_id,session,frame,T1,T2,T3,T4,rtt_ps,remote_ps,local_ps,rssi\n");
    printf("# S=session role,node_id,session,n,n_inlier,a,b,offset_ps,resid_ns_std,resid_ns_max,r2,rtt_med_ns,rtt_p95_ns,model_rev,valid\n");
    printf("# M=model_udp role,node_id,model_rev,drift_ppm,resid_ns_std,resid_ns_max,rtt_med_ns,age_us\n");
    fflush(stdout);
}

void telemetry_init(uint8_t node_id, const char *role_name)
{
    s_node_id = node_id;
    (void)role_name; /* role is elected dynamically; query it when emitting */
    print_header_once();

#if CONFIG_FTMCS_TELEMETRY_UDP_ENABLE
    /* Create this on every node. A master can later be demoted after a lower-id
     * node appears, at which point it must be able to emit follower models. */
    s_udp_dst.sin_family = AF_INET;
    s_udp_dst.sin_port = htons(CONFIG_FTMCS_TELEMETRY_UDP_PORT);
    if (s_udp_dst.sin_addr.s_addr == 0)   /* `collector` may have run first */
        s_udp_dst.sin_addr.s_addr = inet_addr(CONFIG_FTMCS_TELEMETRY_UDP_HOST);

    s_udp_sock = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s_udp_sock < 0) {
        ESP_LOGW(TAG, "UDP socket creation failed (errno=%d); UDP disabled", errno);
    } else {
        int nb = 1;
        ioctl(s_udp_sock, FIONBIO, &nb);
        s_udp_init_done = true;
        ESP_LOGI(TAG, "UDP model packets -> %s:%d",
                 CONFIG_FTMCS_TELEMETRY_UDP_HOST,
                 CONFIG_FTMCS_TELEMETRY_UDP_PORT);
    }
#endif
}

void telemetry_set_host(const char *ip)
{
    uint32_t address = ip ? inet_addr(ip) : INADDR_NONE;
    if (address == INADDR_NONE) return;
    s_udp_dst.sin_addr.s_addr = address;
}

void telemetry_frame(uint32_t session, uint32_t frame,
                     uint64_t t1, uint64_t t2, uint64_t t3, uint64_t t4,
                     int32_t rtt_ps, uint64_t remote_ps, uint64_t local_ps,
                     int8_t rssi)
{
#if !CONFIG_FTMCS_TELEMETRY_PER_FRAME
    /* Per-frame rows are high-rate (~30/s) and drown the interactive console,
     * so they are compiled out by default. Enable via menuconfig for capture. */
    (void)session; (void)frame; (void)t1; (void)t2; (void)t3; (void)t4;
    (void)rtt_ps; (void)remote_ps; (void)local_ps; (void)rssi;
    return;
#else
    char buf[ROW_BUF];
    int n = snprintf(buf, sizeof(buf),
                     "F,%s,%u,%lu,%lu,%llu,%llu,%llu,%llu,%ld,%llu,%llu,%d\n",
                     current_role(), s_node_id,
                     (unsigned long)session, (unsigned long)frame,
                     (unsigned long long)t1, (unsigned long long)t2,
                     (unsigned long long)t3, (unsigned long long)t4,
                     (long)rtt_ps,
                     (unsigned long long)remote_ps,
                     (unsigned long long)local_ps, (int)rssi);
    if (n > 0) {
        fputs(buf, stdout);
        /* Do not fflush every frame -- it can stall the FTM loop. The line
         * buffer flushes on newline in the default vfnprintf console path. */
    }
#endif
}

static void emit_udp_model(const clock_model_t *m)
{
    if (!s_udp_init_done || !m->valid) return;
    int64_t now_us = esp_timer_get_time();
    char buf[160];
    int n = snprintf(buf, sizeof(buf),
                     "M,%s,%u,%u,%.3f,%.3f,%.3f,%.3f,%lld\n",
                     current_role(), s_node_id, m->model_rev,
                     m->drift_ppm, m->resid_ns_std, m->resid_ns_max,
                     m->rtt_med_ns, (long long)now_us);
    if (n > 0) {
        sendto(s_udp_sock, buf, n, 0,
               (struct sockaddr *)&s_udp_dst, sizeof(s_udp_dst));
    }
}

void telemetry_session(uint32_t session, const clock_model_t *m)
{
    char buf[ROW_BUF];
    int n = snprintf(buf, sizeof(buf),
        "S,%s,%u,%lu,%lu,%lu,%.12g,%.3f,%.3f,%.3f,%.6f,%.6f,%.6f,%u,%d\n",
        current_role(), s_node_id, (unsigned long)session,
        (unsigned long)m->n_total, (unsigned long)m->n_inlier,
        m->slope, m->offset_ps, m->resid_ns_std, m->resid_ns_max,
        m->r2, m->rtt_med_ns, m->rtt_p95_ns,
        m->model_rev, m->valid ? 1 : 0);
    if (n > 0) {
        fputs(buf, stdout);
        fflush(stdout);   /* flush at session granularity -- cheap and safe */
    }
    emit_udp_model(m);
}
