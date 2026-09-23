/*
 * clock_model.h -- Affine clock model between a node's local clock and the
 *                  hub's (remote) clock, fitted by least squares from Wi-Fi FTM
 *                  timestamps.
 *
 * Model (the thesis contribution, see research_focus.md "Clock synchronization
 * model" and the fts project approach):
 *
 *     hub_time = a * node_time + b          (affine, a ~= 1 + drift)
 *
 * In picosecond units. The fit is centred (we subtract a reference epoch from
 * both axes) so the doubles keep full precision over hours of runtime.
 *
 * Per FTM frame we receive the four raw timestamps T1..T4 (wifi_ftm_report_entry_t).
 * For the i-th frame:
 *     rtt_i   = (T4 - T1) - (T3 - T2)       round-trip path time (ps)
 *     remote_i = T1 + rtt_i/2               hub's clock at the instant the
 *                                           frame arrived at the node
 *     local_i  = T2                         node's own clock at that instant
 *
 * We then keep the most recent (local, remote) pairs in a circular buffer and
 * re-fit after every session. Frames whose rtt is a robust (MAD) outlier are
 * rejected as non-line-of-sight before fitting -- this is the LOS filter.
 *
 * Thread-safety: callers must hold the lock returned by clock_model_lock().
 * All public functions take the lock themselves unless noted.
 */
#ifndef CLOCK_MODEL_H
#define CLOCK_MODEL_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A single (remote, local) timing sample, both in picoseconds.
 * remote = hub clock estimate at RX; local = node clock at RX. */
typedef struct {
    uint64_t remote_ps;   /* T1 + rtt/2 */
    uint64_t local_ps;    /* T2          */
    int32_t  rtt_ps;      /* (T4-T1)-(T3-T2), kept for stats/filtering */
    int8_t   rssi;        /* dBm, from the FTM report entry */
} clock_sample_t;

/* Result of a least-squares fit. residual_* are in nanoseconds. */
typedef struct {
    bool     valid;            /* enough inliers to trust the fit */
    uint16_t model_rev;        /* incremented on every successful re-fit */
    double   slope;            /* a, dimensionless (~1.0) */
    double   offset_ps;        /* b, in picoseconds (hub = a*node + b) */
    double   drift_ppm;        /* (slope-1)*1e6 */
    double   resid_ns_std;     /* RMS residual of inliers, ns */
    double   resid_ns_max;     /* max |residual| of inliers, ns */
    double   r2;               /* coefficient of determination */
    double   rtt_med_ns;       /* median RTT over inliers, ns */
    double   rtt_p95_ns;       /* 95th percentile RTT over inliers, ns */
    uint32_t n_inlier;         /* inliers used for this fit */
    uint32_t n_total;          /* total samples currently in the window */
    /* Reference epoch used for centring (so callers can map absolute times).
     * This is the OLDEST inlier in the window, not the time of the fit: with
     * a 64-sample window it is routinely 60-90 s old on a healthy node. Use
     * fit_local_ps to judge recency; using ref_local_ps rejected good
     * models as stale and stalled tracking. */
    uint64_t ref_local_ps;
    uint64_t ref_remote_ps;
    /* Local epoch of the NEWEST sample in the fit: how recent this clock
     * domain actually is. */
    uint64_t fit_local_ps;
} clock_model_t;

/* Initialise the model with a circular window of capacity `window` samples.
 * capacity <= 0 selects a sane default (64). Must be called once before use. */
void clock_model_init(int window);

/* Drop samples/model when the elected time reference changes. */
void clock_model_reset(void);

/* Map a node (local) timestamp, in picoseconds, into the hub time domain using
 * the current model. Returns 0 (and logs once) if the model is not yet valid. */
uint64_t clock_model_to_hub(uint64_t local_ps);

/* Inverse map: hub time -> node time. */
uint64_t clock_model_to_node(uint64_t hub_ps);

/* Get a snapshot of the current model (thread-safe copy). */
clock_model_t clock_model_get(void);

/* Push the fresh FTM samples from one session, then re-fit.
 * samples: array of clock_sample_t (one per received FTM frame).
 * The function applies the LOS outlier filter, appends inliers to the sliding
 * window, and recomputes the affine fit. Returns the new model snapshot. */
clock_model_t clock_model_add_session(const clock_sample_t *samples, uint32_t count);

#ifdef __cplusplus
}
#endif
#endif /* CLOCK_MODEL_H */
