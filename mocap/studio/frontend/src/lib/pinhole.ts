/* Pinhole camera math in the OpenCV convention the extrinsic solver emits:
 * x_cam = R·X_world + t (millimetres), pixel = K·x_cam / z. Mirrors
 * crates/mocap-io/src/tracking.rs project/backproject so the 3D view draws
 * exactly what the estimator triangulates. Centroids arrive undistorted
 * (on-node correction), so no distortion model here either. */
export type Mat3 = number[][];
export type Vec3 = [number, number, number];

const mul = (R: Mat3, v: Vec3): Vec3 => [0, 1, 2].map((i) => R[i][0] * v[0] + R[i][1] * v[1] + R[i][2] * v[2]) as Vec3;
const mulT = (R: Mat3, v: Vec3): Vec3 => [0, 1, 2].map((i) => R[0][i] * v[0] + R[1][i] * v[1] + R[2][i] * v[2]) as Vec3;

/** Optical centre in world coordinates: C = -Rᵀt. */
export const cameraCenter = (R: Mat3, t: number[]): Vec3 => mulT(R, [-t[0], -t[1], -t[2]]);

/** World point → pixel through K[R|t]; null when behind the camera. */
export function project(K: Mat3, R: Mat3, t: number[], X: Vec3): [number, number] | null {
  const c = mul(R, X);
  const z = c[2] + t[2];
  if (z <= 1e-6) return null;
  const x = (c[0] + t[0]) / z, y = (c[1] + t[1]) / z;
  return [K[0][0] * x + K[0][1] * y + K[0][2], K[1][1] * y + K[1][2]];
}

/** Pixel → world point at `depth` mm along the optical axis: Rᵀ(depth·K⁻¹[u,v,1] − t). */
export function backproject(K: Mat3, R: Mat3, t: number[], u: number, v: number, depth: number): Vec3 {
  const y = (v - K[1][2]) / K[1][1];
  const x = (u - K[0][2] - K[0][1] * y) / K[0][0];
  return mulT(R, [x * depth - t[0], y * depth - t[1], depth - t[2]]);
}

/** Vertical field of view in degrees for an image `height` px tall. */
export const fovY = (K: Mat3, height: number) => (2 * Math.atan(height / (2 * K[1][1])) * 180) / Math.PI;

/** K for the same sensor at another resolution (packets may not match the calibration size). */
export const scaleK = (K: Mat3, s: number): Mat3 => s === 1 ? K : [[K[0][0] * s, K[0][1] * s, K[0][2] * s], [0, K[1][1] * s, K[1][2] * s], [0, 0, 1]];

/** Pose for a GL camera looking through this one: forward = Rᵀẑ, up = −Rᵀŷ (image y points down).
 * ponytail: assumes the principal point is centred (GL has no cx/cy); off-centre cx/cy shift the view by (cx − w/2) px. */
export const throughCamera = (K: Mat3, R: Mat3, t: number[], height: number) => ({
  position: cameraCenter(R, t),
  forward: [R[2][0], R[2][1], R[2][2]] as Vec3,
  up: [-R[1][0], -R[1][1], -R[1][2]] as Vec3,
  fov: fovY(K, height),
});
