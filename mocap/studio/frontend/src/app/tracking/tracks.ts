/* Track model for the Tracking page, fed from `pose3d` WS events.
 *
 * Today's server sends one `{ id, position, hits }` per triangulated marker.
 * The tracking-engine rewrite adds per-track fields (state, velocity,
 * quality, age) — read here when present, derived when absent, so the UI works
 * against either server. See /mnt/c/tmp/tracking_contract.md. */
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

// Stable per-ID colour: golden-angle hue steps keep neighbouring IDs far apart.
// Comma syntax: THREE.Color.setStyle does not parse the space-separated form.
export const trackColor = (id: number) => `hsl(${Math.round((id * 137.508 + 25) % 360)}, 90%, 60%)`;
