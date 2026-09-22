"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Camera, CircleStop, Disc3, Radar } from "lucide-react";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";

export function ActivityDock() {
  const queryClient = useQueryClient();
  const status = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus, refetchInterval: 1000 });
  const stop = useMutation({
    mutationFn: api.stopActivity,
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["system-status"] }),
  });
  const value = status.data;
  const activities = [
    ...(value?.preview ? [{ kind: "preview", icon: Camera, label: `Camera capture · ${value.preview.config.resolution.toUpperCase()} · session ${value.preview.session}` }] : []),
    ...(value?.full_calibration ? [{ kind: "full-calibration", icon: Activity, label: `Full calibration · ${String(value.full_calibration.phase ?? "active")} · node ${String(value.full_calibration.active_node_id ?? "fleet")}` }] : []),
    ...(value?.tracking.running || value?.tracking.phase === "starting" || value?.tracking.phase === "degraded" ? [{ kind: "tracking", icon: Radar, label: `Tracking · ${value.tracking.resolution.toUpperCase()} · ${value.tracking.active_node_ids.length} nodes` }] : []),
    ...(value?.intrinsic.map((session) => ({ kind: "intrinsic", icon: Activity, label: `Intrinsic · node ${session.node_id} · ${session.phase} · ${session.recorded}/${session.target_frames}` })) ?? []),
    ...(value?.recording.active ? [{ kind: "recording", icon: Disc3, label: `Recording · ${value.recording.source ?? "unknown"} · ${value.recording.recorded} samples${value.recording.dropped ? ` · ${value.recording.dropped} dropped` : ""}` }] : []),
    ...(value?.operations.filter((operation) => operation.phase === "running").map((operation) => ({ kind: operation.kind, icon: Activity, label: `${operation.kind.replaceAll("-", " ")} · ${String(operation.progress.message ?? operation.phase)}` })) ?? []),
  ];
  if (!activities.length) return null;

  return <aside aria-label="Active system operations" className="fixed bottom-0 left-56 right-0 z-50 border-t border-border bg-card/95 px-4 py-2 shadow-2xl backdrop-blur">
    <div className="flex items-center gap-3 overflow-x-auto">
      <span className="shrink-0 text-xs font-semibold uppercase tracking-wide text-muted-foreground">System active</span>
      {activities.map(({ kind, icon: Icon, label }, index) => <div key={`${kind}-${index}`} className="flex shrink-0 items-center gap-2 rounded-lg border bg-background px-3 py-1.5 text-xs">
        <Icon className="h-3.5 w-3.5 text-green-400" />
        <span>{label}</span>
        <Button size="icon" variant="ghost" className="h-6 w-6 text-red-400" aria-label={`Stop ${label}`} disabled={stop.isPending} onClick={() => stop.mutate(kind)}><CircleStop className="h-3.5 w-3.5" /></Button>
      </div>)}
    </div>
    {stop.error && <p className="mt-1 text-xs text-red-400">{stop.error.message}</p>}
  </aside>;
}
