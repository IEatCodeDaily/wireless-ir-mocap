import type { SavedCalibration } from "@/lib/api";

type Intrinsic = SavedCalibration["intrinsics"][number];

export const simulated = (entry: Intrinsic) => entry.file.endsWith("-sim.json") || entry.record?.source === "blender-sim";

export function cameraRecords(calibration: SavedCalibration | undefined, id: number) {
  return calibration?.intrinsics.filter((entry) => entry.record?.node_id === id) ?? [];
}

export function readyIntrinsic(calibration: SavedCalibration | undefined, id: number, resolution: string) {
  const records = cameraRecords(calibration, id);
  // The current solver rejects multiple host records for one node, even when one is simulated.
  if (records.length !== 1) return undefined;
  return records.find((entry) => entry.record?.resolution === resolution && !simulated(entry) && Array.isArray(entry.record.solution?.k) && Array.isArray(entry.record.solution?.dist));
}
