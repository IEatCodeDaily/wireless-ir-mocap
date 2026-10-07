/* Client mirror of the server's reach check (arm.rs: workspace clamp + IK
 * inside the joint limits), so the Move form says "out of reach" before you
 * press Go. The server re-checks and refuses on its own; reach.check.ts
 * keeps the two in agreement. */
type V3 = [number, number, number];
type Ws = { r_min_mm: number; r_max_mm: number; z_min_mm: number; z_max_mm: number; yaw_max_deg: number; no_go_r_mm: number; no_go_z_mm: number };
const L1 = 135, L2 = 147, LIMITS = [[-90, 90], [0, 85], [-10, 95]];

export function reachable(p: V3, ws: Ws, tool: V3 | null): string | null {
  const r = Math.hypot(p[0], p[1]), yaw = (Math.atan2(p[1], p[0]) * 180) / Math.PI;
  if (r < ws.r_min_mm - 0.5 || r > ws.r_max_mm + 0.5) return `radius ${r.toFixed(0)} mm is outside ${ws.r_min_mm}–${ws.r_max_mm}`;
  if (p[2] < ws.z_min_mm - 0.5 || p[2] > ws.z_max_mm + 0.5) return `z ${p[2].toFixed(0)} is outside ${ws.z_min_mm}–${ws.z_max_mm}`;
  if (Math.abs(yaw) > ws.yaw_max_deg + 0.1) return `yaw ${yaw.toFixed(0)}° is past ±${ws.yaw_max_deg}°`;
  if (r <= ws.no_go_r_mm && p[2] < ws.no_go_z_mm - 0.5) return "inside the base-rim no-go zone";
  if (!tool) return null;
  const r2 = r * r - tool[1] * tool[1];
  if (r2 < 0) return "too close to the base";
  const j1 = (Math.atan2(p[1], p[0]) - Math.atan2(tool[1], Math.sqrt(r2))) * 180 / Math.PI;
  const wx = Math.sqrt(r2) - tool[0], wz = p[2] - tool[2], d = Math.hypot(wx, wz);
  const c = (L1 * L1 + d * d - L2 * L2) / (2 * L1 * d);
  if (c < -1 || c > 1) return "beyond the arm's length";
  const j2 = Math.atan2(wx, wz) - Math.acos(c);
  const ex = L1 * Math.sin(j2), ez = L1 * Math.cos(j2);
  const j = [j1, (j2 * 180) / Math.PI, (-Math.atan2(wz - ez, wx - ex) * 180) / Math.PI];
  const bad = j.findIndex((a, k) => a < LIMITS[k][0] || a > LIMITS[k][1]);
  return bad < 0 ? null : `J${bad + 1} would be ${j[bad].toFixed(0)}° (limit ${LIMITS[bad][0]}…${LIMITS[bad][1]}°)`;
}

/* The controller's tool offset from the wrist, read off its pose (arm.rs tool_offset). */
export function toolOffset(pose: { xyz: V3; joints: number[] } | null): V3 | null {
  if (!pose) return null;
  const [a, b, c] = pose.joints.map((d) => (d * Math.PI) / 180);
  const wx = L1 * Math.sin(b) + L2 * Math.cos(c), wz = L1 * Math.cos(b) - L2 * Math.sin(c);
  const [x, y, z] = pose.xyz;
  return [Math.cos(a) * x + Math.sin(a) * y - wx, -Math.sin(a) * x + Math.cos(a) * y, z - wz];
}

