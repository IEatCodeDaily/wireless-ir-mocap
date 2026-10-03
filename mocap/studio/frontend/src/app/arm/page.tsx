"use client";

/* Robot arm: connect, calibrate against the IR rig, then hold a fixed
 * distance from a single tracked dot. All state is server-side (`arm` WS
 * event); this page only renders it and posts commands, so it works the same
 * docked in the main window or popped out into its own (`?window=1`). */
import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Circle, ExternalLink, OctagonX, Square } from "lucide-react";
import { api, type ArmConfig, type ArmStatus } from "@/lib/api";
import { useStore } from "@/lib/store";
import { PageHeader } from "@/components/page-header";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { NativeSelect } from "@/components/ui/native-select";
import { Stat } from "@/components/stat";
import { SliderField } from "@/components/slider-field";

const mm = (v: number | null | undefined, d = 1) => (v == null || !Number.isFinite(v) ? "—" : `${v.toFixed(d)} mm`);
const xyz = (p: number[] | null | undefined) => (p ? p.map((v) => v.toFixed(0)).join(", ") : "—");
const POPPED = new URLSearchParams(location.search).has("window");

export default function ArmPage() {
  const status = useQuery({ queryKey: ["arm"], queryFn: api.arm, staleTime: Infinity });
  const ports = useQuery({ queryKey: ["arm-ports"], queryFn: api.armPorts });
  const wsConnected = useStore((s) => s.wsConnected);
  const [port, setPort] = useState("");
  const [draft, setDraft] = useState<ArmConfig | null>(null);
  const rec = useQuery({ queryKey: ["arm-recording"], queryFn: api.recordingStatus, refetchInterval: 1000 });
  const run = useMutation({ mutationFn: (f: () => Promise<unknown>) => f(), onSettled: () => rec.refetch() });
  const s: ArmStatus | undefined = status.data;
  const cfg = draft ?? s?.config;
  const connected = !!s?.connected;
  const busy = s?.mode !== "idle";
  const chosen = port || ports.data?.find((p) => p.likely_dobot)?.name || ports.data?.[0]?.name || "";
  const f = s?.follow;
  const setFollow = (k: keyof ArmConfig["follow"], v: number) => cfg && setDraft({ ...cfg, follow: { ...cfg.follow, [k]: v } });
  const holdErr = f && cfg ? f.distance_mm - cfg.follow.distance_mm : null;

  return <div className="flex flex-col gap-4">
    <PageHeader title="Arm" description="Robot arm driven by the IR rig: calibrate once, then the tool holds a fixed distance from a moving dot.">
      {!POPPED && <Button variant="outline" size="sm" onClick={() => window.open("/arm?window=1", "_blank", "width=1100,height=760")}><ExternalLink /> Open in window</Button>}
      {rec.data?.recording
        ? <Button variant="outline" size="sm" onClick={() => run.mutate(api.stopRecording)} title={rec.data.path ?? undefined}><Square className="text-red-500" /> Stop recording · {rec.data.recorded}</Button>
        : <Button variant="outline" size="sm" onClick={() => run.mutate(() => api.startRecording("tracking", "arm"))} title="Arm joints, commanded and IR-measured tool, every link body, all IR tracks: one .rrd"><Circle className="fill-red-500 text-red-500" /> Record</Button>}
      <Button size="lg" className="bg-red-600 px-5 font-bold text-white hover:bg-red-500" onClick={() => run.mutate(api.armStop)} disabled={!connected} aria-label="Emergency stop"><OctagonX /> STOP</Button>
    </PageHeader>

    {(s?.error || run.error) && <p role="alert" className="rounded-md bg-destructive/10 px-3 py-2 text-sm text-destructive">{s?.error ?? String(run.error)}</p>}
    {!wsConnected && <p className="text-sm text-amber-400">Server connection lost — status is stale.</p>}

    <div className="grid gap-4 lg:grid-cols-3">
      <Card className="gap-3 p-4">
        <p className="text-sm font-semibold">Connection</p>
        {connected
          ? <div className="flex items-center justify-between"><Badge variant="secondary">{s?.connected}</Badge>
              <Button size="sm" variant="outline" onClick={() => run.mutate(api.armDisconnect)}>Disconnect</Button></div>
          : <div className="flex flex-wrap items-center gap-2">
              <NativeSelect value={chosen} onChange={(e) => setPort(e.target.value)} aria-label="Serial port" className="min-w-36">
                {ports.data?.length ? ports.data.map((p) => <option key={p.name} value={p.name}>{p.name}{p.likely_dobot ? " · Dobot?" : ""}</option>) : <option value="">no USB serial ports</option>}
              </NativeSelect>
              <Button size="sm" onClick={() => run.mutate(() => api.armConnect("dobot", chosen))} disabled={!chosen}>Connect Dobot</Button>
              <Button size="sm" variant="outline" onClick={() => run.mutate(() => api.armConnect("sim"))}>Simulator</Button>
              <Button size="sm" variant="ghost" onClick={() => ports.refetch()}>Rescan</Button>
            </div>}
        <div className="grid grid-cols-2 gap-3">
          <Stat label="Mode" value={s?.mode ?? "—"} warning={s?.alarm ? "controller alarm" : null} />
          <Stat label="Tool (robot mm)" value={xyz(s?.pose?.xyz)} />
          <Stat label="Joints °" value={s?.pose ? s.pose.joints.slice(0, 3).map((j) => j.toFixed(1)).join(" / ") : "—"} />
          <Stat label="IR drift" value={mm(Math.hypot(...(s?.drift_mm ?? [NaN])))} />
        </div>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" disabled={!connected || busy} onClick={() => run.mutate(api.armHome)}>Home</Button>
        </div>
      </Card>

      <Card className="gap-3 p-4">
        <p className="text-sm font-semibold">Calibration <span className="font-normal text-muted-foreground">arm ↔ IR world</span></p>
        <p className="text-xs text-muted-foreground">Needs tracking running and the end-effector rigid body <code>{cfg?.ee_body}</code> defined under Tracking › Objects. The arm visits 12 points; at each it averages the body pose.</p>
        {s?.calibration_progress
          ? <Stat label="Progress" value={`stop ${s.calibration_progress[0]}/${s.calibration_progress[1]} · ${s.calibration_progress[2]} captured`} />
          : <div className="grid grid-cols-3 gap-3">
              <Stat label="RMS" value={mm(s?.calibration?.rms_mm, 2)} className={s?.calibration && s.calibration.rms_mm > 5 ? "text-amber-400" : undefined} />
              <Stat label="Max" value={mm(s?.calibration?.max_mm, 2)} />
              <Stat label="Points" value={s?.calibration?.points ?? "—"} />
            </div>}
        <p className="text-xs text-muted-foreground">The RMS is the IR system's accuracy measured against the arm.</p>
        <Button size="sm" disabled={!connected || busy} onClick={() => run.mutate(api.armCalibrate)}>{s?.calibration ? "Recalibrate" : "Calibrate"}</Button>
      </Card>

      <Card className="gap-3 p-4">
        <div className="flex items-center justify-between">
          <p className="text-sm font-semibold">Follow</p>
          {s?.mode === "following"
            ? <Button size="sm" variant="secondary" onClick={() => run.mutate(() => api.armFollow(false))}>Stop following</Button>
            : <Button size="sm" disabled={!connected || !s?.calibration || busy} onClick={() => run.mutate(() => api.armFollow(true))}>Start following</Button>}
        </div>
        <div className="grid grid-cols-2 gap-3">
          <Stat label="Target dot" value={s?.target_id != null ? `#${s.target_id}` : s?.mode === "following" ? "lost — holding" : "—"} warning={f?.clamped ? "out of reach" : null} />
          <Stat label="Distance" value={mm(f?.distance_mm)} size="lg" />
          <Stat label="Hold error" value={holdErr == null ? "—" : `${holdErr >= 0 ? "+" : ""}${holdErr.toFixed(1)} mm`} className={holdErr == null ? undefined : Math.abs(holdErr) > 10 ? "text-amber-400" : "text-emerald-400"} />
          <Stat label="Tool by IR" value={s?.ee_ir ? "seen" : "not seen"} className={s?.ee_ir ? "text-emerald-400" : "text-muted-foreground"} />
        </div>
        {cfg && <div className="space-y-2">
          <SliderField label="Hold distance" unit="mm" min={40} max={250} step={5} value={cfg.follow.distance_mm} onChange={(v) => setFollow("distance_mm", v)} />
          <SliderField label="Max step / tick" unit="mm" min={2} max={40} step={1} value={cfg.follow.max_step_mm} onChange={(v) => setFollow("max_step_mm", v)} />
          <SliderField label="Gain" min={0.1} max={1} step={0.05} value={cfg.follow.gain} onChange={(v) => setFollow("gain", v)} />
          <SliderField label="Deadband" unit="mm" min={0} max={10} step={0.5} value={cfg.follow.deadband_mm} onChange={(v) => setFollow("deadband_mm", v)} />
          {draft && <div className="flex gap-2">
            <Button size="sm" onClick={() => run.mutate(() => api.armConfig(draft).then(() => setDraft(null)))}>Apply</Button>
            <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>Discard</Button>
          </div>}
        </div>}
      </Card>
    </div>
  </div>;
}
