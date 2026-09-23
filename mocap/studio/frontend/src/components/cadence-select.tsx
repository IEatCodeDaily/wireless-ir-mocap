"use client";

/* One cadence control for preview, tracking and full calibration.
 *
 * Three pages used to each invent their own FPS list, which is how a rate that
 * passed a sweep at one resolution silently got offered at another where it
 * cannot hold sync. This reads the saved sweep history, marks the measured
 * profile, and still allows any integer the firmware accepts. */
import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";

import { api, type SyncSweepStream } from "@/lib/api";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { CADENCE_MAX, CADENCE_MIN, CADENCE_PRESETS, clampCadence, latestProfileFor } from "@/components/cadence";

export { CADENCE_MAX, CADENCE_MIN, CADENCE_PRESETS, cadenceShortfall, clampCadence, latestProfileFor, trialsFor } from "@/components/cadence";

export function CadenceSelect({
  value,
  resolution,
  maximum = CADENCE_MAX,
  autoLabel,
  disabled,
  stream = "camera",
  labelExtra,
  onChange,
}: {
  value: number;
  resolution: string;
  maximum?: number;
  autoLabel?: string;
  disabled?: boolean;
  stream?: SyncSweepStream;
  /* Rendered next to the label (e.g. an info tooltip). */
  labelExtra?: React.ReactNode;
  onChange: (fps: number) => void;
}) {
  const history = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory, staleTime: 15_000 });
  const measured = latestProfileFor(history.data, resolution, stream);
  const options = useMemo(() => {
    const set = new Set<number>(CADENCE_PRESETS.filter((fps) => fps <= maximum));
    if (measured) set.add(measured.profile.fps);
    if (value > 0) set.add(value);
    return [...set].sort((a, b) => a - b);
  }, [maximum, measured, value]);
  const custom = value > 0 && !CADENCE_PRESETS.includes(value as (typeof CADENCE_PRESETS)[number]);

  return (
    <div className="space-y-1.5">
      <span className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">Capture cadence{labelExtra}</span>
      <div className="flex flex-wrap items-center gap-2">
        <NativeSelect
          aria-label="Capture cadence preset"
          disabled={disabled}
          value={String(value)}
          onChange={(event) => onChange(clampCadence(Number(event.target.value), maximum))}
        >
          {autoLabel && <option value="0">{autoLabel}</option>}
          {options.map((fps) => (
            <option key={fps} value={fps}>
              {fps} FPS{measured?.profile.fps === fps ? " · sweep verified" : ""}
            </option>
          ))}
        </NativeSelect>
        <Input
          aria-label="Custom capture cadence"
          className="w-24"
          type="number"
          min={CADENCE_MIN}
          max={maximum}
          /* Auto sends no cadence, so a custom number would be ignored: lock
           * the field until a preset is picked, then it edits that value. */
          disabled={disabled || (!!autoLabel && value === 0)}
          title={autoLabel && value === 0 ? "Pick a preset to enter a custom cadence" : undefined}
          value={value > 0 ? value : ""}
          placeholder={autoLabel && value === 0 ? "auto" : "custom"}
          onChange={(event) => onChange(clampCadence(Number(event.target.value), maximum))}
        />
      </div>
      {measured ? (
        <p className="text-xs text-muted-foreground">
          Sweep {new Date(measured.entry.completed_unix_ms).toLocaleString()}: {resolution.toUpperCase()} verified at {measured.profile.fps} FPS
          {custom && value !== measured.profile.fps ? ` — ${value} FPS is unverified` : ""}
        </p>
      ) : (
        <p className="text-xs text-amber-400">
          No {stream} sync sweep has measured {resolution.toUpperCase()} yet. Run Sync sweep ({stream} stream) for a verified cadence.
        </p>
      )}
    </div>
  );
}
