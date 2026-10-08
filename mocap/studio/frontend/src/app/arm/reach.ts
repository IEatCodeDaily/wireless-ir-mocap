/* Client mirror of the server's reach check (arm.rs Workspace::allows: the
 * table floor, the base-rim no-go zone, IK inside the joint limits and the
 * parallelogram's J3 − J2 limit), so the page says "out of reach" before you press Go.
 * The server re-checks on its own; reach.check.ts keeps the two in agreement. */
type V3 = [number, number, number];
export type Ws = { floor_z_mm: number; no_go_r_mm: number; no_go_z_mm: number; joint_limits: [number, number][] };
const L1 = 135, L2 = 147, ELBOW_MAX = 59, ELBOW_MIN = -15; // arm.rs ELBOW_MAX_DEG / ELBOW_MIN_DEG
const MARGIN = 2; // deg inside every joint limit (arm.rs LIMIT_MARGIN_DEG)
export const TABLE_Z = -138; // robot frame, mm (arm.rs TABLE_Z_MM)

/* Joints for the tool at p (degrees), or null beyond the arm's length (arm.rs joints_for). */
export function joints(p: V3, tool: V3): V3 | null {
  const r2 = p[0] * p[0] + p[1] * p[1] - tool[1] * tool[1];
  if (r2 < 0) return null;
  const j1 = Math.atan2(p[1], p[0]) - Math.atan2(tool[1], Math.sqrt(r2));
  const wx = Math.sqrt(r2) - tool[0], wz = p[2] - tool[2], d = Math.hypot(wx, wz);
  const c = (L1 * L1 + d * d - L2 * L2) / (2 * L1 * d);
  if (c < -1 || c > 1) return null;
  const j2 = Math.atan2(wx, wz) - Math.acos(c);
  const ex = L1 * Math.sin(j2), ez = L1 * Math.cos(j2);
  return [(j1 * 180) / Math.PI, (j2 * 180) / Math.PI, (-Math.atan2(wz - ez, wx - ex) * 180) / Math.PI];
}

/* null = the tool may go to p; else why not (same words as the server). */
export function reachable(p: V3, ws: Ws, tool: V3 | null): string | null {
  if (p[2] < ws.floor_z_mm - 1e-9) return `${(p[2] - TABLE_Z).toFixed(0)} mm above the table is below the floor (${(ws.floor_z_mm - TABLE_Z).toFixed(0)} mm)`;
  if (Math.hypot(p[0], p[1]) <= ws.no_go_r_mm && p[2] < ws.no_go_z_mm - 1e-9) return "inside the base-rim no-go zone";
  if (!tool) return null;
  const j = joints(p, tool);
  if (!j) return "beyond the arm's length";
  const L = ws.joint_limits.map(([lo, hi]) => [lo + MARGIN, hi - MARGIN]);
  const bad = j.findIndex((a, k) => a < L[k][0] - 1e-9 || a > L[k][1] + 1e-9);
  if (bad >= 0) return `J${bad + 1} would be ${j[bad].toFixed(0)}° (limit ${L[bad][0]}…${L[bad][1]}°)`;
  const elbow = j[2] - j[1];
  return elbow > ELBOW_MAX + 1e-9 || elbow < ELBOW_MIN - 1e-9 ? `J3 − J2 would be ${elbow.toFixed(0)}° (parallelogram limit ${ELBOW_MIN}…${ELBOW_MAX}°)` : null;
}

/* p if allowed, else the allowed point nearest it on the line from `from` (arm.rs Workspace::nearest). */
export function nearest(p: V3, from: V3, ws: Ws, tool: V3 | null): V3 | null {
  if (!reachable(p, ws, tool)) return p;
  if (reachable(from, ws, tool)) return null;
  const at = (m: number): V3 => [from[0] + (p[0] - from[0]) * m, from[1] + (p[1] - from[1]) * m, from[2] + (p[2] - from[2]) * m];
  const len = Math.hypot(p[0] - from[0], p[1] - from[1], p[2] - from[2]);
  let ok = 0, bad = 1;
  while ((bad - ok) * len > 0.1) { const m = (ok + bad) / 2; if (reachable(at(m), ws, tool)) bad = m; else ok = m; }
  return at(ok);
}

/* The controller's tool offset from the wrist, read off its pose (arm.rs tool_offset). */
export function toolOffset(pose: { xyz: V3; joints: number[] } | null): V3 | null {
  if (!pose) return null;
  const [a, b, c] = pose.joints.map((d) => (d * Math.PI) / 180);
  const wx = L1 * Math.sin(b) + L2 * Math.cos(c), wz = L1 * Math.cos(b) - L2 * Math.sin(c);
  const [x, y, z] = pose.xyz;
  return [Math.cos(a) * x + Math.sin(a) * y - wx, -Math.sin(a) * x + Math.cos(a) * y, z - wz];
}
