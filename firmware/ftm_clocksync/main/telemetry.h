/*
 * telemetry.h -- structured timing output.
 *
 * Two channels:
 *   1. Serial CSV   -- always on; one line per FTM frame and one summary line
 *                      per fitted session. This is the primary thesis dataset.
 *   2. UDP          -- (node only) one compact line per new model revision, to
 *                      the configured PC collector. Shares the Wi-Fi channel
 *                      with FTM so the thesis can characterise the coexistence
 *                      load. Can be disabled for an A/B comparison.
 *
 * Serial line schema (header printed once on telemetry_init):
 *   F,role,node_id,session,frame,T1,T2,T3,T4,rtt_ps,remote_ps,local_ps,rssi
 *   S,role,node_id,session,n,n_inlier,a,b,offset_ps,resid_ns_std,resid_ns_max,r2,rtt_med_ns,rtt_p95_ns,model_rev
 *   M,role,node_id,model_rev,drift_ppm,resid_ns_std,resid_ns_max,rtt_med_ns  (UDP-equivalent mirror)
 */
#ifndef TELEMETRY_H
#define TELEMETRY_H

#include <stdbool.h>
#include <stdint.h>

#include "clock_model.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Initialise telemetry. Call once after Wi-Fi is up (UDP needs the link).
 * node_id is fixed; role_name is only the initial label because elected role
 * is queried dynamically for every emitted row. */
void telemetry_init(uint8_t node_id, const char *role_name);

/* Point UDP model packets at the server (set by the `collector` command). */
void telemetry_set_host(const char *ip);

/* Emit a per-frame CSV row (serial only). Called from the FTM report handler. */
void telemetry_frame(uint32_t session, uint32_t frame,
                     uint64_t t1, uint64_t t2, uint64_t t3, uint64_t t4,
                     int32_t rtt_ps, uint64_t remote_ps, uint64_t local_ps,
                     int8_t rssi);

/* Emit a per-session summary row (serial) AND, if enabled, a UDP model packet.
 * model may be invalid (n_inlier < threshold); an invalid summary is still
 * logged so the dataset records every session attempt. */
void telemetry_session(uint32_t session, const clock_model_t *model);

#ifdef __cplusplus
}
#endif
#endif /* TELEMETRY_H */
