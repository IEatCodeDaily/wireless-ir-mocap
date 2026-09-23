import type { SavedCalibration } from "@/lib/api";

type Intrinsic = SavedCalibration["intrinsics"][number];

export const simulated = (entry: Intrinsic) => entry.file.endsWith("-sim.json") || entry.record?.source === "blender-sim";

export function cameraRecords(calibration: SavedCalibration | undefined, id: number) {
  return calibration?.intrinsics.filter((entry) => entry.record?.node_id === id) ?? [];
}

export function readyIntrinsic(calibration: SavedCalibration | undefined, id: number, resolution: string) {
  // Mirrors extrinsic.rs load_intrinsics: a real record overrides a simulated one;
  // only two real records at the same resolution are ambiguous.
  const real = cameraRecords(calibration, id).filter((entry) => entry.record?.resolution === resolution && !simulated(entry));
  if (real.length !== 1) return undefined;
  return Array.isArray(real[0].record?.solution?.k) && Array.isArray(real[0].record?.solution?.dist) ? real[0] : undefined;
}
