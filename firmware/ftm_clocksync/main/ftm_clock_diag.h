#pragma once
#include <stdbool.h>
#include <stdint.h>
#include "clock_model.h"

typedef enum {
    FTM_DIAG_EMPTY, FTM_DIAG_REPORT_ALLOC, FTM_DIAG_REPORT_READ,
    FTM_DIAG_SAMPLE_ALLOC, FTM_DIAG_NO_PEER_EPOCH, FTM_DIAG_ZERO,
    FTM_DIAG_RTT_NEGATIVE, FTM_DIAG_RTT_LARGE, FTM_DIAG_ACCEPTED
} ftm_diag_reason_t;

/* One bounded report snapshot. Raw fields are never rewritten by extension.
 * The retained tuple is the LAST report entry, including rejected entries.
 * model is the snapshot after report handling, not necessarily a fit of tuple. */
typedef struct {
    uint32_t generation, session, count, index, peer_boot, driver_rtt;
    uint8_t peer[6], status;
    int8_t rssi;
    bool tuple_present, extensions_present, peer_epoch_valid, peer_age_valid;
    bool local_clock_present;
    uint64_t raw[4], extended[4], local_anchor_us, peer_anchor_us;
    uint32_t mac_raw;
    int64_t esp_before_us, esp_after_us, peer_age_us, computed_rtt_ps;
    int64_t published_us;
    ftm_diag_reason_t reason;
    clock_model_t model;
} ftm_clock_diag_t;

void ftm_clock_diag_publish(const ftm_clock_diag_t *record);
bool ftm_clock_diag_copy(ftm_clock_diag_t *out);
const char *ftm_clock_diag_reason(ftm_diag_reason_t reason);
/* Pure classification of the existing strobe readiness rules; does not alter
 * strobe state or make an unsupported timestamp-domain assumption. */
const char *ftm_clock_diag_classify(bool startup_ready, bool reference,
    const clock_model_t *model, uint32_t raw, int64_t timer_us, int64_t span_us,
    int64_t *extended_us, int64_t *reference_age_us);
int ftm_clock_diag_command(int argc, char **argv);
