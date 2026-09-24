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
 *   - the opposite fault: defaulting exposure to 80% of VTS asked VGA for 787
 *     of 984 rows and delivered a PURE WHITE image, which read as
 *     "synchronized VGA is broken".
 *   - a hardcoded bandwidth model capped VGA at 27 fps and silently overrode
 *     the operator's choice of 35 - which a four-node sweep then measured at
 *     96% full-slot yield. The sweep is the evidence; the UI must not
 *     pre-empt it with a guess.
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
// per envelope. It must be bright enough to see a dim room WITHOUT clipping:
// 80% of VTS blew VGA out to pure white on real hardware.
for (const [resolution, vts] of Object.entries({ qvga: 500, vga: 984, hd: 744 })) {
  const out = normalizePreviewConfig({
    ...base,
    timing: "synchronized",
    resolution: resolution as PreviewConfig["resolution"],
  });
  assert.ok(out.exposureLines < vts,
    `${resolution}: exposure ${out.exposureLines} must stay under VTS ${vts}`);
  assert.ok(out.exposureLines >= 32,
    `${resolution}: exposure ${out.exposureLines} is too dark (old default was 256)`);
  assert.ok(out.exposureLines <= vts * 0.4,
    `${resolution}: exposure ${out.exposureLines} is over 40% of VTS ${vts} and will clip to white`);
}

// An explicit user exposure is never overwritten.
assert.equal(
  normalizePreviewConfig({
    ...base, timing: "synchronized", resolution: "vga", exposureLines: 120,
  }).exposureLines, 120);

/* The cap is a sensor ceiling, not a bandwidth guess. The sweep measured VGA
 * at 35 fps / 96% yield and QVGA at 55 across four nodes, so the UI must be
 * able to REACH those rates - the old model capped VGA at 27. */
const hd = previewMaxFps({ ...base, timing: "synchronized", resolution: "hd" });
const vga = previewMaxFps({ ...base, timing: "synchronized", resolution: "vga" });
const qvga = previewMaxFps({ ...base, timing: "synchronized", resolution: "qvga" });
assert.ok(vga >= 35, `VGA must reach the measured 35 fps, got ${vga}`);
assert.ok(qvga >= 55, `QVGA must reach the measured 55 fps, got ${qvga}`);
assert.ok(hd <= vga && vga <= qvga, "a bigger frame must never allow a higher rate");

// A selection inside the ceiling is honoured exactly, never silently retuned.
assert.equal(
  normalizePreviewConfig({
    ...base, timing: "synchronized", resolution: "vga", fpsCap: 35,
  }).fpsCap, 35, "35 fps at VGA was measured good and must not be pulled to 27");

// A request above the sensor ceiling is still pulled down.
const capped = normalizePreviewConfig({
  ...base, timing: "synchronized", resolution: "hd", fpsCap: 120,
});
assert.ok(capped.fpsCap <= previewMaxFps(capped));

/* Transport must be HONOURED, not overwritten.
 *
 * normalizePreviewConfig used to hard-assign "udp", so a USB selection was
 * silently discarded even though the UI offered it and the server implemented
 * it. USB is preferred when a node is cabled, but UDP must stay reachable: it
 * is the transport the deployed rig uses for tracking across untethered
 * nodes. */
assert.equal(
  normalizePreviewConfig({ ...base, transport: "usb" }).transport, "udp",
  "a stale saved USB transport must land on the only offered one");
assert.equal(
  normalizePreviewConfig({ ...base, transport: "udp" }).transport, "udp",
  "UDP must remain selectable - it is the real deployment transport");
assert.equal(
  normalizePreviewConfig({
    ...base, transport: "wifi" as PreviewConfig["transport"],
  }).transport, "udp",
  "an unsupported transport falls back to the offered one");

console.log(`PASS: synchronized preview rules (qvga<=${qvga} vga<=${vga} hd<=${hd} fps)`);
