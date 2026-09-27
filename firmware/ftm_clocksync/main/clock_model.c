/*
 * clock_model.c -- see clock_model.h for the model and the design rationale.
 *
 * Implementation notes
 * --------------------
 * - The sliding window is a fixed-capacity circular buffer of clock_sample_t.
 * - The LOS filter computes the median absolute deviation (MAD) of the
 *   per-sample RTT and rejects samples more than N MADs from the median. This
 *   is the standard robust line-of-sight selector for FTM/ToA data.
 * - The affine fit is ordinary least squares on (local, remote) pairs, but with
 *   both axes centred by a reference epoch so the doubles do not lose precision
 *   over hours of runtime (timestamps are ~1e18 ps). The model is stored both
 *   in centred form and expanded to absolute a, b for the public mapping API.
 */
#include "clock_model.h"

#include <errno.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static const char *TAG = "clock_model";

#define DEFAULT_WINDOW 64
#define MIN_FIT_INLIERS 8          /* need at least this many inliers for a fit */
#define LOS_MAD_K 4.0             /* reject samples > k*MAD from the RTT median */
#define INF 1e30

/* ---- module state ---- */
static SemaphoreHandle_t s_lock = NULL;
static clock_sample_t   *s_buf = NULL;
static int               s_cap = 0;
static int               s_len = 0;       /* number of valid samples (<= s_cap) */
static int               s_head = 0;      /* next write slot (circular)        */
static clock_model_t     s_model;
static uint64_t          s_ref_local = 0;
static uint64_t          s_ref_remote = 0;
static bool              s_ref_set = false;
static bool              s_warned_invalid = false;

/* ---- small helpers ---- */

static int cmp_double(const void *a, const void *b)
{
    double da = *(const double *)a, db = *(const double *)b;
    return (da > db) - (da < db);
}

/* percentile of a sorted array (0..1). */
static double percentile_sorted(const double *sorted, int n, double p)
{
    if (n == 0) return 0.0;
    if (n == 1) return sorted[0];
    double idx = p * (n - 1);
    int lo = (int)idx;
    int hi = (lo + 1 < n) ? lo + 1 : lo;
    double frac = idx - lo;
    return sorted[lo] + frac * (sorted[hi] - sorted[lo]);
}

void clock_model_init(int window)
{
    if (s_lock) return;
    if (window <= 0) window = DEFAULT_WINDOW;
    SemaphoreHandle_t lock = xSemaphoreCreateMutex();
    if (!lock) {
        ESP_LOGE(TAG, "could not create clock-model mutex");
        return;
    }
    s_buf = calloc(window, sizeof(clock_sample_t));
    if (!s_buf) {
        vSemaphoreDelete(lock);
        ESP_LOGE(TAG, "could not allocate clock-model samples");
        return;
    }
    s_cap = window;
    s_len = 0;
    s_head = 0;
    memset(&s_model, 0, sizeof(s_model));
    s_ref_set = false;
    s_warned_invalid = false;
    /* Publish readiness only after both allocations and state initialization. */
    s_lock = lock;
    ESP_LOGI(TAG, "init: window=%d samples, LOS k=%.1f*mad, min_inliers=%d",
             s_cap, LOS_MAD_K, MIN_FIT_INLIERS);
}

void clock_model_reset(void)
{
    if (!s_lock) return;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_len = 0;
    s_head = 0;
    memset(&s_model, 0, sizeof(s_model));
    s_ref_local = 0;
    s_ref_remote = 0;
    s_ref_set = false;
    s_warned_invalid = false;
    xSemaphoreGive(s_lock);
    ESP_LOGI(TAG, "reset for new elected time reference");
}

/* ---- core fit, called with s_lock held ---- */
static void refit_locked(void)
{
    clock_model_t m = {0};
    m.model_rev = s_model.model_rev;   /* preserved; bumped only on success */

    if (s_len < MIN_FIT_INLIERS) {
        m.valid = false;
        m.n_total = s_len;
        m.n_inlier = 0;
        s_model = m;
        return;
    }

    /* 1. Build the RTT array for the LOS filter and compute median + MAD. */
    int n = s_len;
    double *rtts = malloc(sizeof(double) * n);
    /* working arrays of inliers (centred later) */
    double *lx = malloc(sizeof(double) * n);
    double *ly = malloc(sizeof(double) * n);
    if (!rtts || !lx || !ly) {
        ESP_LOGE(TAG, "alloc failure in refit (n=%d)", n);
        free(rtts); free(lx); free(ly);
        return;
    }
    for (int i = 0; i < n; i++) {
        rtts[i] = (double)s_buf[i].rtt_ps;
    }

    /* median RTT via sorting a copy */
    double *rtts_sorted = malloc(sizeof(double) * n);
    if (!rtts_sorted) {
        ESP_LOGE(TAG, "alloc failure for RTT sort (n=%d)", n);
        free(rtts); free(lx); free(ly);
        return;
    }
    memcpy(rtts_sorted, rtts, sizeof(double) * n);
    qsort(rtts_sorted, n, sizeof(double), cmp_double);
    double med_rtt = percentile_sorted(rtts_sorted, n, 0.5);

    /* MAD = median(|rtt - median|) */
    for (int i = 0; i < n; i++) rtts_sorted[i] = fabs(rtts[i] - med_rtt);
    qsort(rtts_sorted, n, sizeof(double), cmp_double);
    double mad = percentile_sorted(rtts_sorted, n, 0.5);
    /* scale MAD to ~sigma consistent (factor 1.4826) and apply k. */
    double thresh = LOS_MAD_K * 1.4826 * mad;

    /* 2. Select inliers and centre them. Use the very first inlier's raw
     *    timestamps as the reference epoch so centred values stay small. */
    uint64_t ref_local = 0, ref_remote = 0;
    bool have_ref = false;
    int nin = 0;
    for (int i = 0; i < n; i++) {
        if (thresh > 0 && fabs(rtts[i] - med_rtt) > thresh) continue;
        if (!have_ref) {
            ref_local = s_buf[i].local_ps;
            ref_remote = s_buf[i].remote_ps;
            have_ref = true;
        }
        lx[nin] = (double)s_buf[i].local_ps - (double)ref_local;
        ly[nin] = (double)s_buf[i].remote_ps - (double)ref_remote;
        nin++;
    }

    if (nin < MIN_FIT_INLIERS) {
        /* Not enough inliers after filtering -- keep old model, mark invalid. */
        m.valid = false;
        m.n_total = n;
        m.n_inlier = nin;
        free(rtts); free(lx); free(ly); free(rtts_sorted);
        s_model = m;
        ESP_LOGW(TAG, "only %d inliers after LOS filter (need %d)", nin, MIN_FIT_INLIERS);
        return;
    }

    /* 3. Ordinary least squares on centred data: y = a*x + b_c. */
    double sx = 0, sy = 0, sxx = 0, sxy = 0;
    for (int i = 0; i < nin; i++) {
        sx  += lx[i];
        sy  += ly[i];
        sxx += lx[i] * lx[i];
        sxy += lx[i] * ly[i];
    }
    double denom = nin * sxx - sx * sx;
    double a, b_c;   /* centred slope/intercept */
    if (fabs(denom) < 1e-6) {
        /* Degenerate (e.g. all samples at the same local time). Fall back to
         * unit slope and the mean offset. */
        a = 1.0;
        b_c = (sy - sx) / nin;
    } else {
        a = (nin * sxy - sx * sy) / denom;
        b_c = (sy - a * sx) / nin;
    }

    /* residuals (ns) for inliers */
    double ss_res = 0, ss_tot = 0, ymean = sy / nin, resid_max = 0;
    for (int i = 0; i < nin; i++) {
        double pred = a * lx[i] + b_c;
        double r = ly[i] - pred;            /* ps */
        ss_res += r * r;
        ss_tot += (ly[i] - ymean) * (ly[i] - ymean);
        double ar = fabs(r);
        if (ar > resid_max) resid_max = ar;
    }
    double resid_std_ps = sqrt(ss_res / nin);
    double r2 = (ss_tot > 0) ? (1.0 - ss_res / ss_tot) : 1.0;

    /* RTT stats over the inlier set */
    /* reuse rtts_sorted: rebuild from inliers */
    int j = 0;
    for (int i = 0; i < n && j < nin; i++) {
        if (thresh > 0 && fabs(rtts[i] - med_rtt) > thresh) continue;
        rtts_sorted[j++] = rtts[i];
    }
    qsort(rtts_sorted, nin, sizeof(double), cmp_double);
    double rtt_med = percentile_sorted(rtts_sorted, nin, 0.5);
    double rtt_p95 = percentile_sorted(rtts_sorted, nin, 0.95);

    /* 4. Expand centred model to absolute form: hub = a*node + b.
     *    centred: remote - ref_remote = a*(local - ref_local) + b_c
     *    => remote = a*local + (ref_remote - a*ref_local + b_c) */
    double b_abs = ((double)ref_remote - a * (double)ref_local) + b_c;

    /* Reject a fit built on degenerate ranging. A real FTM round trip is never
     * zero: light alone needs ~6.7 ns for a 1 m path, and the measured healthy
     * nodes report 9.4-17.2 ns. A node whose median RTT collapses to 0 is not
     * ranging - it is returning placeholder t1..t4 values, and a model fitted
     * to them is confidently wrong rather than absent.
     *
     * Observed on node 1: rtt_med_ns = 0.0 with an implausibly tight residual
     * (0.47 ns vs 3.5-9.1 ns on healthy nodes), which then mis-converted the
     * capture timestamp in synchronized mode. That produced negative capture
     * latency (-19453 and -60317 us, i.e. a frame apparently captured before
     * the trigger that requested it), so sync_capture discarded those frames
     * and the node delivered 4.5-24 fps against ~30 on its peers.
     *
     * Leaving the model invalid is the safe failure: synchronized capture waits
     * for a valid model instead of acting on a bad one, and the existing
     * clock_fail path already reports it. */
    if (!(rtt_med > 0.0) || !isfinite(rtt_med)) {
        s_model.valid = false;
        /* This guard fires on EVERY refit while a node ranges badly, so
         * returning without releasing the four working arrays leaks
         * 4 * n * sizeof(double) each time. Node 3 fell from largest_dma=31744
         * to 768 over 6.7 h that way, until the camera could no longer find
         * its ~61 kB contiguous DMA buffer and reported "no sensor detected". */
        free(rtts); free(lx); free(ly); free(rtts_sorted);
        return;
    }

    m.valid = true;
    m.model_rev = s_model.model_rev + 1;
    m.slope = a;
    m.offset_ps = b_abs;
    m.drift_ppm = (a - 1.0) * 1e6;
    m.resid_ns_std = resid_std_ps / 1000.0;
    m.resid_ns_max = resid_max / 1000.0;
    m.r2 = r2;
    m.rtt_med_ns = rtt_med / 1000.0;
    m.rtt_p95_ns = rtt_p95 / 1000.0;
    m.n_inlier = nin;
    m.n_total = n;
    m.ref_local_ps = ref_local;
    m.ref_remote_ps = ref_remote;
    /* Newest sample in the ring = how recent this fit is. s_head points at
     * the next write slot, so the last written entry is one before it. */
    m.fit_local_ps = s_len ? s_buf[(s_head + s_cap - 1) % s_cap].local_ps
                           : ref_local;

    free(rtts); free(lx); free(ly); free(rtts_sorted);
    s_model = m;
}

uint64_t clock_model_to_hub(uint64_t local_ps)
{
    if (!s_lock) return 0;
    uint64_t out = 0;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (s_model.valid) {
        out = (uint64_t)(s_model.slope * (double)local_ps + s_model.offset_ps);
    } else if (!s_warned_invalid) {
        ESP_LOGW(TAG, "model not yet valid; cannot map local->hub");
        s_warned_invalid = true;
    }
    xSemaphoreGive(s_lock);
    return out;
}

uint64_t clock_model_to_node(uint64_t hub_ps)
{
    if (!s_lock) return 0;
    uint64_t out = 0;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (s_model.valid && fabs(s_model.slope) > 1e-9) {
        out = (uint64_t)(((double)hub_ps - s_model.offset_ps) / s_model.slope);
    }
    xSemaphoreGive(s_lock);
    return out;
}

clock_model_t clock_model_get(void)
{
    clock_model_t copy = {0};
    if (!s_lock) return copy;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    copy = s_model;
    xSemaphoreGive(s_lock);
    return copy;
}

static void push_sample_locked(const clock_sample_t *s)
{
    /* Establish the centring reference on the very first sample we ever see,
     * so subsequent fits stay numerically tame. The refit recomputes it from
     * the first inlier each time, which is fine. */
    if (!s_ref_set) {
        s_ref_local = s->local_ps;
        s_ref_remote = s->remote_ps;
        s_ref_set = true;
    }
    s_buf[s_head] = *s;
    s_head = (s_head + 1) % s_cap;
    if (s_len < s_cap) s_len++;
}

clock_model_t clock_model_add_session(const clock_sample_t *samples, uint32_t count)
{
    if (!s_lock) {
        clock_model_t zero = {0};
        return zero;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    for (uint32_t i = 0; i < count; i++) {
        push_sample_locked(&samples[i]);
    }
    refit_locked();
    clock_model_t copy = s_model;
    xSemaphoreGive(s_lock);
    return copy;
}
