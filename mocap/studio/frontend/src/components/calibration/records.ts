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
