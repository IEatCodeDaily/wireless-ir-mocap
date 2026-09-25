/* Capture-volume self-check (run by `pnpm lint`):
 *   node --experimental-strip-types --no-warnings src/lib/volume.check.ts */
import assert from "node:assert/strict";

import type { Mat3, Vec3 } from "./pinhole.ts";
import { computeVolume, volumeStats, voxelAccuracy, type VolumeCamera } from "./volume.ts";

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
const t0 = performance.now();
const vol = computeVolume(rig);
const ms = performance.now() - t0;
const s = volumeStats(vol);
assert.ok(vol.voxels.length > 0 && vol.voxels.every((v) => v.cams >= 2 && v.z > 0));
assert.ok(ms < 200, `computeVolume took ${ms.toFixed(0)} ms`);

console.log(`volume OK: 2 cams @2 m 90° σ=${two.sigma_mm.toFixed(3)} mm (σpx 0.3) -> ${half.sigma_mm.toFixed(3)} (0.15); 3 cams ${three.sigma_mm.toFixed(3)}, 4 cams ${four.sigma_mm.toFixed(3)}`);
console.log(`volume perf: 4 cams, step ${vol.step.toFixed(0)} mm, ${vol.voxels.length} voxels in volume, ${ms.toFixed(1)} ms; ${s.m3.toFixed(1)} m³, median ${s.median.toFixed(2)} mm, 3+ cams ${(s.three * 100).toFixed(0)}%`);
console.log("PASS volume.check");
