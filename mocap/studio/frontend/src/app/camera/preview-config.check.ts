/* Checks on the synchronized-preview config rules.
 *
 * Plain Node, no test framework - the frontend has no runner and adding one
 * for a handful of assertions is not worth it.
 *
 *   node --experimental-strip-types src/app/camera/preview-config.check.ts
 *
 * Each case encodes a fault that reached the fleet and looked like broken
 * hardware:
 *   - synchronized preview forced every resolution to QVGA, so synchronized
 *     VGA/HD were unreachable from the UI though the firmware supports them.
 *   - a fixed 256-row exposure is ~5 ms at QVGA; in a dim room these sensors
 *     clip to black, which presented as two dead cameras.
 *   - four nodes at HD/15 demand 1.62 MB/s against a 1 MB/s budget, so the
 *     link sheds frames from arbitrary nodes.
 */
import assert from "node:assert/strict";

import {
  normalizePreviewConfig,
  previewMaxFps,
  type PreviewConfig,
} from "./preview-config.ts";

const base: PreviewConfig = {
  transport: "udp",
  timing: "unsynchronized",
  color: "color",
  resolution: "qvga",
  fpsCap: 0,
  jpegQuality: 20,
  exposureLines: -1,
  gain: -1,
  whiteBalance: "auto",
  brightness: 0,
  contrast: 0,
  saturation: 0,
  sharpness: 0,
};

// Synchronized preview must honour the chosen resolution.
for (const resolution of ["vga", "hd"] as const) {
  const out = normalizePreviewConfig({ ...base, timing: "synchronized", resolution });
  assert.equal(out.resolution, resolution,
    `synchronized preview must keep ${resolution}, not force QVGA`);
}

// Colour stays forced: the synchronized path transports JPEG.
assert.equal(
  normalizePreviewConfig({ ...base, timing: "synchronized", color: "gray" }).color,
  "color");

// Exposure is in rows and the OV5640 requires exposure < VTS, which differs
// per envelope. It must also be bright enough to see a dim room.
for (const [resolution, vts] of Object.entries({ qvga: 500, vga: 984, hd: 744 })) {
  const out = normalizePreviewConfig({
    ...base,
    timing: "synchronized",
    resolution: resolution as PreviewConfig["resolution"],
  });
  assert.ok(out.exposureLines < vts,
    `${resolution}: exposure ${out.exposureLines} must stay under VTS ${vts}`);
  assert.ok(out.exposureLines > vts * 0.5,
    `${resolution}: exposure ${out.exposureLines} is too dark (old default was 256)`);
}

// An explicit user exposure is never overwritten.
assert.equal(
  normalizePreviewConfig({
    ...base, timing: "synchronized", resolution: "vga", exposureLines: 120,
  }).exposureLines, 120);

// The fps ceiling must keep four nodes inside the 1 MB/s UDP budget.
const hd = previewMaxFps({ ...base, timing: "synchronized", resolution: "hd" });
const vga = previewMaxFps({ ...base, timing: "synchronized", resolution: "vga" });
const qvga = previewMaxFps({ ...base, timing: "synchronized", resolution: "qvga" });
assert.ok(hd * 27000 * 4 <= 1_000_000, `HD cap ${hd} exceeds the UDP budget`);
assert.ok(vga * 9000 * 4 <= 1_000_000, `VGA cap ${vga} exceeds the UDP budget`);
assert.ok(hd <= vga && vga <= qvga, "a bigger frame must never allow a higher rate");
assert.ok(vga >= 15, `VGA must still reach the measured 15 fps, got ${vga}`);

// An over-budget request is pulled down to the cap.
const capped = normalizePreviewConfig({
  ...base, timing: "synchronized", resolution: "hd", fpsCap: 60,
});
assert.ok(capped.fpsCap <= previewMaxFps(capped));

console.log(`PASS: synchronized preview rules (qvga<=${qvga} vga<=${vga} hd<=${hd} fps)`);
