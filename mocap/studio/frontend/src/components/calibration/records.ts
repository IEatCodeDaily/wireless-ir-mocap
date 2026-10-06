import type { SavedCalibration, TrackingStatus } from "@/lib/api";

type Intrinsic = SavedCalibration["intrinsics"][number];

export const simulated = (entry: Intrinsic) => entry.file.endsWith("-sim.json") || entry.record?.source === "blender-sim";

export function cameraRecords(calibration: SavedCalibration | undefined, id: number) {
  return calibration?.intrinsics.filter((entry) => entry.record?.node_id === id) ?? [];
}

const SIZES: Record<string, [number, number]> = { qvga: [320, 240], vga: [640, 480], hd: [1280, 720], sxga: [1280, 1024], fhd: [1920, 1080] };

/* The K the tracker actually uses at `resolution` (extrinsic.rs load_intrinsics):
 * the one real record, else the simulated one. Size comes from the record. */
export function effectiveIntrinsic(calibration: SavedCalibration | undefined, id: number, resolution: string) {
  const entry = readyIntrinsic(calibration, id, resolution)
    ?? cameraRecords(calibration, id).find((e) => e.record?.resolution === resolution && simulated(e) && Array.isArray(e.record?.solution?.k));
  const solution = entry?.record?.solution;
  if (!solution) return null;
  const [width, height] = solution.image_size ?? SIZES[resolution] ?? SIZES.vga;
  return { K: solution.k, width, height, simulated: simulated(entry!) };
}

export function readyIntrinsic(calibration: SavedCalibration | undefined, id: number, resolution: string) {
  // Mirrors extrinsic.rs load_intrinsics: a real record overrides a simulated one;
  // only two real records at the same resolution are ambiguous.
  const real = cameraRecords(calibration, id).filter((entry) => entry.record?.resolution === resolution && !simulated(entry));
  if (real.length !== 1) return undefined;
  return Array.isArray(real[0].record?.solution?.k) && Array.isArray(real[0].record?.solution?.dist) ? real[0] : undefined;
}

export type Point3 = [number, number, number];

/* LED coordinates, one "X,Y,Z" per line, checked by the same rules as the
 * server's wand_routes.rs validate(): 1..16 finite points, never exactly 2,
 * at least 1 mm apart. Pinned by records.check.ts. */
export function parseConstellation(text: string): { points: Point3[]; error: string | null } {
  const points: Point3[] = [];
  for (const line of text.split("\n").map((l) => l.trim()).filter(Boolean)) {
    const v = line.split(/[,\s]+/).filter(Boolean).map(Number);
    if (v.length !== 3 || !v.every(Number.isFinite)) return { points: [], error: `Invalid marker point: ${line}` };
    points.push(v as Point3);
  }
  const fail = (error: string) => ({ points: [], error });
  if (!points.length || points.length > 16) return fail("Enter 1 to 16 LED points (X,Y,Z mm, one per line).");
  if (points.length === 2) return fail("Two markers cannot be labelled from a single view; use one marker or at least three.");
  if (points.some((a, i) => points.slice(0, i).some((b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]) < 1))) return fail("LED points must be at least 1 mm apart.");
  return { points, error: null };
}

/* A running tracking session is reusable for wand/zero only if it matches the
 * calibration's resolution and camera set; otherwise the solve would use the
 * wrong intrinsics or fewer cameras than the readiness check promised. */
export function trackingMismatch(status: Pick<TrackingStatus, "running" | "resolution" | "active_node_ids">, resolution: string, nodeIds: number[]): string | null {
  if (!status.running) return null;
  const active = [...status.active_node_ids].sort((a, b) => a - b).join(",");
  const want = [...nodeIds].sort((a, b) => a - b).join(",");
  if (status.resolution === resolution && active === want) return null;
  return `Tracking is running at ${status.resolution.toUpperCase()} on nodes ${active || "none"}; this calibration needs ${resolution.toUpperCase()} on nodes ${want}. Stop tracking first.`;
}

/* What one camera's CURRENT blob count means for a wand of `leds` LEDs: the
 * pill on its tile (short fix included) and the full hint. Green only for an
 * exact match; nothing seen is worse (red) than extra blobs (amber).
 * ponytail: instantaneous count, not correspondence or sustained coverage;
 * a 1 s "stays clean" window is the upgrade if doomed recordings recur. */
export function blobReadiness(count: number | undefined, leds: number): { tone: "ok" | "warn" | "bad" | "idle"; label: string; fix: string; hint: string } {
  if (count == null) return { tone: "idle", label: "no data", fix: "Waiting for detections", hint: "No recent centroid packet from this camera." };
  if (count === leds) return { tone: "ok", label: `${leds}/${leds} LEDs`, fix: "Ready", hint: "Every LED is one blob right now." };
  if (count > leds) return { tone: "warn", label: `${count} blobs`, fix: "Lower exposure or gain", hint: "Extra blobs: lower exposure or gain, or raise threshold / min blob." };
  if (count > 0) return { tone: "warn", label: `${count}/${leds} LEDs`, fix: "Raise exposure or gain", hint: "LEDs missing: raise exposure or gain, or bring the whole wand into view." };
  return { tone: "bad", label: "0 blobs", fix: "Not in view / too dark", hint: "Nothing seen: wand out of view, or exposure far too low." };
}

/* The ONE guard for every wand action that records from the live stream
 * (Record, Record again, Set origin): null = go, else the reason to show. */
export function wandActionBlocker(s: { blocked: string | null; busy: boolean; detecting: boolean; mismatch: string | null; knobsStale: boolean; ready: number; total: number; leds: number }): string | null {
  if (s.blocked) return s.blocked;
  if (s.busy) return "Another action is running";
  if (!s.detecting) return "Start detection first";
  if (s.mismatch) return "Detection runs with other settings: restart it";
  if (s.knobsStale) return "Blob settings not applied: restart detection";
  // The solver needs every LED in 2+ cameras; fewer ready cameras = a doomed recording.
  if (s.ready < 2) return `${s.ready}/${s.total} cameras see all ${s.leds} LEDs · need 2`;
  return null;
}

// "just now" / "5 min ago" / "3 h ago" / "4 d ago"
export function ago(unixMs: number) {
  const min = Math.max(0, Math.floor((Date.now() - unixMs) / 60000));
  return min < 1 ? "just now" : min < 60 ? `${min} min ago` : min < 1440 ? `${Math.floor(min / 60)} h ago` : `${Math.floor(min / 1440)} d ago`;
}

/* Columns for the camera block: the smallest divisor of n that is >= sqrt(n),
 * so every row is full and the grid is as square as possible, landscape-first
 * (4 -> 2x2, 6 -> 3x2, 3 -> 3x1, 5 -> 5x1). Never an orphan row or an L.
 * Pinned by records.check.ts. */
export function cameraColumns(n: number): number {
  let c = Math.max(1, Math.ceil(Math.sqrt(n)));
  while (n % c) c++;
  return c;
}

/* After a tune write, drop a camera's draft only if it still equals what was
 * sent: a value typed while the write was in flight must survive. */
export function settleDrafts<T extends { exposure_lines?: number; gain?: number }>(drafts: Record<string, T>, sent: Record<string, { exposure_lines: number; gain: number }>): Record<string, T> {
  return Object.fromEntries(Object.entries(drafts).filter(([id, d]) => !(id in sent) || d.exposure_lines !== sent[id].exposure_lines || d.gain !== sent[id].gain));
}
