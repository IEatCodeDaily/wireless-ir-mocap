"use client";

import { useEffect, useState } from "react";
import { Link } from "@tanstack/react-router";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";

type Status = {
  recording: boolean;
  source: string | null;
  path: string | null;
  recorded: number;
  dropped: number;
};

/**
 * Record-to-Rerun toggle.
 *
 * Recording taps the hub at RECEIVE time, so it captures every node that is
 * sending - including nodes no preview is subscribed to. That is why the frame
 * count here can exceed what the preview tiles show, and why it is reported
 * separately rather than inferred from the visible stream.
 *
 * `dropped` is always visible while recording: a recorder that hides dropped
 * frames is worse than no recorder, because the gap only surfaces later when
 * the data is being analysed.
 */
export function RecordToggle({ source }: { source: "preview" | "intrinsic" | "extrinsic" | "tracking" }) {
  /* Recorder state rides in the pushed system_status snapshot. */
  const queryClient = useQueryClient();
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const recorder = system.data?.recording;
  const [stoppedPath, setStoppedPath] = useState<string | null>(null);
  const status: Status | null = recorder
    ? { recording: recorder.active, source: recorder.source, path: recorder.path ?? stoppedPath, recorded: recorder.recorded, dropped: recorder.dropped }
    : null;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [label, setLabel] = useState("");
  const refresh = () => queryClient.invalidateQueries({ queryKey: ["system-status"] });

  const toggle = async () => {
    setBusy(true);
    setError(null);
    try {
      if (status?.recording) {
        const done = await api.stopRecording();
        setStoppedPath(done.path);
      } else {
        await api.startRecording(source, label.trim() || undefined);
      }
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const active = status?.recording ?? false;
  /* Elapsed is local: the recorder reports no start time. Started from the
   * first active snapshot this page saw, so a reload mid-recording under-counts. */
  const [since, setSince] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!active) { setSince(null); return; }
    setSince((previous) => previous ?? Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [active]);
  const elapsed = since === null ? 0 : Math.max(0, Math.floor((now - since) / 1000));
  const savedName = status?.path?.split(/[\\/]/).pop();
  /* Another surface may hold the recorder: only one recording runs at a time,
   * so show that rather than offering a button that will fail. */
  const heldByOther = active && status?.source != null && !status.source.startsWith(source);

  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="flex items-center gap-2">
        <Button
          variant={active ? "destructive" : "outline"}
          onClick={() => void toggle()}
          disabled={busy || heldByOther}
          aria-label={active ? "Stop Rerun recording" : "Start Rerun recording"}
        >
          <span
            aria-hidden
            className={`inline-block size-2 rounded-full ${active ? "bg-white motion-safe:animate-pulse" : "bg-red-500"}`}
          />
          {active ? "Stop recording" : "Record to Rerun"}
        </Button>
        {!active && (
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="label (optional)"
            aria-label="Recording label"
            className="h-8 w-32 rounded-md border border-input bg-background px-2 text-xs"
          />
        )}
        {active && (
          <span className="text-xs tabular-nums text-muted-foreground" aria-live="off">
            <span className="font-semibold text-foreground">{Math.floor(elapsed / 60)}:{String(elapsed % 60).padStart(2, "0")}</span> · {status?.recorded ?? 0} frames
            {(status?.dropped ?? 0) > 0 && (
              <span className="ml-1 text-amber-500">· {status?.dropped} dropped</span>
            )}
          </span>
        )}
      </div>
      {heldByOther && (
        <p className="text-xs text-amber-500">
          recording held by “{status?.source}” — stop it there first
        </p>
      )}
      {savedName && !active && (
        <p className="flex min-w-0 max-w-80 gap-1 text-xs text-muted-foreground">
          <span className="shrink-0">saved</span>
          <span className="min-w-0 truncate font-mono" title={status!.path!}>{savedName}</span>
          <Link to="/recordings" search={{ open: savedName }} className="shrink-0 text-foreground underline-offset-2 hover:underline">Open</Link>
        </p>
      )}
      {error && <p className="text-xs text-red-400">{error}</p>}
    </div>
  );
}
