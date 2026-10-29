/* Track reader self-check (run by `pnpm lint`):
 *   node --experimental-strip-types src/app/tracking/tracks.check.ts
 * Pins the pose3d contract (/mnt/c/tmp/tracking_contract.md) and the
 * legacy single-marker fallback, so a field rename cannot silently blank the list. */
import assert from "node:assert/strict";

import { ingest, ingestBodies, visibleTracks } from "./tracks.ts";

// Contract batch: server fields are taken verbatim.
const batch = {
  id: 7, position: [41.2, -28.9, -60.3], hits: 118,
  tracks: [
    { id: 7, position: [41.2, -28.9, -60.3], hits: 118, velocity: [412, -95.5, 3.1], state: "confirmed", quality: 0.87, age_s: 1.96 },
    { id: 9, position: [101, 30.2, -41.7], hits: 2, velocity: [0, 0, 0], state: "tentative", quality: 0.08, age_s: 0.03 },
  ],
};
let t = ingest({}, batch, 10_000);
const [a, b] = visibleTracks(t, 10_000);
assert.deepEqual([a.id, a.state, a.quality, a.velocity, 10_000 - a.firstMs], [7, "confirmed", 0.87, [412, -95.5, 3.1], 1960]);
assert.deepEqual([b.id, b.state], [9, "tentative"]);

// Server state wins over the local coasting timer.
assert.equal(visibleTracks(t, 10_500)[0].state, "confirmed");

// A later batch without id 9 deletes it at once (full live set), and trails accumulate.
t = ingest(t, { tracks: [{ ...batch.tracks[0], state: "coasting", position: [45, -29, -60] }] }, 10_033);
assert.deepEqual(Object.keys(t), ["7"]);
assert.equal(t[7].state, "coasting");
assert.equal(t[7].trail.length, 2);

// Empty batch = no live tracks.
assert.deepEqual(ingest(t, { tracks: [] }, 10_066), {});

// Legacy single-marker payload: one track, state and velocity derived.
let legacy = {};
for (let i = 0; i < 5; i++) legacy = ingest(legacy, { id: 1, position: [i * 10, 0, 0], hits: i + 1 }, 1000 + i * 33);
const [l] = visibleTracks(legacy, 1000 + 4 * 33);
assert.equal(l.state, "confirmed");
assert.ok(Math.abs(l.velocity![0] - 303) < 1, `derived velocity ${l.velocity}`);
assert.equal(visibleTracks(legacy, 1000 + 4 * 33 + 300)[0].state, "coasting");
assert.equal(visibleTracks(legacy, 1000 + 4 * 33 + 2100).length, 0);

// `bodies` is a full batch too: a body absent from the newest pose is gone at once.
const body = (name: string) => ({ name, position: [0, 0, 0], rotation: [1, 0, 0, 0], points_mm: [], rms_mm: 0, marker_track_ids: [], visible: 3 });
let bodies = ingestBodies({}, { bodies: [body("wand"), body("hat")] }, 1000);
bodies = ingestBodies(bodies, { bodies: [body("hat")] }, 1033);
assert.deepEqual(Object.keys(bodies), ["hat"]);
assert.deepEqual(ingestBodies(bodies, { bodies: [] }, 1066), {});
// The object trace accumulates per pose and ages out after TRACE_MS.
let traced = ingestBodies({}, { bodies: [body("hat")] }, 0);
traced = ingestBodies(traced, { bodies: [body("hat")] }, 33);
assert.equal(traced.hat.trace.length, 2);
traced = ingestBodies(traced, { bodies: [body("hat")] }, 33 + 5001);
assert.equal(traced.hat.trace.length, 1, "points older than TRACE_MS are dropped");
assert.equal(ingestBodies(bodies, { id: 1 }, 1066), bodies, "payload without bodies keeps the last set");

console.log("tracks OK: contract batch, full-set deletion, body full-set, legacy fallback");
