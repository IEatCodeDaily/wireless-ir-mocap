/*
 * centroid_detector.c -- see centroid_detector.h.
 *
 * Faithful C port of code/mocap/irtracking/centroid_detection.py
 * (RunLengthCentroidDetector + _Moments + _UnionFind).
 *
 * Working memory is allocated once and reused. LIVE_TRACK is single-threaded,
 * so per-frame allocation only added latency and PSRAM fragmentation.
 */
#include "centroid_detector.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "esp_attr.h"
#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "sdkconfig.h"
#include "soc/soc_caps.h"

static const char *TAG = "centroid";

/* ---- moments (port of _Moments) ----
 * sum_xx uses the identity sum(k^2, k=a..b) = [b(b+1)(2b+1) - (a-1)a(2a-1)] / 6
 * so we accumulate second moments analytically per run, exactly like the Python.
 *
 * int64 is required: at VGA (640 wide), sum_xx for a full bright row is
 * ~640^3/3 ~ 8.7e7, and a component spanning many rows can reach ~1e9 -- fits
 * comfortably in int64. */
typedef struct {
    /* Field order is load-bearing: this struct must stay 32 bytes (see the
     * _Static_assert below) or the MAX_RUNS_TOTAL workspace grows 192 KiB of
     * internal SRAM. int64 first, then the 32-bit pair, then the 16-bit quad,
     * lands exactly on 32 with no tail padding. peak_luma lives in a parallel
     * array (s_run_peak) because one more byte here costs 8 bytes of padding
     * per run, i.e. 64 KiB, versus 8 KiB for the side array.
     *
     * Intensity-weighted centroid: weighting by (luma - threshold + 1)
     * instead of counting every above-threshold pixel as 1 recovers the
     * sub-pixel information the threshold throws away. Simulated over 600
     * sub-pixel placements of a Gaussian marker (sigma 1.6 px, 255 peak,
     * threshold 60, 1.5 LSB noise):
     *   binary                  mean 0.1031 px, p95 0.1903
     *   raw-luma weighted       mean 0.0439 px, p95 0.0826
     *   background-subtracted   mean 0.0131 px, p95 0.0228   <- this
     * Subtracting the pedestal matters: a constant offset drags the weighted
     * estimate back toward the binary centre it is meant to improve on.
     *
     * Overflow: worst case is a fully saturated FHD frame. sum_w peaks at
     * 5.3e8 (int32 holds 2.1e9); 16*sum_wx peaks at 1.6e13, ~568000x inside
     * int64. Binary first moments needed by the eccentricity filter live in
     * second_moments_t, which is only allocated when that filter is on. */
    int64_t sum_wx, sum_wy;
    int32_t area, sum_w;
    uint16_t min_x, min_y, max_x, max_y;
} moments_t;

typedef struct {
    int64_t sum_xx;
    int64_t sum_yy;
    int64_t sum_xy;
    /* Binary first moments, needed to centre the covariance. They live here
     * rather than in moments_t so the hot-path struct stays at 32 bytes:
     * this one is only allocated when check_eccentricity is on, which the
     * tracking path leaves off. */
    int64_t sum_x;
    int64_t sum_y;
} second_moments_t;

static inline void moments_init(moments_t *m, second_moments_t *second)
{
    m->area = 0;
    m->sum_w = 0;
    m->sum_wx = 0;
    m->sum_wy = 0;
    if (second) {
        second->sum_xx = 0;
        second->sum_yy = 0;
        second->sum_xy = 0;
        second->sum_x = 0;
        second->sum_y = 0;
    }
    m->min_x = m->min_y = UINT16_MAX;
    m->max_x = m->max_y = 0;
}

/* Add a horizontal run [x0..x1] on row y.  Geometry remains exact; expensive
 * second moments are optional because only eccentricity filtering needs them.
 *
 * `row` and `threshold` drive the intensity-weighted centroid accumulators.
 * Pass row = NULL to accumulate binary-only (used by the self-tests that
 * synthesise runs without a backing image). */
static inline void moments_add_run(moments_t *m, second_moments_t *second,
                                   int y, int x0, int x1,
                                   const uint8_t *row, uint8_t threshold)
{
    int count = x1 - x0 + 1;
    m->area += count;
    if (row) {
        /* Weight by luma above the threshold pedestal. +1 keeps a pixel
         * exactly at the threshold from contributing zero weight, which would
         * silently drop the blob's outer ring from the estimate.
         * Per-run sums in 32 bits, folded into the 64-bit totals once per
         * run: 64-bit multiply-adds per pixel made a blown-out VGA frame cost
         * ~30 ms, past the 28.6 ms slot, halving the paced rate. Exact:
         * w <= 256, x < 4096, run <= 4096 px -> sum_wx <= 4,293,918,720 <
         * UINT32_MAX; sum_wy = y * sum_w. */
        uint32_t sw = 0, swx = 0;
        for (int x = x0; x <= x1; x++) {
            uint32_t w = (uint32_t)row[x] - threshold + 1U;
            sw  += w;
            swx += w * (uint32_t)x;
        }
        m->sum_w  += sw;
        m->sum_wx += swx;
        m->sum_wy += (int64_t)sw * y;
    } else {
        /* Binary fallback: count*(x0+x1) is always even, so /2 is exact. */
        m->sum_w  += count;
        m->sum_wx += (int64_t)count * (x0 + x1) / 2;
        m->sum_wy += (int64_t)y * count;
    }
    /* Second moments only feed the optional eccentricity filter.  Tracking
     * leaves that filter disabled, so avoid three 64-bit products and a
     * divide for every run in the normal hot path. */
    if (second) {
        int64_t s_x = (int64_t)count * (x0 + x1) / 2;
        int64_t hi = (int64_t)x1 * (x1 + 1) * (2 * x1 + 1);
        int64_t lo = (int64_t)(x0 - 1) * x0 * (2 * x0 - 1);
        second->sum_xx += (hi - lo) / 6;
        second->sum_yy += (int64_t)y * y * count;
        second->sum_xy += (int64_t)y * s_x;
        second->sum_x  += s_x;
        second->sum_y  += (int64_t)y * count;
    }
    if (x0 < m->min_x) m->min_x = x0;
    if (x1 > m->max_x) m->max_x = x1;
    if (y  < m->min_y) m->min_y = y;
    if (y  > m->max_y) m->max_y = y;
}

static inline void moments_merge(moments_t *dst, second_moments_t *dst_second,
                                 const moments_t *src,
                                 const second_moments_t *src_second)
{
    dst->area     += src->area;
    dst->sum_w    += src->sum_w;
    dst->sum_wx   += src->sum_wx;
    dst->sum_wy   += src->sum_wy;
    if (dst_second && src_second) {
        dst_second->sum_xx += src_second->sum_xx;
        dst_second->sum_yy += src_second->sum_yy;
        dst_second->sum_xy += src_second->sum_xy;
        dst_second->sum_x  += src_second->sum_x;
        dst_second->sum_y  += src_second->sum_y;
    }
    if (src->min_x < dst->min_x) dst->min_x = src->min_x;
    if (src->max_x > dst->max_x) dst->max_x = src->max_x;
    if (src->min_y < dst->min_y) dst->min_y = src->min_y;
    if (src->max_y > dst->max_y) dst->max_y = src->max_y;
}

/* Eccentricity from the second moments (port of _Moments.detection). Returns
 * 0.0 if undefined. Used only when check_eccentricity is set. */
static float moments_eccentricity(const moments_t *m,
                                  const second_moments_t *second)
{
    if (m->area < 1 || !second) return 0.0f;
    double cx = (double)second->sum_x / m->area;
    double cy = (double)second->sum_y / m->area;
    double cov_xx = (double)second->sum_xx / m->area - cx * cx;
    double cov_yy = (double)second->sum_yy / m->area - cy * cy;
    double cov_xy = (double)second->sum_xy / m->area - cx * cy;
    if (cov_xx < 0) cov_xx = 0;
    double trace = cov_xx + cov_yy;
    double root = sqrt(fmax(0.0, (cov_xx - cov_yy) * (cov_xx - cov_yy) + 4.0 * cov_xy * cov_xy));
    double lam_maj = fmax(0.0, 0.5 * (trace + root));
    double lam_min = fmax(0.0, 0.5 * (trace - root));
    if (lam_maj < 1e-12) return 0.0f;
    return (float)sqrt(fmax(0.0, 1.0 - lam_min / lam_maj));
}

static inline bool moments_before(const moments_t *left,
                                  const moments_t *right)
{
    return left->min_y < right->min_y ||
           (left->min_y == right->min_y && left->min_x < right->min_x);
}

/* Insert one valid component into the exact first `capacity` entries ordered
 * by (min_y,min_x). Components beyond the output capacity can never become
 * visible on the wire, so sorting all of them only creates O(n^2) noise cost.
 * Discards are counted: a frame truncated at the cap looks identical on the
 * wire to a frame that genuinely held `capacity` markers, and silently
 * dropping real detections is a correctness problem, not a capacity detail. */
/* Reject components touching the image border. Lens vignetting and readout
 * edge artifacts produce fixed bright specks in the corners, which showed up
 * live as detections pinned to exactly (6,5) (312,4) (6,234) (312,234) on a
 * 320x240 frame - the four corners - while the real marker moved across the
 * scene. cfg->border is the margin in pixels at each edge. */
static inline bool component_in_border(const moments_t *m, uint16_t border,
                                       int width, int height)
{
    if (!border) return false;
    return m->min_x < border || m->min_y < border ||
           m->max_x >= (uint16_t)(width - border) ||
           m->max_y >= (uint16_t)(height - border);
}

static void select_component(const moments_t *components, int component,
                             int *selected, int *count, int capacity,
                             uint32_t *discarded)
{
    int position = *count;
    while (position > 0 &&
           moments_before(&components[component],
                          &components[selected[position - 1]])) {
        position--;
    }
    if (position >= capacity) {
        if (discarded) (*discarded)++;
        return;
    }
    if (*count >= capacity && discarded) (*discarded)++;
    int next_count = *count < capacity ? *count + 1 : *count;
    for (int index = next_count - 1; index > position; index--) {
        selected[index] = selected[index - 1];
    }
    selected[position] = component;
    *count = next_count;
}

/* ---- union-find (port of _UnionFind, path-compressed + union-by-rank) ---- */
typedef struct {
    uint16_t *parent;
    uint8_t *rank;
    int     count;
    int     cap;
} uf_t;

static int uf_make(uf_t *u)
{
    if (u->count >= u->cap) {
        /* Table full: this run goes unlabeled (dropped). Should not happen if
         * the table is sized correctly; we log once. */
        return -1;
    }
    int l = u->count++;
    u->parent[l] = l;
    u->rank[l] = 0;
    return l;
}

static int uf_find(uf_t *u, int label)
{
    if (label < 0) return -1;
    int root = label;
    while (u->parent[root] != root) root = u->parent[root];
    /* path compression */
    while (u->parent[label] != label) {
        int p = u->parent[label];
        u->parent[label] = root;
        label = p;
    }
    return root;
}

static int uf_union(uf_t *u, int a, int b)
{
    a = uf_find(u, a);
    b = uf_find(u, b);
    if (a < 0 || b < 0) return (a < 0) ? b : a;
    if (a == b) return a;
    if (u->rank[a] < u->rank[b]) { int t = a; a = b; b = t; }
    u->parent[b] = a;
    if (u->rank[a] == u->rank[b]) u->rank[a]++;
    return a;
}

/* ---- run descriptor: [x0, x1, label] for the previous/next row scan ---- */
typedef struct { uint16_t x0, x1, label; } run_desc_t;

/* Frame-wide bound, not a per-row limit. Noisy SXGA exhausted 4096 runs in
 * measured frames; keep exact filtering/geometry while allowing 8192. */
#define MAX_RUNS_TOTAL 8192
#define FAST_SELECTED_CAP 64

_Static_assert(MAX_RUNS_TOTAL <= UINT16_MAX,
               "union-find labels must fit in uint16_t");
_Static_assert(sizeof(moments_t) <= 32,
               "default moments workspace must stay cache-efficient");

static COREDUMP_DRAM_ATTR moments_t *s_run_mom;
/* Parallel to s_run_mom: peak luma per run label. Kept out of moments_t so
 * that struct stays exactly 32 bytes (8 KiB here vs 64 KiB of struct padding). */
static COREDUMP_DRAM_ATTR uint8_t *s_run_peak;
static COREDUMP_DRAM_ATTR second_moments_t *s_second_mom;
static COREDUMP_DRAM_ATTR uint16_t *s_parent;
static COREDUMP_DRAM_ATTR uint8_t *s_rank;
static int s_valid_inline[FAST_SELECTED_CAP];
static int *s_valid_idx = s_valid_inline;
static size_t s_valid_cap = FAST_SELECTED_CAP;
static run_desc_t *s_prev;
static run_desc_t *s_curr;
static size_t s_row_cap;
static volatile bool s_last_overflow;
/* Valid components dropped because the caller's output array was full. */
static volatile uint32_t s_last_discarded;

#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
typedef struct __attribute__((aligned(16))) {
    uint8_t sign_xor[16];
    uint8_t threshold_xor[16];
} pie_cmp_ctx_t;

extern size_t centroid_pie_skip_dark16(const uint8_t *pixels, size_t bytes,
                                       const pie_cmp_ctx_t *ctx);
static pie_cmp_ctx_t s_pie_ctx;
static uint8_t s_pie_threshold;
static bool s_pie_ctx_valid;

static void prepare_pie_context(uint8_t threshold)
{
    if (s_pie_ctx_valid && threshold == s_pie_threshold) return;
    memset(s_pie_ctx.sign_xor, 0x80, sizeof(s_pie_ctx.sign_xor));
    memset(s_pie_ctx.threshold_xor, threshold ^ 0x80,
           sizeof(s_pie_ctx.threshold_xor));
    s_pie_threshold = threshold;
    s_pie_ctx_valid = true;
}
#endif

static void *alloc_hot(size_t bytes)
{
    void *memory = heap_caps_malloc(bytes, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    return memory ? memory : malloc(bytes);
}

static bool ensure_selected_capacity(size_t capacity)
{
    if (capacity <= s_valid_cap) return true;
    int *grown = alloc_hot(sizeof(*grown) * capacity);
    if (!grown) return false;
    if (s_valid_idx != s_valid_inline) free(s_valid_idx);
    s_valid_idx = grown;
    s_valid_cap = capacity;
    return true;
}

typedef struct {
    bool active;
    uint16_t width;
    uint16_t height;
    uint16_t next_y;
    centroid_cfg_t cfg;
    uf_t uf;
    run_desc_t *prev;
    run_desc_t *curr;
    int prev_n;
} stream_state_t;

static COREDUMP_DRAM_ATTR stream_state_t s_stream;
bool centroid_detector_release(void)
{
    if (s_stream.active) return false;
    free(s_run_mom); s_run_mom = NULL;
    free(s_run_peak); s_run_peak = NULL;
    free(s_second_mom); s_second_mom = NULL;
    free(s_parent); s_parent = NULL;
    free(s_rank); s_rank = NULL;
    free(s_prev); s_prev = NULL;
    free(s_curr); s_curr = NULL;
    if (s_valid_idx != s_valid_inline) free(s_valid_idx);
    s_valid_idx = s_valid_inline;
    s_valid_cap = FAST_SELECTED_CAP;
    s_row_cap = 0;
    memset(&s_stream, 0, sizeof(s_stream));
    return true;
}

static unsigned s_algorithm = 3; /* 0 scalar, 1 SWAR, 2 prefix PIE, 3 PIE between runs */
bool centroid_detector_set_algorithm(unsigned algorithm)
{
    if (s_stream.active || algorithm > 3) return false;
    s_algorithm = algorithm;
    return true;
}

typedef uint32_t alias_u32_t __attribute__((may_alias));

/* Return one high bit per byte whose unsigned value is >= threshold. For the
 * normal IR threshold range (128..255), stripping each byte's sign bit makes
 * the remaining value 0..127. Adding (256-threshold) sets that sign bit iff
 * the original low seven bits reach threshold-128. No byte can overflow 255,
 * so the packed 32-bit add cannot carry into a neighbouring pixel. */
static inline uint32_t threshold_mask4(const uint8_t *pixels,
                                       uint8_t threshold)
{
    uint32_t word;
    /* Camera framebuffer rows and all supported widths are word-aligned. The
     * aligned hot path avoids two out-of-line libc memcpy calls per 8 dark
     * pixels (19,200 calls for an empty QVGA frame). Preserve memcpy as the
     * defined-behaviour fallback for incremental/API callers with odd rows. */
    if (((uintptr_t)pixels & (sizeof(word) - 1U)) == 0) {
        word = *(const alias_u32_t *)pixels;
    } else {
        memcpy(&word, pixels, sizeof(word));
    }
    if (threshold >= 128) {
        uint32_t add = 0x01010101u * (256u - threshold);
        uint32_t low_ge = ((word & 0x7f7f7f7fu) + add) & 0x80808080u;
        return (word & 0x80808080u) & low_ge;
    }
    /* The tracking default is 220. Keep the uncommon low-threshold path
     * straightforward; it does not affect the measured marker workload. */
    return ((uint32_t)(pixels[0] >= threshold) << 7) |
           ((uint32_t)(pixels[1] >= threshold) << 15) |
           ((uint32_t)(pixels[2] >= threshold) << 23) |
           ((uint32_t)(pixels[3] >= threshold) << 31);
}

static bool ensure_workspace(size_t row_cap, bool need_second_moments)
{
    if (!s_run_mom) s_run_mom = malloc(sizeof(*s_run_mom) * MAX_RUNS_TOTAL);
    if (!s_run_peak) s_run_peak = malloc(sizeof(*s_run_peak) * MAX_RUNS_TOTAL);
    if (need_second_moments && !s_second_mom)
        s_second_mom = malloc(sizeof(*s_second_mom) * MAX_RUNS_TOTAL);
    if (!s_parent) s_parent = alloc_hot(sizeof(*s_parent) * MAX_RUNS_TOTAL);
    if (!s_rank) s_rank = alloc_hot(sizeof(*s_rank) * MAX_RUNS_TOTAL);
    if (row_cap > s_row_cap) {
        run_desc_t *next_prev = alloc_hot(sizeof(*next_prev) * row_cap);
        run_desc_t *next_curr = alloc_hot(sizeof(*next_curr) * row_cap);
        if (!next_prev || !next_curr) {
            free(next_prev);
            free(next_curr);
            return false;
        }
        free(s_prev);
        free(s_curr);
        s_prev = next_prev;
        s_curr = next_curr;
        s_row_cap = row_cap;
    }
    return s_run_mom && s_run_peak && (!need_second_moments || s_second_mom) && s_parent &&
           s_rank && s_prev && s_curr;
}

bool centroid_detector_prepare(uint16_t width)
{
    return width > 0 && ensure_workspace(width / 2 + 2, false);
}

bool centroid_stream_begin(uint16_t width, uint16_t height,
                           const centroid_cfg_t *cfg)
{
    s_last_overflow = false;
    s_last_discarded = 0;
    if (!cfg || width == 0 || height == 0 ||
        width > UINT16_MAX / 16 || height > UINT16_MAX / 16 ||
        !ensure_workspace(width / 2 + 2, cfg->check_eccentricity)) return false;
    s_stream = (stream_state_t) {
        .active = true,
        .width = width,
        .height = height,
        .cfg = *cfg,
        .uf = { .parent = s_parent, .rank = s_rank,
                .count = 0, .cap = MAX_RUNS_TOTAL },
        .prev = s_prev,
        .curr = s_curr,
        .prev_n = 0,
    };
#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
    prepare_pie_context(cfg->threshold);
#endif
    return true;
}

bool centroid_stream_row(uint16_t y, const uint8_t *row)
{
    if (!s_stream.active) return false;
    if (!row || y >= s_stream.height || y != s_stream.next_y) {
        s_stream.active = false;
        return false;
    }
    run_desc_t *curr = s_stream.curr;
    int curr_n = 0;
    const int width = s_stream.width;
    const uint8_t threshold = s_stream.cfg.threshold;
    int x = 0;
#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
    /* PIE 128-bit loads silently align addresses down, so never invoke the
     * kernel unless the actual row pointer is aligned. The returned offset is
     * a complete-block multiple and the first mixed block is processed by the
     * exact existing scanner below. */
    if (s_algorithm >= 2 && ((uintptr_t)row & 15U) == 0 && width >= 16) {
        x = (int)centroid_pie_skip_dark16(row, (size_t)width, &s_pie_ctx);
    }
#endif
    int prev_scan = 0;
    while (x < width) {
#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
        if (s_algorithm == 3) {
            while (x < width && (((uintptr_t)(row + x)) & 15U) && row[x] < threshold) x++;
            if (x + 16 <= width && (((uintptr_t)(row + x)) & 15U) == 0)
                x += (int)centroid_pie_skip_dark16(row + x, (size_t)(width - x), &s_pie_ctx);
            if (x >= width) break;
        }
#endif

        /* Locate the first threshold-qualified pixel in each 8-pixel batch.
         * This is an exact packed unsigned comparison, not downsampling. It
         * also skips pixels in the 128..threshold-1 range which the older
         * high-bit-only test had to revisit one by one. */
        if (s_algorithm >= 1 && x + 8 <= width) {
            uint32_t lo = threshold_mask4(row + x, threshold);
            uint32_t hi = threshold_mask4(row + x + 4, threshold);
            if ((lo | hi) == 0) {
                x += 8;
                continue;
            }
            x += lo ? (__builtin_ctz(lo) >> 3)
                    : 4 + (__builtin_ctz(hi) >> 3);
        }
        uint8_t luma = row[x];
        if (luma < threshold) {
            x++;
            continue;
        }
        int x0 = x;
        uint8_t peak = luma;
        x++;
        while (x < width) {
            luma = row[x];
            if (luma < threshold) break;
            if (luma > peak) peak = luma;
            x++;
        }
        int x1 = x - 1;
        int label = uf_make(&s_stream.uf);
        if (label < 0) {
            s_last_overflow = true;
            s_stream.active = false;
            return false;
        }
        second_moments_t *second = s_stream.cfg.check_eccentricity
            ? &s_second_mom[label] : NULL;
        moments_init(&s_run_mom[label], second);
        moments_add_run(&s_run_mom[label], second, y, x0, x1, row, threshold);
        s_run_peak[label] = peak;

        while (prev_scan < s_stream.prev_n &&
               s_stream.prev[prev_scan].x1 < x0 - 1) prev_scan++;
        int pi = prev_scan;
        while (pi < s_stream.prev_n && s_stream.prev[pi].x0 <= x1 + 1) {
            label = uf_union(&s_stream.uf, label, s_stream.prev[pi].label);
            pi++;
        }
        if (curr_n < (int)s_row_cap) {
            curr[curr_n++] = (run_desc_t) { .x0 = x0, .x1 = x1, .label = label };
        }
    }
    run_desc_t *tmp = s_stream.prev;
    s_stream.prev = s_stream.curr;
    s_stream.curr = tmp;
    s_stream.prev_n = curr_n;
    s_stream.next_y++;
    return true;
}

int centroid_stream_end(centroid_t *out, int out_cap)
{
    if (!s_stream.active) return 0;
    if (!out || out_cap <= 0 || s_stream.next_y != s_stream.height) {
        s_stream.active = false;
        return 0;
    }
    int select_cap = out_cap < MAX_RUNS_TOTAL ? out_cap : MAX_RUNS_TOTAL;
    if (!ensure_selected_capacity((size_t)select_cap)) {
        s_stream.active = false;
        return 0;
    }
    s_stream.active = false;
    /* Fold each non-root run exactly once into its final union-find root.
     * The previous implementation copied every run into a second full-size
     * moments table and maintained a root->component map. Keeping the merged
     * result at the root is integer-identical and removes ~150 KiB of PSRAM
     * workspace plus one full copy/merge layer per frame. */
    for (int label = 0; label < s_stream.uf.count; label++) {
        int root = uf_find(&s_stream.uf, label);
        if (root >= 0 && root != label) {
            moments_merge(&s_run_mom[root],
                          s_stream.cfg.check_eccentricity
                              ? &s_second_mom[root] : NULL,
                          &s_run_mom[label],
                          s_stream.cfg.check_eccentricity
                              ? &s_second_mom[label] : NULL);
            if (s_run_peak[label] > s_run_peak[root])
                s_run_peak[root] = s_run_peak[label];
        }
    }
    int n_valid = 0;
    for (int label = 0; label < s_stream.uf.count; label++) {
        if (s_stream.uf.parent[label] != label) continue;
        if (s_run_mom[label].area < s_stream.cfg.min_area ||
            s_run_mom[label].area > s_stream.cfg.max_area) continue;
        if (component_in_border(&s_run_mom[label], s_stream.cfg.border,
                                s_stream.width, s_stream.height)) continue;
        if (s_stream.cfg.check_eccentricity &&
            moments_eccentricity(&s_run_mom[label], &s_second_mom[label]) >
                s_stream.cfg.max_eccentricity) continue;
        select_component(s_run_mom, label, s_valid_idx, &n_valid, select_cap,
                         (uint32_t *)&s_last_discarded);
    }
    int n_out = 0;
    for (int i = 0; i < n_valid && n_out < out_cap; i++) {
        const moments_t *m = &s_run_mom[s_valid_idx[i]];
        /* sum_w >= area (every weight is >= 1) and area > 0 here, so no
         * divide-by-zero guard is needed. */
        out[n_out] = (centroid_t) {
            .x_q4 = (uint16_t)((16LL * m->sum_wx + m->sum_w / 2) / m->sum_w),
            .y_q4 = (uint16_t)((16LL * m->sum_wy + m->sum_w / 2) / m->sum_w),
            .area = (uint16_t)m->area,
            .peak_luma = s_run_peak[s_valid_idx[i]],
            .flags = 0,
            .min_x = (uint16_t)m->min_x,
            .min_y = (uint16_t)m->min_y,
            .max_x = (uint16_t)m->max_x,
            .max_y = (uint16_t)m->max_y,
        };
        n_out++;
    }
    return n_out;
}

static inline uint8_t pixel_luma(const uint8_t *row, int x, bool rgb565)
{
    if (!rgb565) return row[x];
    uint16_t packed = (uint16_t)row[x * 2] | ((uint16_t)row[x * 2 + 1] << 8);
    uint8_t r = (uint8_t)(((packed >> 11) & 0x1F) << 3);
    uint8_t g = (uint8_t)(((packed >> 5) & 0x3F) << 2);
    uint8_t b = (uint8_t)((packed & 0x1F) << 3);
    return (uint8_t)(((uint16_t)r * 77 + (uint16_t)g * 150 +
                      (uint16_t)b * 29) >> 8);
}

static int centroid_detect_impl(const uint8_t *pixels, bool rgb565,
                                uint16_t width, uint16_t height,
                                const centroid_cfg_t *cfg,
                                centroid_t *out, int out_cap)
{
    s_last_overflow = false;
    s_last_discarded = 0;
    if (!pixels || !cfg || !out || out_cap <= 0 || width == 0 || height == 0 ||
        width > UINT16_MAX / 16 || height > UINT16_MAX / 16) return 0;

    size_t row_cap = width / 2 + 2;
    if (!ensure_workspace(row_cap, cfg->check_eccentricity)) {
        ESP_LOGE(TAG, "alloc failure (runs=%d)", MAX_RUNS_TOTAL);
        return 0;
    }
    int select_cap = out_cap < MAX_RUNS_TOTAL ? out_cap : MAX_RUNS_TOTAL;
    if (!ensure_selected_capacity((size_t)select_cap)) {
        ESP_LOGE(TAG, "selection workspace allocation failed (entries=%d)", select_cap);
        return 0;
    }
    moments_t *run_mom = s_run_mom;
    uf_t uf = {
        .parent = s_parent,
        .rank = s_rank,
        .count = 0,
        .cap = MAX_RUNS_TOTAL,
    };

    /* Previous-row runs (for 8-connectivity matching). */
    run_desc_t *prev = s_prev;
    run_desc_t *curr = s_curr;
    int prev_n = 0, curr_n = 0;

    for (uint16_t y = 0; y < height; y++) {
        const uint8_t *row = pixels + (size_t)y * width * (rgb565 ? 2 : 1);
        curr_n = 0;
        /* Find horizontal runs in this row >= threshold. */
        int x = 0;
        int prev_scan = 0;
        while (x < width) {
            uint8_t luma = pixel_luma(row, x, rgb565);
            if (luma >= cfg->threshold) {
                int x0 = x;
                uint8_t peak = luma;
                x++;
                while (x < width) {
                    luma = pixel_luma(row, x, rgb565);
                    if (luma < cfg->threshold) break;
                    if (luma > peak) peak = luma;
                    x++;
                }
                int x1 = x - 1;

                int label = uf_make(&uf);
                if (label < 0) {
                    s_last_overflow = true;
                    break;
                }
                second_moments_t *second = cfg->check_eccentricity
                    ? &s_second_mom[label] : NULL;
                moments_init(&run_mom[label], second);
                /* RGB565 rows are 2 bytes per pixel, so row[x] is not a luma
                 * sample; fall back to binary weighting there rather than
                 * weighting by a byte that means nothing. Y8 is the tracking
                 * path and gets the weighted estimate. */
                moments_add_run(&run_mom[label], second, y, x0, x1,
                                rgb565 ? NULL : row, cfg->threshold);
                /* Fresh label from uf_make, so assign rather than max against
                 * whatever the previous frame left in the parallel array. */
                s_run_peak[label] = peak;

                /* Merge with previous-row runs that overlap [x0-1 .. x1+1]
                 * (8-connectivity). This matches the Python's two-pointer scan. */
                while (prev_scan < prev_n && prev[prev_scan].x1 < x0 - 1) {
                    prev_scan++;
                }
                int pi = prev_scan;
                while (pi < prev_n && prev[pi].x0 <= x1 + 1) {
                    label = uf_union(&uf, label, prev[pi].label);
                    pi++;
                }

                if (curr_n < (int)row_cap) {
                    curr[curr_n].x0 = x0;
                    curr[curr_n].x1 = x1;
                    curr[curr_n].label = label;
                    curr_n++;
                }
            } else {
                x++;
            }
        }
        /* swap prev/curr */
        run_desc_t *tmp = prev; prev = curr; curr = tmp;
        prev_n = curr_n;
    }

    int n_out = 0;
    /* Merge every run directly into its final root. This is the same exact
     * integer reduction as the streamed detector and avoids a second moments
     * table in the legacy RGB565 path as well. */
    for (int label = 0; label < uf.count; label++) {
        int root = uf_find(&uf, label);
        if (root >= 0 && root != label) {
            moments_merge(&run_mom[root],
                          cfg->check_eccentricity ? &s_second_mom[root] : NULL,
                          &run_mom[label],
                          cfg->check_eccentricity ? &s_second_mom[label] : NULL);
            if (s_run_peak[label] > s_run_peak[root])
                s_run_peak[root] = s_run_peak[label];
        }
    }

    /* Filter + emit. Sort by (y, x) -- selection by min_y then min_x into out[]. */
    /* First pass: collect valid root labels. */
    int *valid_idx = s_valid_idx;
    int n_valid = 0;
    for (int label = 0; label < uf.count; label++) {
        if (uf.parent[label] != label) continue;
        if (run_mom[label].area < cfg->min_area ||
            run_mom[label].area > cfg->max_area) continue;
        if (component_in_border(&run_mom[label], cfg->border, width, height)) continue;
        if (cfg->check_eccentricity &&
            moments_eccentricity(&run_mom[label], &s_second_mom[label]) >
                cfg->max_eccentricity) continue;
        select_component(run_mom, label, valid_idx, &n_valid, select_cap,
                         (uint32_t *)&s_last_discarded);
    }

    /* Emit centroids (capped at out_cap). */
    for (int i = 0; i < n_valid && n_out < out_cap; i++) {
        const moments_t *m = &run_mom[valid_idx[i]];
        /* x_q4 = round(16 * sum_wx / sum_w); intensity-weighted. */
        long long xq = (16LL * m->sum_wx + m->sum_w / 2) / m->sum_w;
        long long yq = (16LL * m->sum_wy + m->sum_w / 2) / m->sum_w;
        out[n_out].x_q4 = (uint16_t)xq;
        out[n_out].y_q4 = (uint16_t)yq;
        out[n_out].area = (uint16_t)m->area;
        out[n_out].peak_luma = s_run_peak[valid_idx[i]];
        out[n_out].flags = 0;
        out[n_out].min_x = (uint16_t)m->min_x;
        out[n_out].min_y = (uint16_t)m->min_y;
        out[n_out].max_x = (uint16_t)m->max_x;
        out[n_out].max_y = (uint16_t)m->max_y;
        n_out++;
    }

    return n_out;
}

int centroid_detect(const uint8_t *gray, uint16_t width, uint16_t height,
                    const centroid_cfg_t *cfg, centroid_t *out, int out_cap)
{
    /* Use the same exact packed-threshold row scanner that previously only
     * served streamed JPEG decode. This examines every native Y8 pixel, eight
     * at a time when below threshold, and keeps identical run connectivity and
     * centroid moments. It is not spatial downsampling. */
    if (!centroid_stream_begin(width, height, cfg)) return 0;
    for (uint16_t y = 0; y < height; y++) {
        if (!centroid_stream_row(y, gray + (size_t)y * width)) return 0;
    }
    return centroid_stream_end(out, out_cap);
}

int centroid_detect_rgb565(const uint8_t *rgb565, uint16_t width, uint16_t height,
                           const centroid_cfg_t *cfg, centroid_t *out, int out_cap)
{
    return centroid_detect_impl(rgb565, true, width, height, cfg, out, out_cap);
}

uint32_t centroid_detector_last_discarded(void)
{
    return s_last_discarded;
}

bool centroid_detector_last_overflow(void)
{
    return s_last_overflow;
}

bool centroid_detector_selftest(void)
{
    /* pass 0 exercises the 16-byte PIE row path; pass 1 deliberately offsets
     * the same bytes and proves the exact generic fallback agrees. */
    uint8_t pixels[272] __attribute__((aligned(16)));
#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
    uint8_t pie_pixels[336] __attribute__((aligned(16)));
#endif
    uint8_t *noisy = heap_caps_malloc(320 * 76,
                                      MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!noisy) noisy = malloc(320 * 76);
    if (!noisy) {
        ESP_LOGE(TAG, "selftest scratch allocation failed");
        return false;
    }
    static const uint8_t low_thresholds[] = { 0, 1, 64, 127 };
    centroid_t out[2];
    centroid_cfg_t cfg = CENTROID_CFG_DEFAULT();
    cfg.min_area = 1;
    cfg.max_area = 256;

#if CONFIG_FTMCS_CENTROID_PIE && CONFIG_IDF_TARGET_ESP32S3 && SOC_SIMD_INSTRUCTION_SUPPORTED
    /* Exhaust the raw SIMD kernel's thresholds and tail lengths. Complete
     * blocks must skip exactly; a byte equal to threshold must stop at its
     * containing block because detector qualification is >= threshold. */
    for (int threshold = 0; threshold < 256; threshold++) {
        prepare_pie_context((uint8_t)threshold);
        memset(pie_pixels, threshold ? threshold - 1 : 0,
               sizeof(pie_pixels));
        for (size_t length = 0; length <= sizeof(pie_pixels); length++) {
            size_t expected = threshold ? (length / 16U) * 16U : 0;
            size_t actual = centroid_pie_skip_dark16(
                pie_pixels, length, &s_pie_ctx);
            if (actual != expected) {
                ESP_LOGE(TAG,
                         "PIE length selftest failed threshold=%d len=%u expected=%u actual=%u",
                         threshold, (unsigned)length, (unsigned)expected,
                         (unsigned)actual);
                goto fail;
            }
        }
        if (threshold) {
            for (int lane = 0; lane < 16; lane++) {
                memset(pie_pixels, threshold - 1, sizeof(pie_pixels));
                pie_pixels[32 + lane] = (uint8_t)threshold;
                size_t actual = centroid_pie_skip_dark16(
                    pie_pixels, 96, &s_pie_ctx);
                if (actual != 32) {
                    ESP_LOGE(TAG,
                             "PIE lane selftest failed threshold=%d lane=%d actual=%u",
                             threshold, lane, (unsigned)actual);
                    goto fail;
                }
            }
        }
        /* Deterministic mixed masks exercise multiple bright lanes and
         * threshold-adjacent values against a scalar leading-block oracle. */
        static const size_t mixed_lengths[] = {
            0, 15, 16, 17, 31, 32, 33, 95, 96, 97, 335, 336,
        };
        uint32_t rng = 0x9e3779b9U ^ (uint32_t)threshold;
        for (int trial = 0; trial < 8; trial++) {
            for (size_t i = 0; i < sizeof(pie_pixels); i++) {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                static const int offsets[] = { -255, -1, 0, 1, 255 };
                int value = threshold + offsets[rng % 5U];
                pie_pixels[i] = (uint8_t)(value < 0 ? 0 : value > 255 ? 255 : value);
            }
            for (size_t li = 0; li < sizeof(mixed_lengths) / sizeof(mixed_lengths[0]); li++) {
                size_t length = mixed_lengths[li];
                size_t expected = 0;
                while (expected + 16 <= length) {
                    bool all_dark = true;
                    for (size_t lane = 0; lane < 16; lane++) {
                        if (pie_pixels[expected + lane] >= threshold) {
                            all_dark = false;
                            break;
                        }
                    }
                    if (!all_dark) break;
                    expected += 16;
                }
                size_t actual = centroid_pie_skip_dark16(
                    pie_pixels, length, &s_pie_ctx);
                if (actual != expected) {
                    ESP_LOGE(TAG,
                             "PIE mixed selftest failed threshold=%d trial=%d len=%u expected=%u actual=%u",
                             threshold, trial, (unsigned)length,
                             (unsigned)expected, (unsigned)actual);
                    goto fail;
                }
            }
        }
        taskYIELD();
    }
#endif

    for (int pass = 0; pass < 16; pass++) {
        uint8_t *row = pixels + pass;
        for (int value = 0; value < 256; value++) row[value] = (uint8_t)value;
        for (int threshold_index = 0; threshold_index < 132; threshold_index++) {
            const uint8_t threshold = threshold_index < 4
                ? low_thresholds[threshold_index]
                : (uint8_t)(threshold_index - 4 + 128);
            cfg.threshold = threshold;
            memset(out, 0, sizeof(out));
            int count = centroid_detect(row, 256, 1, &cfg, out, 2);
            const int area = 256 - threshold;
            /* The row is a luma ramp (row[v] == v), so the weighted centroid
             * is NOT the midpoint: each pixel contributes (v - threshold + 1).
             * This is the point of the weighting - a brighter side of the blob
             * pulls the estimate toward it. Computed here the same way the
             * detector does, so the test proves the arithmetic rather than
             * restating it. */
            int64_t sum_w = 0, sum_wx = 0;
            for (int v = threshold; v <= 255; v++) {
                const int64_t w = (int64_t)v - threshold + 1;
                sum_w += w;
                sum_wx += w * v;
            }
            const uint16_t expected_x_q4 =
                (uint16_t)((16 * sum_wx + sum_w / 2) / sum_w);
            if (count != 1 || out[0].area != area ||
                out[0].x_q4 != expected_x_q4 || out[0].y_q4 != 0 ||
                out[0].min_x != threshold || out[0].max_x != 255 ||
                out[0].peak_luma != 255 || centroid_detector_last_overflow()) {
                ESP_LOGE(TAG, "selftest failed pass=%d threshold=%u count=%d area=%u x_q4=%u",
                         pass, threshold, count, count > 0 ? out[0].area : 0,
                         count > 0 ? out[0].x_q4 : 0);
                goto fail;
            }
        }
    }
    memset(pixels, 0, 128);
    pixels[5] = pixels[20] = pixels[2 * 32 + 8] = pixels[2 * 32 + 25] = 255;
    cfg.threshold = 220;
    memset(out, 0, sizeof(out));
    int count = centroid_detect(pixels, 32, 4, &cfg, out, 2);
    if (count != 2 || out[0].min_x != 5 || out[0].min_y != 0 ||
        out[1].min_x != 20 || out[1].min_y != 0) {
        ESP_LOGE(TAG, "bounded selection selftest failed count=%d", count);
        goto fail;
    }

    /* 6,080 isolated one-pixel components exceed the former 4,096-run cap.
     * The bounded selector must still return the first two in scan order
     * without degrading the frame into a misleading empty result. */
    memset(noisy, 0, 320 * 76);
    for (int y = 0; y < 76; y += 2) {
        for (int x = 0; x < 320; x += 2) noisy[y * 320 + x] = 255;
    }
    cfg.min_area = 1;
    cfg.max_area = 1;
    memset(out, 0, sizeof(out));
    count = centroid_detect(noisy, 320, 76, &cfg, out, 2);
    if (count != 2 || centroid_detector_last_overflow() ||
        out[0].min_x != 0 || out[0].min_y != 0 ||
        out[1].min_x != 2 || out[1].min_y != 0) {
        ESP_LOGE(TAG, "high-run selftest failed count=%d overflow=%u",
                 count, centroid_detector_last_overflow());
        goto fail;
    }

    /* Exercise the optional split second-moment workspace. A horizontal line
     * is highly eccentric and must be rejected, while a 2x2 square passes. */
    memset(pixels, 0, 16);
    pixels[0] = pixels[1] = pixels[2] = 255;
    cfg.check_eccentricity = true;
    cfg.max_eccentricity = 0.5f;
    cfg.min_area = 1;
    cfg.max_area = 4;
    if (centroid_detect(pixels, 4, 4, &cfg, out, 2) != 0) {
        ESP_LOGE(TAG, "eccentricity rejection selftest failed");
        goto fail;
    }
    memset(pixels, 0, 16);
    pixels[0] = pixels[1] = pixels[4] = pixels[5] = 255;
    count = centroid_detect(pixels, 4, 4, &cfg, out, 2);
    if (count != 1 || out[0].area != 4 || out[0].x_q4 != 8 ||
        out[0].y_q4 != 8) {
        ESP_LOGE(TAG, "eccentricity acceptance selftest failed count=%d", count);
        goto fail;
    }
    /* Negative control for the intensity weighting.
     *
     * A 2x2 blob whose right column is much brighter than its left. The BINARY
     * centroid sits exactly at x_q4 = 8 (midway); the weighted centroid must
     * be pulled right, toward the bright column. If weighting ever regresses
     * to binary this asserts, where the uniform-blob tests above would not -
     * they pass either way, because uniform intensity makes the two identical.
     *
     * Weights are (v - threshold + 1) with threshold 220:
     *   left  column v=230 -> 11, right column v=255 -> 36
     *   x = (11*0 + 36*1) * 2 / ((11 + 36) * 2) = 36/47 = 0.766 px
     *   x_q4 = round(16 * 0.766) = 12 */
    memset(pixels, 0, 16);
    pixels[0] = pixels[4] = 230;
    pixels[1] = pixels[5] = 255;
    cfg.check_eccentricity = false;
    count = centroid_detect(pixels, 4, 4, &cfg, out, 2);
    if (count != 1 || out[0].area != 4 || out[0].x_q4 != 12 ||
        out[0].y_q4 != 8) {
        ESP_LOGE(TAG,
                 "weighted-centroid selftest failed count=%d x_q4=%u (expected 12; 8 means binary)",
                 count, count > 0 ? out[0].x_q4 : 0);
        goto fail;
    }
    cfg.check_eccentricity = true;
    /* Differential check against the independent scalar row scanner. Exercise
     * alignment, tails, connectivity, threshold equality and output truncation
     * on deterministic randomized frames; all optimized scans must be exact. */
    unsigned saved_algorithm = s_algorithm;
    uint32_t seed = 0xabc12345;
    for (unsigned trial = 0; trial < 48; ++trial) {
        unsigned w = 31 + trial % 35, h = 17;
        for (unsigned i = 0; i < w * h; ++i) {
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            noisy[i] = (uint8_t)seed;
        }
        cfg = (centroid_cfg_t)CENTROID_CFG_DEFAULT();
        cfg.threshold = (uint8_t)(trial * 37);
        cfg.min_area = 1; cfg.max_area = 1024;
        centroid_t reference[16] = {0};
        int expected = centroid_detect_impl(noisy, false, w, h, &cfg, reference, 16);
        for (unsigned algorithm = 0; algorithm < 4; ++algorithm) {
            centroid_t actual[16] = {0}; s_algorithm = algorithm;
            int found = centroid_detect(noisy, w, h, &cfg, actual, 16);
            if (found != expected || memcmp(reference, actual, expected * sizeof(centroid_t)) != 0) {
                s_algorithm = saved_algorithm;
                ESP_LOGE(TAG, "differential scan failed trial=%u algorithm=%u", trial, algorithm);
                goto fail;
            }
        }
    }
    s_algorithm = saved_algorithm;
    free(noisy);
    return true;

fail:
    free(noisy);
    return false;
}
