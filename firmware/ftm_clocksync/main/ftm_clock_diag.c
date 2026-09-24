#include "ftm_clock_diag.h"
#include "strobe_clock.h"
#include "wifi_setup.h"
#include "esp_private/wifi.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include <inttypes.h>
#include <limits.h>
#include <stdio.h>

static portMUX_TYPE s_diag_lock = portMUX_INITIALIZER_UNLOCKED;
static ftm_clock_diag_t s_last;
static bool s_present;

void ftm_clock_diag_publish(const ftm_clock_diag_t *record)
{
    taskENTER_CRITICAL(&s_diag_lock);
    uint32_t generation = s_last.generation + 1;
    s_last = *record;
    s_last.generation = generation;
    s_present = true;
    taskEXIT_CRITICAL(&s_diag_lock);
}

bool ftm_clock_diag_copy(ftm_clock_diag_t *out)
{
    taskENTER_CRITICAL(&s_diag_lock);
    bool present = s_present;
    *out = s_last;
    taskEXIT_CRITICAL(&s_diag_lock);
    return present;
}

const char *ftm_clock_diag_reason(ftm_diag_reason_t reason)
{
    switch (reason) {
    case FTM_DIAG_EMPTY: return "empty";
    case FTM_DIAG_REPORT_ALLOC: return "report_alloc_failed";
    case FTM_DIAG_REPORT_READ: return "report_read_failed";
    case FTM_DIAG_SAMPLE_ALLOC: return "sample_alloc_failed";
    case FTM_DIAG_NO_PEER_EPOCH: return "no_peer_epoch";
    case FTM_DIAG_ZERO: return "zero_timestamp";
    case FTM_DIAG_RTT_NEGATIVE: return "negative_rtt";
    case FTM_DIAG_RTT_LARGE: return "large_rtt";
    case FTM_DIAG_ACCEPTED: return "accepted_for_fit";
    default: return "unknown";
    }
}

const char *ftm_clock_diag_classify(bool startup_ready, bool reference,
    const clock_model_t *model, uint32_t raw, int64_t timer_us, int64_t span_us,
    int64_t *extended_us, int64_t *reference_age_us)
{
    *extended_us = 0; *reference_age_us = 0;
    if (!startup_ready) return "wifi_not_ready";
    /* Wrap anchor is always the local timer; see sample_mac_clock(). The
     * reported age is measured against the model epoch, which is what the
     * stale/future classification below is actually about. */
    uint64_t anchor = (uint64_t)timer_us;
    *extended_us = strobe_mac_extend(raw, anchor);
    *reference_age_us = reference ? 0
        : *extended_us - (int64_t)(model->fit_local_ps / 1000000ULL);
    if (!reference && !model->valid) return "invalid_model";
    if (*extended_us < 0) return "negative_epoch";
    if (span_us > 10 || span_us < 0) return "wide_read_span";
    if (!reference && *reference_age_us < 0) return "reference_future";
    if (!reference && *reference_age_us > 30000000) return "reference_stale";
    return "ready";
}

static void print_model(const char *label, const clock_model_t *m)
{
    printf("clockdiag %s valid=%d revision=%u ref_local_ps=%" PRIu64
           " ref_remote_ps=%" PRIu64 " slope=%.17g offset_ps=%.17g\n",
           label, m->valid, m->model_rev, m->ref_local_ps, m->ref_remote_ps,
           m->slope, m->offset_ps);
}

void ftm_sync_print_loop_stats(void);

int ftm_clock_diag_command(int argc, char **argv)
{
    (void)argv;
    if (argc != 1) { printf("usage: clockdiag\n"); return 1; }
    ftm_clock_diag_t d;
    bool present = ftm_clock_diag_copy(&d);
    int64_t now = esp_timer_get_time();
    printf("clockdiag record=%d generation=%" PRIu32 "\n", present, d.generation);
    ftm_sync_print_loop_stats();
    if (present) {
        printf("clockdiag report session=%" PRIu32 " count=%" PRIu32
               " index=%" PRIu32 " status=%u tuple=%d extensions=%d reason=%s"
               " published_us=%" PRId64 " age_us=%" PRId64 "\n",
               d.session, d.count, d.index, d.status, d.tuple_present,
               d.extensions_present, ftm_clock_diag_reason(d.reason), d.published_us,
               now-d.published_us);
        printf("clockdiag peer=%02x:%02x:%02x:%02x:%02x:%02x boot=%" PRIu32
               " epoch_valid=%d age_valid=%d anchor_us=%" PRIu64 " age_us=%" PRId64 "\n",
               d.peer[0],d.peer[1],d.peer[2],d.peer[3],d.peer[4],d.peer[5],d.peer_boot,
               d.peer_epoch_valid,d.peer_age_valid,d.peer_anchor_us,d.peer_age_us);
        printf("clockdiag report_clock present=%d mac_raw=%" PRIu32 " esp_before_us=%" PRId64
               " esp_after_us=%" PRId64 " local_anchor_us=%" PRIu64 "\n",
               d.local_clock_present,d.mac_raw,d.esp_before_us,d.esp_after_us,d.local_anchor_us);
        printf("clockdiag raw t1=%" PRIu64 " t2=%" PRIu64 " t3=%" PRIu64
               " t4=%" PRIu64 " driver_rtt_ps=%" PRIu32 " rssi=%d\n",
               d.raw[0],d.raw[1],d.raw[2],d.raw[3],d.driver_rtt,d.rssi);
        printf("clockdiag extended t1=%" PRIu64 " t2=%" PRIu64 " t3=%" PRIu64
               " t4=%" PRIu64 " computed_rtt_ps=%" PRId64 "\n",
               d.extended[0],d.extended[1],d.extended[2],d.extended[3],d.computed_rtt_ps);
        print_model("report_model", &d.model);
    }
    bool ready = wifi_startup_ready();
    bool reference = ready && wifi_is_master();
    clock_model_t current = clock_model_get();
    uint32_t raw = 0;
    int64_t timer = 0, span = INT64_MAX;
    /* No private Wi-Fi call before startup, including console recovery. */
    if (ready) for (int i=0; i<8; ++i) {
        int64_t before = esp_timer_get_time();
        uint32_t candidate = esp_wifi_internal_get_mac_clock_time();
        int64_t after = esp_timer_get_time();
        if (after-before < span) { span=after-before; timer=before+span/2; raw=candidate; }
    }
    int64_t extended, age;
    const char *reason=ftm_clock_diag_classify(ready,reference,&current,raw,timer,span,&extended,&age);
    printf("clockdiag current reference=%d reason=%s mac_raw=%" PRIu32
           " esp_us=%" PRId64 " span_us=%" PRId64 " extended_mac_us=%" PRId64
           " ref_age_us=%" PRId64 "\n", reference,reason,raw,timer,span,extended,age);
    print_model("current_model", &current);
    return 0;
}
