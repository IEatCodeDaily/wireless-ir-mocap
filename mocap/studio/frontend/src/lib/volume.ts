/* Capture volume + expected triangulation accuracy over a voxel grid.
 * World is Z-up millimetres, floor z = 0 (same frame as pinhole.ts). For each
 * voxel: which cameras see it (in frame with the detector's 4 px edge margin,
 * in front, within range), and the linearised triangulation covariance
 * (Σ J_cᵀJ_c / σ_px²)⁻¹. sigma_mm = sqrt(largest eigenvalue) = 1σ error along
 * the WORST axis (usually depth), not an average. */
import { cameraCenter, project, type Mat3, type Vec3 } from "./pinhole.ts";

export type VolumeCamera = { K: Mat3 | null; R: Mat3; t: number[]; width: number; height: number };
export type VolumeVoxel = { x: number; y: number; z: number; cams: number; sigma_mm: number };
export type VolumeOptions = { step?: number; sigmaPx?: number; maxRange?: number; margin?: number; maxVoxels?: number };

/** Eigenvalues of a symmetric 3x3 (trigonometric closed form); returns the largest. */
function maxEig(a: number[]): number {
  const [a00, a01, a02, a11, a12, a22] = a;
  const p1 = a01 * a01 + a02 * a02 + a12 * a12;
  const q = (a00 + a11 + a22) / 3;
  if (p1 < 1e-18 * (q * q + 1e-30)) return Math.max(a00, a11, a22);
  const b00 = a00 - q, b11 = a11 - q, b22 = a22 - q;
  const p = Math.sqrt((b00 * b00 + b11 * b11 + b22 * b22 + 2 * p1) / 6);
  const det = b00 * (b11 * b22 - a12 * a12) - a01 * (a01 * b22 - a12 * a02) + a02 * (a01 * a12 - b11 * a02);
  const r = Math.max(-1, Math.min(1, det / (2 * p * p * p)));
  return q + 2 * p * Math.cos(Math.acos(r) / 3);
}

/** Visibility count + worst-axis 1σ (mm) at X; sigma_mm = Infinity when < 2 cams or ill-conditioned. */
export function voxelAccuracy(cams: VolumeCamera[], X: Vec3, opts: VolumeOptions = {}): { cams: number; sigma_mm: number } {
  const { sigmaPx = 0.3, maxRange = 6000, margin = 4 } = opts;
  // Information matrix H (symmetric, upper triangle: 00 01 02 11 12 22), in px⁻²·mm⁻² before /σ².
  const H = [0, 0, 0, 0, 0, 0];
  let n = 0;
  for (const c of cams) {
    if (!c.K) continue;
    const px = project(c.K, c.R, c.t, X);
    if (!px || px[0] < margin || px[0] > c.width - margin || px[1] < margin || px[1] > c.height - margin) continue;
    const { R, t, K } = c;
    const xc = [0, 1, 2].map((i) => R[i][0] * X[0] + R[i][1] * X[1] + R[i][2] * X[2] + t[i]);
    if (Math.hypot(xc[0], xc[1], xc[2]) > maxRange) continue;
    const z = xc[2], fx = K[0][0], s = K[0][1], fy = K[1][1];
    // d(u,v)/d(x_cam) for u = (fx·x + s·y)/z + cx, v = fy·y/z + cy; then chain through R.
    const du = [fx / z, s / z, -(fx * xc[0] + s * xc[1]) / (z * z)];
    const dv = [0, fy / z, -fy * xc[1] / (z * z)];
    const ju = [0, 1, 2].map((j) => du[0] * R[0][j] + du[1] * R[1][j] + du[2] * R[2][j]);
    const jv = [0, 1, 2].map((j) => dv[0] * R[0][j] + dv[1] * R[1][j] + dv[2] * R[2][j]);
    let k = 0;
    for (let i = 0; i < 3; i++) for (let j = i; j < 3; j++) H[k++] += ju[i] * ju[j] + jv[i] * jv[j];
    n++;
  }
  if (n < 2) return { cams: n, sigma_mm: Infinity };
  const [h00, h01, h02, h11, h12, h22] = H;
  const c00 = h11 * h22 - h12 * h12, c01 = h02 * h12 - h01 * h22, c02 = h01 * h12 - h02 * h11;
  const det = h00 * c00 + h01 * c01 + h02 * c02;
  // Relative conditioning guard: two near-parallel rays leave H rank-2.
  const scale = Math.max(h00, h11, h22);
  if (!(det > 1e-9 * scale * scale * scale)) return { cams: n, sigma_mm: Infinity };
  const cov = [c00, c01, c02, h00 * h22 - h02 * h02, h01 * h02 - h00 * h12, h00 * h11 - h01 * h01].map((v) => (v / det) * sigmaPx * sigmaPx);
  return { cams: n, sigma_mm: Math.sqrt(maxEig(cov)) };
}

/** Grid extent: where any camera's view can reach, not just around the camera
 * centres. Cameras look inward and down, so coverage extends well past them;
 * the old "centres + 500 mm" box cut the volume flat on that side (measured on
 * the 4-cam rig: 1,329 of 3,358 >=2-cam voxels lay outside it). xy = camera
 * centres plus each frame corner's ray hitting the floor (or maxRange, if it
 * points up); z = floor to top camera + 200 mm. */
function bounds(cams: VolumeCamera[], maxRange = 6000) {
  const pts: number[][] = [];
  for (const c of cams) {
    const C = cameraCenter(c.R, c.t);
    pts.push(C);
    if (!c.K) continue;
    const [[fx, s, cx], [, fy, cy]] = c.K;
    for (const [u, v] of [[0, 0], [c.width, 0], [c.width, c.height], [0, c.height]]) {
      const yc = (v - cy) / fy, xc = (u - cx - s * yc) / fx; // camera-frame ray (x, y, 1)
      const d = [0, 1, 2].map((i) => c.R[0][i] * xc + c.R[1][i] * yc + c.R[2][i]); // world = Rᵀ·ray
      const len = Math.hypot(d[0], d[1], d[2]);
      const k = d[2] < -1e-6 ? Math.min(-C[2] / d[2], maxRange / len) : maxRange / len;
      pts.push([C[0] + k * d[0], C[1] + k * d[1]]);
    }
  }
  const lo = [0, 1].map((i) => Math.min(...pts.map((p) => p[i])));
  const hi = [0, 1].map((i) => Math.max(...pts.map((p) => p[i])));
  return { lo, hi, top: Math.max(...cams.map((c) => cameraCenter(c.R, c.t)[2])) + 200 };
}

/** Voxels seen by ≥ 2 cameras over the camera bounding box (+500 mm in xy, floor to top camera + 200 mm). */
export function computeVolume(cams: VolumeCamera[], opts: VolumeOptions = {}): { step: number; voxels: VolumeVoxel[] } {
  const withK = cams.filter((c) => c.K);
  if (withK.length < 2) return { step: opts.step ?? 150, voxels: [] };
  const { lo, hi, top } = bounds(withK, opts.maxRange);
  const span = [hi[0] - lo[0], hi[1] - lo[1], Math.max(top, 1)];
  // Grow the step until the grid fits the voxel budget.
  let step = opts.step ?? 150;
  const maxVoxels = opts.maxVoxels ?? 20000;
  while (span.reduce((acc, s) => acc * (Math.floor(s / step) + 1), 1) > maxVoxels) step *= 1.25;
  const voxels: VolumeVoxel[] = [];
  for (let x = lo[0] + step / 2; x < hi[0]; x += step)
    for (let y = lo[1] + step / 2; y < hi[1]; y += step)
      for (let z = step / 2; z < span[2]; z += step) {
        const a = voxelAccuracy(withK, [x, y, z], opts);
        if (a.cams >= 2 && Number.isFinite(a.sigma_mm)) voxels.push({ x, y, z, ...a });
      }
  return { step, voxels };
}

/** Summary line numbers: volume in m³, median worst-axis σ, fraction seen by 3+ cameras. */
export function volumeStats({ step, voxels }: { step: number; voxels: VolumeVoxel[] }) {
  const sorted = voxels.map((v) => v.sigma_mm).sort((a, b) => a - b);
  return {
    m3: (voxels.length * step ** 3) / 1e9,
    median: sorted.length ? sorted[sorted.length >> 1] : NaN,
    three: voxels.length ? voxels.filter((v) => v.cams >= 3).length / voxels.length : 0,
  };
}

/** "Tracking is good here": the largest axis-aligned box in which EVERY voxel
 * has >= minCams and sigma <= maxSigma (a bounding box of that set is mostly
 * padding: 39% of it failed on the 4-cam rig). For each z range, AND the layers
 * and take the largest rectangle (histogram stack); keep the biggest volume.
 * Corners in mm; null if nothing qualifies. */
export function goodBox(voxels: VolumeVoxel[], step: number, minCams = 3, maxSigma = 1): { min: Vec3; max: Vec3; count: number } | null {
  const good = voxels.filter((v) => v.cams >= minCams && v.sigma_mm <= maxSigma);
  if (good.length < 8) return null;
  const o = (["x", "y", "z"] as const).map((k) => Math.min(...good.map((v) => v[k])));
  const ix = (v: VolumeVoxel) => (["x", "y", "z"] as const).map((k, i) => Math.round((v[k] - o[i]) / step));
  const idx = good.map(ix);
  const [nx, ny, nz] = [0, 1, 2].map((a) => Math.max(...idx.map((p) => p[a])) + 1);
  const layers = Array.from({ length: nz }, () => new Uint8Array(nx * ny));
  for (const [i, j, k] of idx) layers[k][j * nx + i] = 1;
  let best = { vol: 0, box: [0, 0, 0, 0, 0, 0] };
  for (let z0 = 0; z0 < nz; z0++) {
    const m = layers[z0].slice();
    for (let z1 = z0; z1 < nz; z1++) {
      if (z1 > z0) for (let c = 0; c < m.length; c++) m[c] &= layers[z1][c];
      const h = new Array(nx).fill(0);
      for (let j = 0; j < ny; j++) {
        for (let i = 0; i < nx; i++) h[i] = m[j * nx + i] ? h[i] + 1 : 0;
        const st: number[] = [];
        for (let i = 0; i <= nx; i++) {
          const hi = i < nx ? h[i] : 0;
          while (st.length && h[st[st.length - 1]] >= hi) {
            const top = st.pop()!, left = st.length ? st[st.length - 1] + 1 : 0;
            const vol = h[top] * (i - left) * (z1 - z0 + 1);
            if (vol > best.vol) best = { vol, box: [left, j - h[top] + 1, z0, i - 1, j, z1] };
          }
          st.push(i);
        }
      }
    }
  }
  if (best.vol < 8) return null;
  const b = best.box;
  const min = [0, 1, 2].map((a) => o[a] + b[a] * step - step / 2) as Vec3;
  const max = [0, 1, 2].map((a) => o[a] + b[a + 3] * step + step / 2) as Vec3;
  return { min: [min[0], min[1], Math.max(0, min[2])], max, count: best.vol };
}

export type VolumeSlice = { x0: number; y0: number; step: number; nx: number; ny: number; z: number; cams: Uint8Array; sigma: Float32Array };

/** One horizontal slice at height z on a fine xy grid (cells row-major, y rows, x columns; cell centre
 * x0 + (i + ½)·step). sigma = Infinity where < 2 cams. ponytail: ≤ 100² cells, finer only if the view needs it. */
export function volumeSlice(cams: VolumeCamera[], z: number, opts: VolumeOptions = {}): VolumeSlice | null {
  const withK = cams.filter((c) => c.K);
  if (withK.length < 2) return null;
  const { lo, hi } = bounds(withK, opts.maxRange);
  const step = Math.max(opts.step ?? 25, Math.max(hi[0] - lo[0], hi[1] - lo[1]) / 100);
  const nx = Math.ceil((hi[0] - lo[0]) / step), ny = Math.ceil((hi[1] - lo[1]) / step);
  const out = { x0: lo[0], y0: lo[1], step, nx, ny, z, cams: new Uint8Array(nx * ny), sigma: new Float32Array(nx * ny) };
  for (let j = 0; j < ny; j++)
    for (let i = 0; i < nx; i++) {
      const a = voxelAccuracy(withK, [lo[0] + (i + 0.5) * step, lo[1] + (j + 0.5) * step, z], opts);
      out.cams[j * nx + i] = a.cams;
      out.sigma[j * nx + i] = a.cams >= 2 ? a.sigma_mm : Infinity;
    }
  return out;
}

/** Height (mm) of the voxel layer holding the most voxels; NaN when empty. */
/** Height layer with the most 3+-camera voxels (where tracking is solid). The
 *  floor layer usually has the most >=2-cam voxels but says little. Falls back to
 *  all voxels when no layer has 3 cameras. */
export function densestZ(voxels: VolumeVoxel[]): number {
  const strong = voxels.filter((v) => v.cams >= 3);
  const pool = strong.length ? strong : voxels;
  const count = new Map<number, number>();
  for (const v of pool) count.set(v.z, (count.get(v.z) ?? 0) + 1);
  let best = NaN, n = 0;
  for (const [z, c] of count) if (c > n) { best = z; n = c; }
  return best;
}

/* Sequential viridis-like ramp (5 hand-picked stops) on log σ, clamped to 0.1 .. 5 mm. */
export const SIGMA_MIN = 0.1, SIGMA_MAX = 5;
export const RAMP = ["#440154", "#3b528b", "#21918c", "#5ec962", "#fde725"];
/** σ (mm) -> position 0..1 on the ramp (log scale, clamped). */
export function sigmaT(mm: number): number {
  return Math.min(1, Math.max(0, Math.log(mm / SIGMA_MIN) / Math.log(SIGMA_MAX / SIGMA_MIN)));
}
/** σ (mm) -> [r, g, b] in 0..1. Reversed so good (small σ) is bright yellow and bad fades to purple on the dark UI. */
export function sigmaRgb(mm: number): [number, number, number] {
  const t = (1 - sigmaT(mm)) * (RAMP.length - 1), i = Math.min(RAMP.length - 2, Math.floor(t)), f = t - i;
  const hex = (h: string, k: number) => parseInt(h.slice(1 + 2 * k, 3 + 2 * k), 16) / 255;
  return [0, 1, 2].map((k) => hex(RAMP[i], k) * (1 - f) + hex(RAMP[i + 1], k) * f) as [number, number, number];
}
