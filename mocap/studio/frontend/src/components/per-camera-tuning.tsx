"use client";

import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { SliderField } from "@/components/slider-field";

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

  const set = (node: number, field: keyof NodeTuning, v: number) => {
    onChange({ ...value, [String(node)]: { ...(value[String(node)] ?? {}), [field]: v } });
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
              {/* Sliders start at the camera's own live value: nothing is sent until Apply. */}
              <div className="grid grid-cols-1 gap-x-4 gap-y-2 sm:grid-cols-2">
                <SliderField label={`Node ${node} exposure`} unit="rows" min={1} max={Math.max(1, (maxRows ?? 984) - 1)}
                  value={draft.exposure_lines ?? live?.exposure_rows ?? 1}
                  hint={draftShutter ? `${draftShutter.text} · ${draftShutter.fraction}` : shutter ? `now ${shutter.text}` : undefined}
                  onChange={(v) => set(node, "exposure_lines", v)} />
                <SliderField label={`Node ${node} gain`} min={0} max={64}
                  value={draft.gain ?? (live?.gain != null ? Math.round(live.gain) : 0)}
                  onChange={(v) => set(node, "gain", v)} />
                <SliderField label={`Node ${node} brightness`} min={-2} max={2} value={draft.brightness ?? 0} onChange={(v) => set(node, "brightness", v)} />
                <SliderField label={`Node ${node} contrast`} min={-2} max={2} value={draft.contrast ?? 0} onChange={(v) => set(node, "contrast", v)} />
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
