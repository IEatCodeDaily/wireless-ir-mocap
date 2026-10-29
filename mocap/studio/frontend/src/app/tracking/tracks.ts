/* Track model for the Tracking page, fed from `pose3d` WS events.
 *
 * Contract (tracking MOT, /mnt/c/tmp/tracking_contract.md): `tracks[]` is the
 * full live set with state/velocity/quality/age_s. A legacy single-marker
 * `{ id, position, hits }` payload still works; missing fields are derived.
 * Pinned by tracks.check.ts. */
import type { Vec3 } from "@/lib/pinhole";

export type TrackState = "tentative" | "confirmed" | "coasting";
export interface Track {
  id: number;
  position: Vec3; // mm, board frame
  velocity: Vec3 | null; // mm/s
  state: TrackState;
  quality: number | null; // 0..1 when the server sends one
  hits: number;
  firstMs: number;
  lastMs: number;
  serverState: boolean; // state came from the server, not derived
  trail: { p: Vec3; ms: number }[];
}
export type Tracks = Record<number, Track>;

export const TRAIL_MS = 1500;
const COAST_MS = 200; // no update for this long reads as coasting
const DROP_MS = 2000; // then it disappears
const TENTATIVE_HITS = 3;
const vec = (v: unknown): Vec3 | null => Array.isArray(v) && v.length >= 3 && v.slice(0, 3).every(Number.isFinite) ? [v[0], v[1], v[2]] : null;
const STATES: TrackState[] = ["tentative", "confirmed", "coasting"];

/* One pose3d payload -> updated tracks. Accepts a single track object or a
 * `{ tracks: [...] }` batch; anything without an id and a position is ignored. */
export function ingest(tracks: Tracks, payload: unknown, now: number): Tracks {
  const items = (payload as { tracks?: unknown[] })?.tracks ?? [payload];
  const next = { ...tracks };
  for (const raw of items as Record<string, unknown>[]) {
    const id = Number(raw?.id ?? raw?.track_id);
    const position = vec(raw?.position);
    if (!Number.isInteger(id) || !position) continue;
    const prev = next[id];
    const trail = [...(prev?.trail ?? []).filter((point) => now - point.ms <= TRAIL_MS), { p: position, ms: now }];
    const state = STATES.find((s) => s === raw.state);
    const age = Number(raw.age_s);
    next[id] = {
      id, position, trail,
      velocity: vec(raw.velocity) ?? derivedVelocity(trail),
      state: state ?? "confirmed",
      serverState: !!state,
      quality: Number.isFinite(raw.quality) ? Number(raw.quality) : null,
      hits: Number(raw.hits) || (prev?.hits ?? 0) + 1,
      firstMs: Number.isFinite(age) ? now - age * 1000 : prev?.firstMs ?? now,
      lastMs: now,
    };
  }
  // A `tracks` batch is the server's full live set: an id missing from it has been deleted, not merely unseen.
  if (Array.isArray((payload as { tracks?: unknown })?.tracks)) {
    const live = new Set((items as Record<string, unknown>[]).map((raw) => Number(raw?.id ?? raw?.track_id)));
    for (const id of Object.keys(next)) if (!live.has(Number(id))) delete next[Number(id)];
  }
  return next;
}

// Finite difference over the last ~200 ms of trail: enough to be steady, short enough to follow a turn.
function derivedVelocity(trail: Track["trail"]): Vec3 | null {
  const last = trail[trail.length - 1];
  const first = trail.find((point) => point !== last && last.ms - point.ms <= 200) ?? trail[trail.length - 2];
  const dt = first ? (last.ms - first.ms) / 1000 : 0;
  return dt > 0.005 ? last.p.map((v, i) => (v - first.p[i]) / dt) as Vec3 : null;
}

/* Live view at `now`: derive state where the server did not send one, age out trails, drop dead tracks. */
export function visibleTracks(tracks: Tracks, now: number): Track[] {
  return Object.values(tracks).filter((track) => now - track.lastMs <= DROP_MS).map((track) => ({
    ...track,
    trail: track.trail.filter((point) => now - point.ms <= TRAIL_MS),
    state: track.serverState ? track.state : now - track.lastMs > COAST_MS ? "coasting" : track.hits < TENTATIVE_HITS ? "tentative" : "confirmed",
  })).sort((a, b) => a.id - b.id);
}

/* Rigid-body poses from pose3d `bodies` (world = R * body + position). Kept
 * per name with its arrival time. `bodies` is the server's full set per pose,
 * so a body missing from the newest batch is dropped at once; BODY_DROP_MS only
 * covers pose events that stop arriving altogether. */
export interface BodyPose { name: string; position: Vec3; rotation: [number, number, number, number]; rms_mm: number; marker_track_ids: (number | null)[]; visible: number; points_mm: Vec3[]; lastMs: number; trace: { p: Vec3; ms: number }[] }
export type Bodies = Record<string, BodyPose>;
export const BODY_DROP_MS = 500;
/* Path drawn behind each object. ponytail: the trace restarts when the body drops out of a batch; keep it across gaps if that reads badly. */
export const TRACE_MS = 5000;

export function ingestBodies(bodies: Bodies, payload: unknown, now: number): Bodies {
  const items = (payload as { bodies?: unknown })?.bodies;
  if (!Array.isArray(items)) return bodies;
  const next: Bodies = {};
  for (const raw of items as Record<string, unknown>[]) {
    const position = vec(raw?.position);
    const q = raw?.rotation;
    if (typeof raw?.name !== "string" || !position || !Array.isArray(q) || q.length !== 4 || !Array.isArray(raw.points_mm)) continue;
    const trace = [...(bodies[raw.name]?.trace ?? []).filter((point) => now - point.ms <= TRACE_MS), { p: position, ms: now }];
    next[raw.name] = { ...(raw as unknown as BodyPose), position, lastMs: now, trace };
  }
  return next;
}

/* Same rules as the server's validate_bodies, so an invalid body never reaches Save. */
export function bodyError(points: number[][], name: string, others: string[]): string | null {
  if (!name.trim() || name !== name.trim()) return "Name must be non-empty without leading/trailing spaces.";
  if (others.includes(name)) return `Another object is already named "${name}".`;
  if (points.length < 3 || points.length > 8) return "Needs 3 to 8 points.";
  if (points.some((p) => p.length !== 3 || !p.every(Number.isFinite))) return "Every coordinate must be a number.";
  const sub = (a: number[], b: number[]) => a.map((v, i) => v - b[i]);
  const norm = (a: number[]) => Math.hypot(...a);
  for (let i = 0; i < points.length; i++) for (let j = i + 1; j < points.length; j++) if (norm(sub(points[i], points[j])) < 1) return `Points ${i + 1} and ${j + 1} coincide.`;
  const planar = points.some((_, i) => i > 0 && points.some((__, j) => {
    if (j <= i) return false;
    const [a, b] = [sub(points[i], points[0]), sub(points[j], points[0])];
    return norm([a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]) > 0.01 * norm(a) * norm(b);
  }));
  return planar ? null : "Points are collinear.";
}

// Stable per-ID colour: golden-angle hue steps keep neighbouring IDs far apart.
// Comma syntax: THREE.Color.setStyle does not parse the space-separated form.
export const trackColor = (id: number) => `hsl(${Math.round((id * 137.508 + 25) % 360)}, 90%, 60%)`;

/* Pasted JSON -> name + point rows. Accepts a body {name, points_mm}, a bare
 * [[x,y,z],...], or any object whose values are [x,y,z] (e.g. the LED file's
 * {"leds_dome_centre": {"T1": [..], ...}}), searched one level deep. */
export function parseObjectJson(text: string): { name?: string; rows: string[][] } {
  const v: unknown = JSON.parse(text);
  const isPt = (p: unknown): p is number[] => Array.isArray(p) && p.length === 3 && p.every((x) => typeof x === "number" && Number.isFinite(x));
  const pts = (o: unknown): number[][] | null =>
    Array.isArray(o) && o.length && o.every(isPt) ? o : o && typeof o === "object" && !Array.isArray(o) && Object.values(o).length && Object.values(o).every(isPt) ? Object.values(o) as number[][] : null;
  const rec = v && typeof v === "object" && !Array.isArray(v) ? v as Record<string, unknown> : {};
  const found = pts(rec.points_mm) ?? pts(v) ?? Object.values(rec).map(pts).find(Boolean);
  if (!found) throw new Error("no [x, y, z] points found");
  return { name: typeof rec.name === "string" ? rec.name : undefined, rows: found.map((p) => p.map((x) => String(Math.round(x * 100) / 100))) };
}
