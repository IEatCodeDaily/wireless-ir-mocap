/*
 * centroid_detector.c -- see centroid_detector.h.
 *
 * Faithful C port of code/mocap/irtracking/centroid_detection.py
 * (RunLengthCentroidDetector + _Moments + _UnionFind).
 *
 * Memory layout: we allocate two working buffers at detect() entry (from the
 * stack-sized heap via malloc, freed at exit) -- one for the per-run moments
 * accumulated during the single pass, and one for the union-find parent/rank
 * tables. Both are sized by max_runs_per_row * (height or 2), capped.
 */
#include "centroid_detector.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "esp_log.h"

static const char *TAG = "centroid";

/* ---- moments (port of _Moments) ----
 * sum_xx uses the identity sum(k^2, k=a..b) = [b(b+1)(2b+1) - (a-1)a(2a-1)] / 6
 * so we accumulate second moments analytically per run, exactly like the Python.
 *
 * int64 is required: at VGA (640 wide), sum_xx for a full bright row is
 * ~640^3/3 ~ 8.7e7, and a component spanning many rows can reach ~1e9 -- fits
 * comfortably in int64. */
typedef struct {
    int32_t area;
    int64_t sum_x;
    int64_t sum_y;
    int64_t sum_xx;
    int64_t sum_yy;
    int64_t sum_xy;
    int64_t sum_luma;
    int32_t min_x, min_y, max_x, max_y;
    uint8_t peak_luma;
} moments_t;

static void moments_init(moments_t *m)
{
    memset(m, 0, sizeof(*m));
    m->min_x = m->min_y = INT32_MAX;
    m->max_x = m->max_y = -1;
}

/* Add a horizontal run [x0..x1] on row y. luma_sum = sum of gray[] over the run.
 * Matches _Moments.add_run exactly. */
static void moments_add_run(moments_t *m, int y, int x0, int x1, int32_t luma_sum)
{
    int count = x1 - x0 + 1;
    /* sum_x = count * (x0 + x1) / 2  -- matches the Python (integer div) */
    int64_t s_x = (int64_t)count * (x0 + x1) / 2;
    /* sum_xx = [x1(x1+1)(2x1+1) - (x0-1)x0(2x0-1)] / 6 */
    int64_t hi = (int64_t)x1 * (x1 + 1) * (2 * x1 + 1);
    int64_t lo = (int64_t)(x0 - 1) * x0 * (2 * x0 - 1);
    int64_t s_xx = (hi - lo) / 6;

    m->area    += count;
    m->sum_x   += s_x;
    m->sum_y   += (int64_t)y * count;
    m->sum_xx  += s_xx;
    m->sum_yy  += (int64_t)y * y * count;
    m->sum_xy  += (int64_t)y * s_x;
    m->sum_luma += luma_sum;
    if (x0 < m->min_x) m->min_x = x0;
    if (x1 > m->max_x) m->max_x = x1;
    if (y  < m->min_y) m->min_y = y;
    if (y  > m->max_y) m->max_y = y;
}

static void moments_merge(moments_t *dst, const moments_t *src)
{
    dst->area     += src->area;
    dst->sum_x    += src->sum_x;
    dst->sum_y    += src->sum_y;
    dst->sum_xx   += src->sum_xx;
    dst->sum_yy   += src->sum_yy;
    dst->sum_xy   += src->sum_xy;
    dst->sum_luma += src->sum_luma;
    if (src->min_x < dst->min_x) dst->min_x = src->min_x;
    if (src->max_x > dst->max_x) dst->max_x = src->max_x;
    if (src->min_y < dst->min_y) dst->min_y = src->min_y;
    if (src->max_y > dst->max_y) dst->max_y = src->max_y;
    if (src->peak_luma > dst->peak_luma) dst->peak_luma = src->peak_luma;
}

/* Eccentricity from the second moments (port of _Moments.detection). Returns
 * 0.0 if undefined. Used only when check_eccentricity is set. */
static float moments_eccentricity(const moments_t *m)
{
    if (m->area < 1) return 0.0f;
    double cx = (double)m->sum_x / m->area;
    double cy = (double)m->sum_y / m->area;
    double cov_xx = (double)m->sum_xx / m->area - cx * cx;
    double cov_yy = (double)m->sum_y / m->area;  /* placeholder; fixed below */
    cov_yy = (double)m->sum_yy / m->area - cy * cy;
    double cov_xy = (double)m->sum_xy / m->area - cx * cy;
    if (cov_xx < 0) cov_xx = 0;
    double trace = cov_xx + cov_yy;
    double root = sqrt(fmax(0.0, (cov_xx - cov_yy) * (cov_xx - cov_yy) + 4.0 * cov_xy * cov_xy));
    double lam_maj = fmax(0.0, 0.5 * (trace + root));
    double lam_min = fmax(0.0, 0.5 * (trace - root));
    if (lam_maj < 1e-12) return 0.0f;
    return (float)sqrt(fmax(0.0, 1.0 - lam_min / lam_maj));
}

/* ---- union-find (port of _UnionFind, path-compressed + union-by-rank) ---- */
typedef struct {
    int32_t *parent;
    int32_t *rank;
    int     count;
    int     cap;
} uf_t;

static bool uf_init(uf_t *u, int cap)
{
    u->parent = malloc(sizeof(int32_t) * cap);
    u->rank   = malloc(sizeof(int32_t) * cap);
    if (!u->parent || !u->rank) {
        free(u->parent); free(u->rank);
        u->parent = NULL; u->rank = NULL;
        return false;
    }
    u->count = 0;
    u->cap = cap;
    return true;
}

static void uf_free(uf_t *u)
{
    free(u->parent); free(u->rank);
    u->parent = NULL; u->rank = NULL;
}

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
typedef struct { int16_t x0, x1; int32_t label; } run_desc_t;

/* Maximum runs we support per row. At VGA, a sparse marker scene produces very
 * few; we cap generously. The moments + uf tables are sized off this * 2. */
#define MAX_RUNS_TOTAL 2048

int centroid_detect(const uint8_t *gray, uint16_t width, uint16_t height,
                    const centroid_cfg_t *cfg,
                    centroid_t *out, int out_cap)
{
    if (!gray || !cfg || !out || out_cap <= 0 || width == 0 || height == 0) return 0;

    /* Per-run moments table (indexed by label). */
    moments_t *run_mom = malloc(sizeof(moments_t) * MAX_RUNS_TOTAL);
    uf_t uf;
    if (!uf_init(&uf, MAX_RUNS_TOTAL) || !run_mom) {
        ESP_LOGE(TAG, "alloc failure (runs=%d)", MAX_RUNS_TOTAL);
        free(run_mom); uf_free(&uf);
        return 0;
    }

    /* Previous-row runs (for 8-connectivity matching). */
    run_desc_t *prev = malloc(sizeof(run_desc_t) * (width / 2 + 2));
    run_desc_t *curr = malloc(sizeof(run_desc_t) * (width / 2 + 2));
    if (!prev || !curr) {
        free(run_mom); uf_free(&uf); free(prev); free(curr);
        return 0;
    }
    int prev_n = 0, curr_n = 0;

    for (uint16_t y = 0; y < height; y++) {
        const uint8_t *row = gray + (size_t)y * width;
        curr_n = 0;
        /* Find horizontal runs in this row >= threshold. */
        int x = 0;
        while (x < width) {
            if (row[x] >= cfg->threshold) {
                int x0 = x;
                int32_t luma_sum = row[x];
                uint8_t peak = row[x];
                x++;
                while (x < width && row[x] >= cfg->threshold) {
                    luma_sum += row[x];
                    if (row[x] > peak) peak = row[x];
                    x++;
                }
                int x1 = x - 1;

                int label = uf_make(&uf);
                if (label < 0) break;
                moments_init(&run_mom[label]);
                moments_add_run(&run_mom[label], y, x0, x1, luma_sum);
                if (peak > run_mom[label].peak_luma) run_mom[label].peak_luma = peak;

                /* Merge with previous-row runs that overlap [x0-1 .. x1+1]
                 * (8-connectivity). This matches the Python's two-pointer scan. */
                int pi = 0;
                while (pi < prev_n && prev[pi].x1 < x0 - 1) pi++;
                while (pi < prev_n && prev[pi].x0 <= x1 + 1) {
                    label = uf_union(&uf, label, prev[pi].label);
                    pi++;
                }

                if (curr_n < (int)(width / 2 + 1)) {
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

    /* Resolve roots and merge per-component moments. */
    /* Build a compact root->index map. roots_used tracks which labels are roots. */
    int n_out = 0;
    /* We reuse run_mom in place: for each label, find its root; if it's the
     * first time we see that root, it becomes a component; otherwise merge. */
    /* root_idx[root] = component index in out[] (built lazily via a side table). */
    int *root_first = malloc(sizeof(int) * uf.count);
    if (!root_first) {
        free(run_mom); uf_free(&uf); free(prev); free(curr);
        return 0;
    }
    for (int i = 0; i < uf.count; i++) root_first[i] = -1;

    /* Temporary array of merged moments, indexed by component. */
    moments_t *comp = malloc(sizeof(moments_t) * (uf.count + 1));
    int n_comp = 0;
    if (!comp) {
        free(run_mom); uf_free(&uf); free(prev); free(curr); free(root_first);
        return 0;
    }

    for (int label = 0; label < uf.count; label++) {
        int root = uf_find(&uf, label);
        if (root < 0) continue;
        if (root_first[root] < 0) {
            root_first[root] = n_comp;
            comp[n_comp] = run_mom[label];
            n_comp++;
        } else {
            moments_merge(&comp[root_first[root]], &run_mom[label]);
        }
    }

    /* Filter + emit. Sort by (y, x) -- selection by min_y then min_x into out[]. */
    /* First pass: collect valid component indices. n_comp is bounded by
     * uf.count <= MAX_RUNS_TOTAL; heap-alloc to avoid a large stack array. */
    int *valid_idx = malloc(sizeof(int) * (n_comp + 1));
    if (!valid_idx) {
        free(run_mom); uf_free(&uf); free(prev); free(curr); free(root_first); free(comp);
        return 0;
    }
    int n_valid = 0;
    for (int i = 0; i < n_comp; i++) {
        if (comp[i].area < cfg->min_area || comp[i].area > cfg->max_area) continue;
        if (cfg->check_eccentricity &&
            moments_eccentricity(&comp[i]) > cfg->max_eccentricity) continue;
        valid_idx[n_valid++] = i;
    }
    /* Simple insertion sort by (min_y, min_x) -- n_valid is small. */
    for (int i = 1; i < n_valid; i++) {
        int key = valid_idx[i];
        int j = i - 1;
        const moments_t *km = &comp[key];
        while (j >= 0) {
            const moments_t *jm = &comp[valid_idx[j]];
            if (jm->min_y > km->min_y ||
                (jm->min_y == km->min_y && jm->min_x > km->min_x)) {
                valid_idx[j + 1] = valid_idx[j];
                j--;
            } else break;
        }
        valid_idx[j + 1] = key;
    }

    /* Emit centroids (capped at out_cap). */
    for (int i = 0; i < n_valid && n_out < out_cap; i++) {
        const moments_t *m = &comp[valid_idx[i]];
        /* x_q4 = round(16 * sum_x / area);  y_q4 likewise. */
        long long xq = (16LL * m->sum_x + m->area / 2) / m->area;
        long long yq = (16LL * m->sum_y + m->area / 2) / m->area;
        out[n_out].x_q4 = (uint16_t)xq;
        out[n_out].y_q4 = (uint16_t)yq;
        out[n_out].area = (uint16_t)m->area;
        out[n_out].peak_luma = m->peak_luma;
        out[n_out].flags = 0;
        out[n_out].min_x = (uint16_t)m->min_x;
        out[n_out].min_y = (uint16_t)m->min_y;
        out[n_out].max_x = (uint16_t)m->max_x;
        out[n_out].max_y = (uint16_t)m->max_y;
        n_out++;
    }

    free(valid_idx);
    free(comp);
    free(root_first);
    free(run_mom);
    uf_free(&uf);
    free(prev);
    free(curr);
    return n_out;
}
