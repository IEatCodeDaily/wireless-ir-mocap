/* Blueprint selection is the one branch that can 404 the viewer: `source`
 * comes from a filename and is not a closed set. Plain Node, no framework.
 *
 *   npx tsx src/app/recordings/blueprint-select.check.ts
 */
import { strict as assert } from "node:assert";

import { blueprintFor } from "./blueprint-select";

// The four that actually exist on disk map to themselves.
for (const known of ["preview", "intrinsic", "extrinsic", "tracking"]) {
  assert.equal(blueprintFor(known), known, `${known} must map to itself`);
}

// A labelled recording (preview-slotfix-1789916725) keeps the preview layout
// instead of requesting a blueprint that was never generated.
assert.equal(blueprintFor("preview-slotfix"), "preview");
assert.equal(blueprintFor("tracking-run7"), "tracking");

// Anything unrecognised must still resolve to a file that exists.
assert.equal(blueprintFor("calibration"), "preview");
assert.equal(blueprintFor(""), "preview");

console.log("blueprint-select: ok");
