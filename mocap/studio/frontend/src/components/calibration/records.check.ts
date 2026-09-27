/* Calibration input self-check:
 *   node --experimental-strip-types src/components/calibration/records.check.ts
 * Pins the constellation rules (mirror of wand_routes.rs validate) and the
 * tracking-session reuse guard used by the extrinsic wand/zero actions. */
import assert from "node:assert/strict";

import { parseConstellation, trackingMismatch } from "./records.ts";

assert.deepEqual(parseConstellation("0,0,0\n100 0 0\n\n0,100,0\n"), { points: [[0, 0, 0], [100, 0, 0], [0, 100, 0]], error: null });
for (const bad of ["", "  \n ", "0,0", "0,0,x", "0,0,0\n10,0,0", "0,0,0\n0,0,0.5\n9,9,9", Array.from({ length: 17 }, (_, i) => `${i * 10},0,0`).join("\n")]) {
  assert.ok(parseConstellation(bad).error, `accepted ${JSON.stringify(bad)}`);
}

const running = { running: true, resolution: "qvga", active_node_ids: [1, 0] };
assert.equal(trackingMismatch({ ...running, running: false }, "vga", [0, 1]), null, "stopped session is started, not refused");
assert.equal(trackingMismatch(running, "qvga", [0, 1]), null, "same resolution and camera set is reused");
assert.equal(trackingMismatch(running, "vga", [0, 1]), "Tracking is running at QVGA on nodes 0,1; this calibration needs VGA on nodes 0,1. Stop tracking first.");
assert.ok(trackingMismatch(running, "qvga", [0, 1, 2]), "missing camera refused");

console.log("calibration records OK: constellation rules, tracking reuse guard");
