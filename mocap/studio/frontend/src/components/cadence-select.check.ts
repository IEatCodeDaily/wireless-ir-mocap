/* Self-check for the cadence helpers. Node-runnable, no test framework:
 *   node --experimental-strip-types src/components/cadence-select.check.ts
 * The rules here decide when the operator is told to re-run a sweep, so a
 * silent regression would hide a rig that no longer holds sync. */
import assert from "node:assert/strict";

import { cadenceShortfall, clampCadence, latestProfileFor, trialsFor } from "./cadence.ts";
import type { SyncSweepHistoryEntry } from "../lib/api.ts";

const entry = (completed: number, resolution: string, fps: number, stream: "camera" | "tracking" = "camera"): SyncSweepHistoryEntry => ({
  started_unix_ms: completed - 1000,
  completed_unix_ms: completed,
  rerun_path: null,
  request: {},
  report: {
    estimator_window_us: 2000,
    cameras: [0, 2],
    stream,
    trials: [{
      resolution, fps, stream, cameras: 2, camera_ids: [0, 2], slots_seen: 100, slots_all_cameras: 100, full_slot_yield: 1,
      full_slots_per_s: fps, spread_median_us: 30, spread_p95_us: 60, spread_max_us: 90,
      median_bytes: 4096, measured_s: 20, nodes: [], verdict: "PASS", reason: "",
    }],
    profiles: [{ resolution, fps, spread_median_us: 30, full_slot_yield: 1, full_slots_per_s: fps }],
  },
});

// Custom cadence survives; the range is enforced, not a preset whitelist.
assert.equal(clampCadence(37), 37);
assert.equal(clampCadence(37, 30), 30);
assert.equal(clampCadence(0), 0, "0 means auto and must not be clamped up to the minimum");
assert.equal(clampCadence(Number.NaN), 0);

// Newest sweep wins so a stale run cannot keep recommending an old cadence.
const history = [entry(1_000, "qvga", 30), entry(2_000, "qvga", 60), entry(1_500, "vga", 15)];
assert.equal(latestProfileFor(history, "qvga")?.profile.fps, 60);
assert.equal(latestProfileFor(history, "hd"), null);
assert.equal(trialsFor(history, "qvga", 60).length, 1);

/* Streams must never borrow each other's evidence: tracking is compute-bound
 * on the node, camera preview is network-bound, so a rate proved for one says
 * nothing about the other. */
const mixed = [entry(3_000, "qvga", 60, "camera"), entry(4_000, "qvga", 20, "tracking")];
assert.equal(latestProfileFor(mixed, "qvga", "camera")?.profile.fps, 60);
assert.equal(latestProfileFor(mixed, "qvga", "tracking")?.profile.fps, 20);
assert.equal(latestProfileFor([entry(5_000, "vga", 30, "camera")], "vga", "tracking"), null,
  "a camera sweep must not be offered as tracking evidence");
assert.equal(trialsFor(mixed, "qvga", 60, "tracking").length, 0);

// Warn only when a sweep-verified cadence under-delivers.
assert.equal(cadenceShortfall(60, 20, 60)?.includes("Re-run Sync sweep"), true);
assert.equal(cadenceShortfall(60, 58, 60), null, "healthy delivery must not nag");
assert.equal(cadenceShortfall(90, 10, 60), null, "unverified over-request is the operator's choice");
assert.equal(cadenceShortfall(60, 20, null), null, "no sweep evidence means nothing to contradict");
assert.equal(cadenceShortfall(60, 0, 60), null, "a stream with no frames yet is not a shortfall");

console.log("cadence-select self-check passed");
