import type { SavedCalibration } from "@/lib/api";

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
