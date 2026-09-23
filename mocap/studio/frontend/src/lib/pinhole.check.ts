/* Pinhole self-check (run by `pnpm lint`):
 *   node --experimental-strip-types src/lib/pinhole.check.ts
 * A known 3D point projected through K[R|t] must land on the pixel the tile
 * draws, and back-projecting that pixel must return the point. */
import assert from "node:assert/strict";

import { backproject, cameraCenter, fovY, project, scaleK, type Vec3 } from "./pinhole.ts";

const close = (a: number[], b: number[], eps: number, what: string) =>
  a.forEach((v, i) => assert.ok(Math.abs(v - b[i]) < eps, `${what}: ${a} vs ${b}`));

// Saved node-0 VGA intrinsics and the node-0 extrinsic pose from the rig.
const K = [[559.9547, 0, 305.72], [0, 558.9494, 249.667], [0, 0, 1]];
const a = 0.3; // 0.3 rad about X, so R is not the identity
const R = [[1, 0, 0], [0, Math.cos(a), -Math.sin(a)], [0, Math.sin(a), Math.cos(a)]];
const t = [-46.175, 101.318, 942.758];

// Hand-computed reference: x_cam = R·X + t, pixel = K·x_cam / z.
const X: Vec3 = [40, -25, 60];
const cam = [X[0] + t[0], Math.cos(a) * X[1] - Math.sin(a) * X[2] + t[1], Math.sin(a) * X[1] + Math.cos(a) * X[2] + t[2]];
const expected = [K[0][0] * cam[0] / cam[2] + K[0][2], K[1][1] * cam[1] / cam[2] + K[1][2]];
const pixel = project(K, R, t, X)!;
close(pixel, expected, 1e-9, "project");

// Round trip at the point's own depth recovers the point.
close(backproject(K, R, t, pixel[0], pixel[1], cam[2]), X, 1e-6, "backproject");

// The ray from the optical centre through the pixel passes through X.
const C = cameraCenter(R, t);
const far = backproject(K, R, t, pixel[0], pixel[1], 3000);
const s = (X[2] - C[2]) / (far[2] - C[2]);
close([C[0] + s * (far[0] - C[0]), C[1] + s * (far[1] - C[1])], [X[0], X[1]], 1e-6, "ray");

// The centre projects nowhere; a point behind the camera is rejected.
assert.equal(project(K, R, t, backproject(K, R, t, 320, 240, -100)), null);

// fov_y = 2·atan(h / 2fy); a 480 px sensor with fy 559 is ~46.5°.
close([fovY(K, 480)], [46.47], 0.01, "fovY");

// A QVGA packet against VGA intrinsics: half K, half pixel.
close(project(scaleK(K, 0.5), R, t, X)!, [pixel[0] / 2, pixel[1] / 2], 1e-9, "scaleK");

console.log(`pinhole OK: X=${X} -> (${pixel.map((v) => v.toFixed(3)).join(", ")}) px, round trip < 1e-6 mm`);
