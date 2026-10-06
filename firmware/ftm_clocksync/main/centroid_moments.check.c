/* ponytail: proves moments_add_run's 32-bit per-run sums equal the old
 * per-pixel 64-bit accumulation, including the worst-case run (4096 px at
 * x up to 4095, w = 256). Build+run on the host:
 *   cc -O2 -o /tmp/mc centroid_moments.check.c && /tmp/mc */
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static void old_sum(const uint8_t *row, int x0, int x1, int y, uint8_t t,
                    int64_t *w_, int64_t *wx_, int64_t *wy_)
{
    for (int x = x0; x <= x1; x++) {
        int64_t w = (int64_t)row[x] - (int64_t)t + 1;
        *w_ += w; *wx_ += w * x; *wy_ += w * y;
    }
}

static void new_sum(const uint8_t *row, int x0, int x1, int y, uint8_t t,
                    int64_t *w_, int64_t *wx_, int64_t *wy_)
{
    uint32_t sw = 0, swx = 0;
    for (int x = x0; x <= x1; x++) {
        uint32_t w = (uint32_t)row[x] - t + 1U;
        sw += w; swx += w * (uint32_t)x;
    }
    *w_ += sw; *wx_ += swx; *wy_ += (int64_t)sw * y;
}

int main(void)
{
    static uint8_t row[4096];
    /* worst case: saturated full-width run at threshold 0 */
    for (int i = 0; i < 4096; i++) row[i] = 255;
    int64_t a[3] = {0}, b[3] = {0};
    old_sum(row, 0, 4095, 1079, 0, &a[0], &a[1], &a[2]);
    new_sum(row, 0, 4095, 1079, 0, &b[0], &b[1], &b[2]);
    assert(a[0] == b[0] && a[1] == b[1] && a[2] == b[2]);
    /* random runs and thresholds */
    srand(1);
    for (int trial = 0; trial < 100000; trial++) {
        uint8_t t = (uint8_t)(rand() % 256);
        for (int i = 0; i < 4096; i++) row[i] = (uint8_t)(t + rand() % (256 - t));
        int x0 = rand() % 4096, x1 = x0 + rand() % (4096 - x0), y = rand() % 2048;
        int64_t p[3] = {0}, q[3] = {0};
        old_sum(row, x0, x1, y, t, &p[0], &p[1], &p[2]);
        new_sum(row, x0, x1, y, t, &q[0], &q[1], &q[2]);
        assert(p[0] == q[0] && p[1] == q[1] && p[2] == q[2]);
    }
    puts("moments check: ok");
    return 0;
}
