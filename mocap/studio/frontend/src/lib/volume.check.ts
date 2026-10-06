/* Capture-volume self-check (run by `pnpm lint`):
 *   node --experimental-strip-types --no-warnings src/lib/volume.check.ts */
import assert from "node:assert/strict";

import type { Mat3, Vec3 } from "./pinhole.ts";
import { computeVolume, densestZ, goodBox, sigmaRgb, sigmaT, volumeSlice, volumeStats, voxelAccuracy, type VolumeCamera } from "./volume.ts";

const K: Mat3 = [[559.95, 0, 320], [0, 558.95, 240], [0, 0, 1]]; // node-0 VGA-like

/** OpenCV camera at C looking at `at` (world Z-up): rows = right, down, forward; t = −R·C. */
function lookAt(C: Vec3, at: Vec3): VolumeCamera {
  const norm = (v: number[]) => { const l = Math.hypot(...v); return v.map((x) => x / l); };
  const cross = (a: number[], b: number[]) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const f = norm(at.map((v, i) => v - C[i]));
  const r = norm(cross(f, [0, 0, 1]));
  const d = cross(f, r);
  const R = [r, d, f];
  return { K, R, t: R.map((row) => -(row[0] * C[0] + row[1] * C[1] + row[2] * C[2])), width: 640, height: 480 };
}

const P: Vec3 = [0, 0, 1000];
const a = lookAt([2000, 0, 1000], P), b = lookAt([0, 2000, 1000], P); // 90° apart, 2 m out

// (a) Two orthogonal cameras see P; σ is sub-mm..few-mm and exactly linear in σ_px.
const two = voxelAccuracy([a, b], P, { sigmaPx: 0.3 });
assert.equal(two.cams, 2);
assert.ok(two.sigma_mm > 0.1 && two.sigma_mm < 5, `sigma ${two.sigma_mm}`);
const half = voxelAccuracy([a, b], P, { sigmaPx: 0.15 });
assert.ok(Math.abs(half.sigma_mm - two.sigma_mm / 2) < 1e-9, `halving: ${half.sigma_mm} vs ${two.sigma_mm / 2}`);
// Analytic: each camera constrains its 2 lateral axes with σ = σ_px·z/f; orthogonal pair -> the shared
// axis (Z) is seen by both (σ/√2), X and Y by one each (σ). Worst axis = σ_px·2000/f.
assert.ok(Math.abs(two.sigma_mm - 0.3 * 2000 / 559.95) < 1e-3, `analytic ${two.sigma_mm}`);

// (b) A point behind a camera is not seen by it; one camera alone gives no volume.
assert.equal(voxelAccuracy([a], [3000, 0, 1000]).cams, 0);
assert.equal(voxelAccuracy([a, b], [3000, 0, 1000]).cams, 0); // behind a, outside b's 46° fov
assert.equal(voxelAccuracy([a, b], P, { maxRange: 1500 }).cams, 0);

// (c) Adding cameras never worsens σ.
const c = lookAt([-2000, 0, 1500], P), d = lookAt([0, -2000, 2000], P);
const three = voxelAccuracy([a, b, c], P), four = voxelAccuracy([a, b, c, d], P);
assert.equal(three.cams, 3); assert.equal(four.cams, 4);
assert.ok(three.sigma_mm <= two.sigma_mm && four.sigma_mm <= three.sigma_mm, `${two.sigma_mm} ${three.sigma_mm} ${four.sigma_mm}`);

// Collinear rays (cameras on the same line through P) are ill-conditioned -> unusable.
assert.equal(voxelAccuracy([a, lookAt([4000, 0, 1000], P)], P).sigma_mm, Infinity);

// Perf: 4 ceiling-corner cameras, default 150 mm grid.
const rig = [[-2000, -2000], [2000, -2000], [2000, 2000], [-2000, 2000]].map(([x, y]) => lookAt([x, y, 2500], [0, 0, 800]));
// Best of 3: a single cold wall-clock sample flakes on shared CI runners (204 ms seen).
let ms = Infinity, vol = computeVolume(rig);
for (let i = 0; i < 3; i++) {
  const t0 = performance.now();
  vol = computeVolume(rig);
  ms = Math.min(ms, performance.now() - t0);
}
const s = volumeStats(vol);
assert.ok(vol.voxels.length > 0 && vol.voxels.every((v) => v.cams >= 2 && v.z > 0));
assert.ok(ms < 200, `computeVolume took ${ms.toFixed(0)} ms`);

// Slice: agrees with voxelAccuracy at a cell centre, fast, and densestZ lands on a real voxel layer.
const t1 = performance.now();
const sl = volumeSlice(rig, 800)!;
const sliceMs = performance.now() - t1;
const ci = sl.nx >> 1, cj = sl.ny >> 1, at = voxelAccuracy(rig, [sl.x0 + (ci + 0.5) * sl.step, sl.y0 + (cj + 0.5) * sl.step, 800]);
assert.equal(sl.cams[cj * sl.nx + ci], at.cams); assert.equal(sl.sigma[cj * sl.nx + ci], Math.fround(at.sigma_mm));
assert.ok(sliceMs < 150, `volumeSlice took ${sliceMs.toFixed(0)} ms`);
assert.ok(vol.voxels.some((v) => v.z === densestZ(vol.voxels)) && Number.isNaN(densestZ([])));
// 3+-cam layer wins over a larger 2-cam floor layer.
assert.equal(densestZ([
  { x: 0, y: 0, z: 0, cams: 2, sigma_mm: 1 }, { x: 1, y: 0, z: 0, cams: 2, sigma_mm: 1 },
  { x: 0, y: 0, z: 500, cams: 3, sigma_mm: 1 },
]), 500);
// Ramp: clamped log scale, endpoints are the ramp ends (good = yellow #fde725).
assert.equal(sigmaT(0.01), 0); assert.equal(sigmaT(99), 1); assert.ok(Math.abs(sigmaT(Math.sqrt(0.5)) - 0.5) < 1e-12);
assert.deepEqual(sigmaRgb(0.1).map((v) => Math.round(v * 255)), [0xfd, 0xe7, 0x25]);

// Bounds reach where the cameras LOOK, not just around them: a pair of cameras
// on one side looking across must still see the far side. The old centres+500
// box cut this volume flat at x = 500.
const across = [lookAt([0, -800, 2000], [2500, 0, 800]), lookAt([0, 800, 2000], [2500, 0, 800])];
const reach = computeVolume(across);
assert.ok(reach.voxels.some((v) => v.x > 1500), `volume cut at the camera box: max x ${Math.max(...reach.voxels.map((v) => v.x))}`);
// Good-tracking box: inside the 3+-cam, <=1 mm region of the ceiling rig, and absent when nothing qualifies.
const box = goodBox(vol.voxels, vol.step)!;
assert.ok(box && box.min.every((v, i) => v < box.max[i]) && box.min[2] >= 0, "good box");
console.log("good box", box.min.map(Math.round), box.max.map(Math.round), "voxels", box.count);
assert.ok(box.count >= 8, "good box is not a sliver");
assert.equal(goodBox(vol.voxels, vol.step, 5), null);
// Every voxel inside the box must qualify (not a bounding box of an irregular set).
for (const v of vol.voxels) {
  const inside = [v.x, v.y, v.z].every((p, i) => p > box.min[i] && p < box.max[i]);
  assert.ok(!inside || (v.cams >= 3 && v.sigma_mm <= 1), `good box contains a bad voxel at ${v.x},${v.y},${v.z}`);
}

console.log(`volume OK: 2 cams @2 m 90° σ=${two.sigma_mm.toFixed(3)} mm (σpx 0.3) -> ${half.sigma_mm.toFixed(3)} (0.15); 3 cams ${three.sigma_mm.toFixed(3)}, 4 cams ${four.sigma_mm.toFixed(3)}`);
console.log(`volume perf: 4 cams, step ${vol.step.toFixed(0)} mm, ${vol.voxels.length} voxels in volume, ${ms.toFixed(1)} ms; ${s.m3.toFixed(1)} m³, median ${s.median.toFixed(2)} mm, 3+ cams ${(s.three * 100).toFixed(0)}%`);
console.log(`volume slice: ${sl.nx}×${sl.ny} cells @ ${sl.step.toFixed(0)} mm in ${sliceMs.toFixed(1)} ms`);
console.log("PASS volume.check");
