"use client";

import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";

/* Exposure is programmed in sensor rows but an operator reasons in shutter
 * time. row_period_ns comes from the node's live HTS/SCLK, so this is measured
 * timing rather than an assumed clock. Returns null when the node could not
 * read its sensor: "unknown" beats a confident wrong number. */
export function formatShutter(rows: number | null, rowPeriodNs: number | null) {
  if (rows == null || rowPeriodNs == null || rows <= 0 || rowPeriodNs <= 0) {
    return null;
  }
  const us = (rows * rowPeriodNs) / 1000;
  const text = us >= 1000 ? `${(us / 1000).toFixed(2)} ms` : `${us.toFixed(1)} µs`;
  return { us, text, fraction: `1/${Math.round(1e6 / us).toLocaleString()}` };
}

export type NodeTuning = {
  exposure_lines?: number;
  gain?: number;
  white_balance?: number;
  brightness?: number;
  contrast?: number;
  saturation?: number;
  sharpness?: number;
};

type TuningState = {
  node_id: number;
  online: boolean;
  exposure_rows: number | null;
  row_period_ns: number | null;
  exposure_us: number | null;
  gain: number | null;
  hts: number | null;
  vts: number | null;
  /* Exposure is counted in sensor ROWS and is only legal below VTS, which
   * changes with the capture envelope. One exposure value does NOT transfer
   * across resolutions: 400 rows is correct at 720p (VTS 744) and blows the
   * image out completely at VGA. The node reports its own ceiling. */
  max_exposure_rows: number | null;
  error: string | null;
};

/**
 * Per-camera sensor tuning.
 *
 * Identically configured OV5640 modules still differ by ~10% in measured luma
 * with byte-identical registers, so a single fleet-wide exposure cannot be
 * correct for every camera. Resolution, fps and JPEG quality stay global
 * (they define the shared capture envelope); everything that responds to the
 * individual sensor and its view of the scene is per node.
 */
export function PerCameraTuning({
  nodeIds,
  value,
  onChange,
}: {
  nodeIds: number[];
  value: Record<string, NodeTuning>;
  onChange: (next: Record<string, NodeTuning>) => void;
}) {
  /* Fetched once; the server pushes camera_tuning_state after every tune.
   * A readback failure keeps the last data, never wipes the draft. */
  const tuning = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  const state: TuningState[] = tuning.data ?? [];
  const [busy, setBusy] = useState(false);

  const set = (node: number, field: keyof NodeTuning, raw: string) => {
    const next = { ...value };
    const entry = { ...(next[String(node)] ?? {}) };
    if (raw === "") delete entry[field];
    else entry[field] = Number(raw);
    next[String(node)] = entry;
    onChange(next);
  };

  const applyAll = async () => {
    setBusy(true);
    try {
      // Only nodes with an override: the server would otherwise re-tune every node
      // and fall the rest back to auto exposure (measured: 885 rows / gain 15.5).
      const ids = Object.keys(value).filter((id) => Object.keys(value[id] ?? {}).length).map(Number);
      if (ids.length) await api.tuneCamerasPerNode(value, ids);
    } finally {
      setBusy(false);
    }
  };

  const copyFrom = (node: number) => {
    const live = state.find((s) => s.node_id === node);
    if (!live) return;
    const next = { ...value };
    for (const id of nodeIds) {
      next[String(id)] = {
        ...(next[String(id)] ?? {}),
        exposure_lines: live.exposure_rows ?? undefined,
        gain: live.gain != null ? Math.round(live.gain) : undefined,
      };
    }
    onChange(next);
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-medium">Per-camera sensor tuning</h3>
        <Button size="sm" variant="secondary" disabled={busy} onClick={() => void applyAll()}>
          {busy ? "Applying…" : "Apply to cameras"}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        Resolution, FPS and JPEG quality are shared. Exposure and gain are per camera —
        identical modules differ by ~10% in luma even with identical registers.
      </p>
      <div className="grid gap-2">
        {nodeIds.map((node) => {
          const live = state.find((s) => s.node_id === node);
          const draft = value[String(node)] ?? {};
          const maxRows = live?.max_exposure_rows ?? undefined;
          const shutter = formatShutter(
            live?.exposure_rows ?? null,
            live?.row_period_ns ?? null,
          );
          /* Preview the shutter time for what the operator is typing, not just
           * what the sensor currently holds, so the consequence is visible
           * before Apply. */
          const draftShutter = formatShutter(
            draft.exposure_lines ?? null,
            live?.row_period_ns ?? null,
          );
          const over =
            draft.exposure_lines != null && maxRows != null && draft.exposure_lines >= maxRows;
          return (
            <div key={node} className="rounded-md border border-border/60 p-2">
              <div className="mb-1.5 flex items-center justify-between">
                <span className="text-xs font-medium">
                  Node {node}
                  {live && !live.online && (
                    <span className="ml-2 text-amber-500">offline</span>
                  )}
                </span>
                <span className="text-xs tabular-nums text-muted-foreground">
                  {live?.exposure_rows != null ? `exp ${live.exposure_rows}` : "exp —"}
                  {shutter ? ` (${shutter.text} · ${shutter.fraction})` : ""}
                  {live?.gain != null ? ` · gain ${live.gain}` : ""}
                  {live?.vts != null ? ` · VTS ${live.vts}` : ""}
                </span>
              </div>
              <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                <label className="text-xs">
                  Exposure {maxRows ? <span className="text-muted-foreground">(&lt;{maxRows})</span> : null}
                  <input
                    type="number"
                    min={1}
                    max={maxRows}
                    value={draft.exposure_lines ?? ""}
                    placeholder={live?.exposure_rows?.toString() ?? "auto"}
                    onChange={(e) => set(node, "exposure_lines", e.target.value)}
                    aria-label={`Node ${node} exposure rows`}
                    className={`mt-0.5 h-7 w-full rounded border bg-background px-1.5 text-xs ${
                      over ? "border-red-500" : "border-input"
                    }`}
                  />
                  <span className="mt-0.5 block tabular-nums text-muted-foreground">
                    {draftShutter
                      ? `${draftShutter.text} · ${draftShutter.fraction}`
                      : shutter
                        ? `now ${shutter.text}`
                        : "shutter —"}
                  </span>
                </label>
                <label className="text-xs">
                  Gain
                  <input
                    type="number"
                    min={0}
                    max={30}
                    value={draft.gain ?? ""}
                    placeholder={live?.gain != null ? String(live.gain) : "auto"}
                    onChange={(e) => set(node, "gain", e.target.value)}
                    aria-label={`Node ${node} gain`}
                    className="mt-0.5 h-7 w-full rounded border border-input bg-background px-1.5 text-xs"
                  />
                </label>
                <label className="text-xs">
                  Brightness
                  <input
                    type="number"
                    min={-2}
                    max={2}
                    value={draft.brightness ?? ""}
                    onChange={(e) => set(node, "brightness", e.target.value)}
                    aria-label={`Node ${node} brightness`}
                    className="mt-0.5 h-7 w-full rounded border border-input bg-background px-1.5 text-xs"
                  />
                </label>
                <label className="text-xs">
                  Contrast
                  <input
                    type="number"
                    min={-2}
                    max={2}
                    value={draft.contrast ?? ""}
                    onChange={(e) => set(node, "contrast", e.target.value)}
                    aria-label={`Node ${node} contrast`}
                    className="mt-0.5 h-7 w-full rounded border border-input bg-background px-1.5 text-xs"
                  />
                </label>
              </div>
              {over && (
                <p className="mt-1 text-xs text-red-400">
                  exposure must stay below VTS ({maxRows}) or the frame blows out
                </p>
              )}
              {live?.error && <p className="mt-1 text-xs text-amber-500">{live.error}</p>}
              <button
                type="button"
                onClick={() => copyFrom(node)}
                className="mt-1 text-xs text-muted-foreground underline-offset-2 hover:underline"
              >
                copy this camera’s live values to all
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
