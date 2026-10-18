/* Cadence rules shared by preview, tracking and full calibration.
 *
 * Kept free of JSX so it can be exercised directly by a Node self-check. */
import type { SyncSweepHistoryEntry, SyncSweepStream } from "@/lib/api";

export const CADENCE_PRESETS = [5, 10, 15, 20, 25, 30, 35, 40, 50, 60, 90, 100, 120] as const;
export const CADENCE_MIN = 1;
export const CADENCE_MAX = 120;

/* 0 is "auto" (let the server pick), so it is preserved rather than clamped. */
export function clampCadence(fps: number, maximum = CADENCE_MAX) {
  if (!Number.isFinite(fps)) return 0;
  const whole = Math.round(fps);
  if (whole <= 0) return 0;
  return Math.min(Math.max(whole, CADENCE_MIN), Math.max(CADENCE_MIN, maximum));
}

/* Newest sweep that measured this resolution ON THIS STREAM wins.
 *
 * Camera preview is network-bound and tracking is compute-bound on the node,
 * so a rate proved for one says nothing about the other; mixing them would
 * recommend a cadence that was never measured for the pipeline in use. */
export function latestProfileFor(
  history: SyncSweepHistoryEntry[] | undefined,
  resolution: string,
  stream: SyncSweepStream = "camera",
) {
  if (!history?.length) return null;
  const sorted = [...history]
    /* Entries written before streams were distinguished are camera sweeps. */
    .filter((entry) => (entry.report.stream ?? "camera") === stream)
    .sort((a, b) => a.completed_unix_ms - b.completed_unix_ms);
  for (let index = sorted.length - 1; index >= 0; index -= 1) {
    const profile = sorted[index].report.profiles.find((item) => item.resolution === resolution);
    if (profile) return { profile, entry: sorted[index] };
  }
  return null;
}

export function trialsFor(
  history: SyncSweepHistoryEntry[] | undefined,
  resolution: string,
  fps: number,
  stream: SyncSweepStream = "camera",
) {
  return (history ?? [])
    .filter((entry) => (entry.report.stream ?? "camera") === stream)
    .flatMap((entry) => entry.report.trials.filter((trial) => trial.resolution === resolution && trial.fps === fps));
}

/* Delivered-rate check against the measured profile. A cadence that passed the
 * sweep and then under-delivers in use means the evidence is stale - say so
 * instead of leaving the operator to guess why frames are missing. Asking for
 * more than the sweep verified is the operator's own choice, not a regression. */
export function cadenceShortfall(selectedFps: number, deliveredFps: number, verifiedFps: number | null) {
  if (!verifiedFps || selectedFps <= 0 || deliveredFps <= 0) return null;
  if (selectedFps > verifiedFps) return null;
  const ratio = deliveredFps / selectedFps;
  if (ratio >= 0.75) return null;
  return `Delivering ${deliveredFps.toFixed(1)} of ${selectedFps} FPS (${Math.round(ratio * 100)}%) at a sweep-verified cadence. Re-run Sync sweep.`;
}
