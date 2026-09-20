/* Checks for the preview outage policy. Plain Node, no test framework:
 *   node --experimental-strip-types src/app/camera/preview-outage.check.ts
 */
import assert from "node:assert/strict";
import { shouldReportOutage, OUTAGE_GRACE_MS } from "./preview-outage.ts";

/* The bug this guards: a transient miss was reported immediately, so the
 * "reconnecting" banner flashed on and off over a canvas that still held a
 * good frame. Measured gaps were 68-178 ms against a 100 ms cadence. */
assert.equal(
  shouldReportOutage(1000, 1000 + 178),
  false,
  "a 178 ms gap is normal delivery jitter and must NOT be reported",
);

assert.equal(
  shouldReportOutage(1000, 1000 + 500),
  false,
  "half a second of silence is still recoverable, not an outage",
);

assert.equal(
  shouldReportOutage(1000, 1000 + OUTAGE_GRACE_MS + 1),
  true,
  "a sustained gap past the grace period IS a real outage",
);

/* Before any frame has arrived there is nothing to compare against; reporting
 * here fires an error before the first frame could physically be delivered. */
assert.equal(
  shouldReportOutage(null, 999_999),
  false,
  "must not report an outage before the first frame has ever arrived",
);

/* The page initialises its tracker to 0, not null. If 0 were treated as a
 * real timestamp, `now - 0` always exceeds the grace period and every startup
 * miss becomes an outage - the exact banner-flashing this fix removes. */
assert.equal(
  shouldReportOutage(0, 999_999),
  false,
  "0 means no frame yet, not a 1970 timestamp",
);

/* The grace period must exceed the worst measured jitter, or the banner comes
 * straight back. 178 ms was the measured maximum at 10 fps; leave real margin
 * for slower cadences. */
assert.ok(
  OUTAGE_GRACE_MS > 178 * 2,
  "grace period must clear the measured delivery jitter with margin",
);

console.log("preview-outage: all checks passed");
