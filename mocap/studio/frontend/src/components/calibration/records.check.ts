/* Calibration input self-check:
 *   node --experimental-strip-types src/components/calibration/records.check.ts
 * Pins the constellation rules (mirror of wand_routes.rs validate) and the
 * tracking-session reuse guard used by the extrinsic wand/zero actions. */
import assert from "node:assert/strict";

import { blobReadiness, parseConstellation, trackingMismatch, wandActionBlocker } from "./records.ts";

assert.deepEqual(parseConstellation("0,0,0\n100 0 0\n\n0,100,0\n"), { points: [[0, 0, 0], [100, 0, 0], [0, 100, 0]], error: null });
for (const bad of ["", "  \n ", "0,0", "0,0,x", "0,0,0\n10,0,0", "0,0,0\n0,0,0.5\n9,9,9", Array.from({ length: 17 }, (_, i) => `${i * 10},0,0`).join("\n")]) {
  assert.ok(parseConstellation(bad).error, `accepted ${JSON.stringify(bad)}`);
}

const running = { running: true, resolution: "qvga", active_node_ids: [1, 0] };
assert.equal(trackingMismatch({ ...running, running: false }, "vga", [0, 1]), null, "stopped session is started, not refused");
assert.equal(trackingMismatch(running, "qvga", [0, 1]), null, "same resolution and camera set is reused");
assert.equal(trackingMismatch(running, "vga", [0, 1]), "Tracking is running at QVGA on nodes 0,1; this calibration needs VGA on nodes 0,1. Stop tracking first.");
assert.ok(trackingMismatch(running, "qvga", [0, 1, 2]), "missing camera refused");

assert.equal(blobReadiness(3, 3).tone, "ok");
assert.deepEqual([3, 5, 1, 0, undefined].map((n) => blobReadiness(n, 3).tone), ["ok", "warn", "warn", "bad", "idle"], "0 blobs is worse than extra blobs; green only for exact");
assert.match(blobReadiness(5, 3).hint, /lower exposure/);
assert.match(blobReadiness(1, 3).hint, /raise exposure/);

const go = { blocked: null, busy: false, detecting: true, mismatch: null, knobsStale: false, ready: 2, total: 4, leds: 3 };
assert.equal(wandActionBlocker(go), null);
for (const [patch, want] of [[{ ready: 1 }, /1\/4 cameras see all 3 LEDs · need 2/], [{ knobsStale: true }, /Detector settings/], [{ mismatch: "x" }, /restart/], [{ detecting: false }, /Start live view/], [{ busy: true }, /running/], [{ blocked: "No intrinsics" }, /No intrinsics/]] as const) {
  assert.match(wandActionBlocker({ ...go, ...patch }) ?? "", want, JSON.stringify(patch));
}


console.log("calibration records OK: constellation rules, tracking reuse guard, blob readiness, wand action guard");
