"use client";

/* Per-camera sensor settings in a popup, opened from each camera tile's
 * gear. Each change applies to that camera only, on release (the server keeps
 * the other cameras as they are). Ranges are the sensor's: exposure in rows
 * below the node's own VTS ceiling, gain 0-64 (the OV5640 AGC register,
 * read back in 1/16 steps). */
import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Settings2 } from "lucide-react";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { SliderField } from "@/components/slider-field";
import { formatShutter } from "@/components/per-camera-tuning";

export const GAIN_MAX = 64;

export function CameraSettings({ nodeId }: { nodeId: number }) {
  const [open, setOpen] = useState(false);
  const tuning = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  const live = tuning.data?.find((n) => n.node_id === nodeId);
  const [exposure, setExposure] = useState<number | null>(null);
  const [gain, setGain] = useState<number | null>(null);
  const maxRows = Math.max(1, (live?.max_exposure_rows ?? 984) - 1);
  const shownExposure = exposure ?? Math.min(maxRows, Math.max(1, live?.exposure_rows ?? 120));
  const shownGain = gain ?? Math.min(GAIN_MAX, Math.max(0, Math.round(live?.gain ?? 8)));
  const apply = useMutation({
    mutationFn: (t: { exposure_lines: number; gain: number }) => api.tuneCamerasPerNode({ [String(nodeId)]: t }, [nodeId]),
    onSettled: () => { setExposure(null); setGain(null); },
  });
  const commit = () => { if (exposure !== null || gain !== null) apply.mutate({ exposure_lines: shownExposure, gain: shownGain }); };
  const shutter = formatShutter(shownExposure, live?.row_period_ns ?? null);
  return <>
    <button type="button" aria-label={`Node ${nodeId} camera settings`} title="Camera settings" onClick={() => setOpen(true)}
      className="rounded p-0.5 text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring">
      <Settings2 className="size-3.5" />
    </button>
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader><DialogTitle>Camera · node {nodeId}</DialogTitle></DialogHeader>
        <div className="space-y-4">
          <SliderField label="Exposure" unit="rows" min={1} max={maxRows} value={shownExposure} onChange={setExposure} onCommit={commit}
            hint={shutter ? `${shutter.text} · ${shutter.fraction}` : undefined} />
          <SliderField label="Gain" min={0} max={GAIN_MAX} value={shownGain} onChange={setGain} onCommit={commit} />
          <p className="text-xs tabular-nums text-muted-foreground">
            {live ? `Sensor now: ${live.exposure_rows ?? "—"} rows, gain ${live.gain ?? "—"}${live.online ? "" : " · offline"}` : "No readback from this node."}
            {apply.isPending ? " · applying…" : ""}
          </p>
          {apply.error && <p role="alert" className="text-xs text-destructive">{String(apply.error)}</p>}
          <div className="flex justify-end"><Button size="sm" variant="secondary" onClick={() => setOpen(false)}>Done</Button></div>
        </div>
      </DialogContent>
    </Dialog>
  </>;
}
