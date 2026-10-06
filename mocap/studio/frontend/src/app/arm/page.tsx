"use client";

/* Robot arm: connect, calibrate the 9-LED model against the IR rig, watch the
 * arm's pose from IR beside what the controller reports, then hold a fixed
 * pen distance from a single tracked dot. All state is server-side (`arm` WS
 * event); this page renders it and posts commands, so it works the same
 * docked or popped out (`?window=1`). */
import { lazy, Suspense, useState } from "react";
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
import { residualColor } from "./arm-scene";

const ArmScene = lazy(() => import("./arm-scene").then((x) => ({ default: x.ArmScene })));
const mm = (v: number | null | undefined, d = 1) => (v == null || !Number.isFinite(v) ? "—" : `${v.toFixed(d)} mm`);
const xyz = (p: number[] | null | undefined) => (p ? p.map((v) => v.toFixed(0)).join(", ") : "—");
const POPPED = new URLSearchParams(location.search).has("window");
/** Joint error colour: green < 0.5°, amber < 2°, red beyond. */
const degColor = (d: number | null | undefined) => d == null ? "text-muted-foreground" : Math.abs(d) < 0.5 ? "text-emerald-400" : Math.abs(d) < 2 ? "text-amber-400" : "text-red-400";
const LINK_LABEL = { base: "base", upper: "upper arm", fore: "forearm", tool: "pen clip" } as const;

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
  const cal = s?.calibration;
  const setFollow = (k: keyof ArmConfig["follow"], v: number) => cfg && setDraft({ ...cfg, follow: { ...cfg.follow, [k]: v } });
  const holdErr = f && cfg ? f.distance_mm - cfg.follow.distance_mm : null;
  const seen = s?.leds.filter((l) => l.seen).length ?? 0;
  const progress = s?.calibration_progress;

  return <div className="flex flex-col gap-3 xl:h-full xl:min-h-0">
    <PageHeader title="Arm" description="Dobot Magician tracked by its 9 IR LEDs: calibrate once, compare the IR pose with the controller's, then the pen holds a fixed distance from a moving dot.">
      {!POPPED && <Button variant="outline" size="sm" onClick={() => window.open("/arm?window=1", "_blank", "width=1400,height=900")}><ExternalLink /> Open in window</Button>}
      {rec.data?.recording
        ? <Button variant="outline" size="sm" onClick={() => run.mutate(api.stopRecording)} title={rec.data.path ?? undefined}><Square className="text-red-500" /> Stop recording · {rec.data.recorded}</Button>
        : <Button variant="outline" size="sm" onClick={() => run.mutate(() => api.startRecording("tracking", "arm"))} title="Reported and IR joints, both skeletons, the 9 LEDs, pen, commands, all IR tracks: one .rrd"><Circle className="fill-red-500 text-red-500" /> Record</Button>}
      <Button size="lg" className="bg-red-600 px-5 font-bold text-white hover:bg-red-500" onClick={() => run.mutate(api.armStop)} disabled={!connected} aria-label="Emergency stop"><OctagonX /> STOP</Button>
    </PageHeader>

    {(s?.error || run.error) && <p role="alert" className="rounded-md bg-destructive/10 px-3 py-2 text-sm text-destructive">{s?.error ?? String(run.error)}</p>}
    {!wsConnected && <p className="text-sm text-amber-400">Server connection lost — status is stale.</p>}

    <div className="grid gap-3 lg:grid-cols-2 xl:min-h-0 xl:flex-1 xl:grid-cols-[minmax(0,1fr)_minmax(0,1.35fr)_minmax(0,1fr)]">
      {/* Column 1: connection, pose, joints IR vs reported */}
      <div className="flex min-h-0 min-w-0 flex-col gap-3 xl:overflow-y-auto">
        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Connection</p>
            {s?.sim_leds && <Badge variant="outline" className="border-amber-400/40 text-amber-400" title="LEDs rendered from the simulated arm (noise + dropouts), not seen by the cameras">simulated LEDs</Badge>}
          </div>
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
            <Stat label="Controller xyz (mm)" value={xyz(s?.pose?.xyz)} />
            <Stat label="Base frame" value={s?.base_source ?? "—"} className={s?.base_source === "calibration" ? "text-emerald-400" : s?.base_source === "none" ? "text-red-400" : "text-amber-400"} />
            <Stat label="IR drift (pen)" value={mm(Math.hypot(...(s?.drift_mm ?? [NaN])))} />
          </div>
          <Button size="sm" variant="outline" className="self-start" disabled={!connected || busy} onClick={() => run.mutate(api.armHome)}>Home</Button>
        </Card>

        <Card className="shrink-0 gap-2 p-4">
          <div className="flex items-baseline justify-between"><p className="text-sm font-semibold">Joints</p><span className="text-xs text-muted-foreground">IR fit rms {mm(s?.ir?.rms_mm, 2)}</span></div>
          <table className="w-full text-sm tabular-nums">
            <thead><tr className="text-xs text-muted-foreground"><th className="text-left font-normal">joint</th><th className="text-right font-normal">reported °</th><th className="text-right font-normal">IR °</th><th className="text-right font-normal">IR − rep °</th></tr></thead>
            <tbody>{["J1 base", "J2 upper", "J3 fore"].map((label, k) => {
              const err = s?.ir?.joint_err_deg[k];
              return <tr key={label} className="border-t border-border/40">
                <td className="py-1 text-xs text-muted-foreground">{label}</td>
                <td className="text-right">{s?.pose ? s.pose.joints[k].toFixed(2) : "—"}</td>
                <td className="text-right">{s?.ir ? s.ir.joints[k].toFixed(2) : "—"}</td>
                <td className={`text-right font-semibold ${degColor(err)}`}>{err == null ? "—" : `${err >= 0 ? "+" : ""}${err.toFixed(2)}`}</td>
              </tr>;
            })}</tbody>
          </table>
          <p className="text-xs text-muted-foreground">IR joints: the 6 arm LEDs alone, fitted along the J1-J3 chain · <span className="whitespace-nowrap"><span className="text-emerald-400">&lt;0.5°</span> / <span className="text-amber-400">&lt;2°</span> / <span className="text-red-400">≥2°</span></span></p>
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Calibration <span className="font-normal text-muted-foreground">base + 9 LED offsets</span></p>
            <Button size="sm" disabled={!connected || busy} onClick={() => run.mutate(api.armCalibrate)}>{cal ? "Recalibrate" : "Calibrate"}</Button>
          </div>
          <ol className="grid grid-cols-3 gap-1 text-center text-xs">
            {([["1 Base", s?.base_source !== "none", false], ["2 Stops", !!cal && !progress, !!progress], ["3 Solve", !!cal && !progress, false]] as const).map(([label, done, active], i) =>
              <li key={i} className={`whitespace-nowrap rounded px-1 py-1 ${active ? "bg-blue-500/25 font-semibold text-blue-200 ring-1 ring-blue-400/50" : done ? "bg-emerald-500/15 text-emerald-300" : "bg-muted text-muted-foreground"}`}>{done && !active ? "✓ " : ""}{label}</li>)}
          </ol>
          {progress
            ? <div className="space-y-1">
                <div className="h-2 overflow-hidden rounded bg-muted"><div className="h-full bg-blue-500 transition-all" style={{ width: `${(100 * progress[0]) / progress[1]}%` }} /></div>
                <p className="text-xs tabular-nums text-muted-foreground">stop {progress[0]}/{progress[1]} · {progress[2]} captured · LEDs now {seen}/9</p>
              </div>
            : <div className="grid grid-cols-3 gap-3">
                <Stat label="RMS" value={mm(cal?.rms_mm, 2)} className={cal ? (cal.rms_mm < 2 ? "text-emerald-400" : cal.rms_mm < 5 ? "text-amber-400" : "text-red-400") : undefined} />
                <Stat label="Max" value={mm(cal?.max_mm, 2)} className={cal ? (cal.max_mm < 2 ? "text-emerald-400" : cal.max_mm < 5 ? "text-amber-400" : "text-red-400") : undefined} />
                <Stat label="Stops" value={cal ? `${cal.points}/12` : "—"} className={cal && cal.points < 12 ? "text-amber-400" : undefined} />
              </div>}
          <p className="text-xs text-muted-foreground">{progress ? "Recording stops: the arm moves on its own. STOP aborts; the previous calibration stays until this one solves." : cal ? `Frozen: IR tracking uses these offsets until you recalibrate.${cal.points < 12 ? ` ${12 - cal.points} stop(s) saw too few frames and were skipped.` : ""}` : "Needs B1-B3 in view. The arm visits 12 stops; at each it averages the LEDs, then solves the base frame and all 9 LED positions."}</p>
        </Card>

      </div>

      {/* Column 2: 3D */}
      <Card className="relative min-h-[520px] gap-0 overflow-hidden p-0 lg:col-span-2 xl:col-span-1 xl:min-h-0">
        <div className="pointer-events-none absolute inset-x-3 top-2 z-10 flex flex-wrap gap-x-3 gap-y-0.5 text-xs">
          <span className="text-blue-400">▬ reported joints</span><span className="text-emerald-400">━ IR joints</span><span className="text-emerald-400">■ LED seen</span><span className="text-red-400">○ LED missing</span>
          {s?.pen_ir && <span className="text-fuchsia-400">◇ pen</span>}{s?.target && <span className="text-pink-400">● target</span>}
          {cfg && <span className="text-red-400">┅ no-go: pen ≥ {(cfg.workspace.no_go_z_mm + 138).toFixed(0)} mm within {cfg.workspace.no_go_r_mm.toFixed(0)} mm of J1</span>}
        </div>
        <div className="absolute inset-0">{s && <Suspense fallback={null}><ArmScene s={s} /></Suspense>}</div>
      </Card>

      {/* Column 3: LEDs, follow */}
      <div className="flex min-h-0 min-w-0 flex-col gap-3 xl:overflow-y-auto">
        <Card className="shrink-0 gap-2 p-4">
          <div className="flex items-baseline justify-between"><p className="text-sm font-semibold">LEDs</p>
            <span className={`text-sm font-semibold tabular-nums ${seen === 9 ? "text-emerald-400" : seen >= 6 ? "text-amber-400" : "text-red-400"}`}>{seen}/9 seen</span></div>
          <table className="w-full text-sm tabular-nums">
            <thead><tr className="text-xs text-muted-foreground"><th className="text-left font-normal">LED</th><th className="text-left font-normal">link</th>{!s?.sim_leds && <th className="text-right font-normal">track</th>}<th className="text-right font-normal">now mm</th><th className="text-right font-normal">cal mm</th></tr></thead>
            <tbody>{(s?.leds ?? []).map((l) => <tr key={l.name} className="border-t border-border/40">
              <td className="py-0.5"><span className={`mr-1.5 inline-block size-2 rounded-full ${l.seen ? "bg-emerald-400" : "bg-red-500"}`} />{l.name}{!l.seen && <span className="ml-1 text-xs text-red-400">missing</span>}</td>
              <td className="text-xs text-muted-foreground">{LINK_LABEL[l.link]}</td>
              {!s?.sim_leds && <td className="text-right text-xs text-muted-foreground">{l.track_id != null ? `#${l.track_id}` : "—"}</td>}
              <td className="text-right font-semibold" style={{ color: residualColor(l.err_mm) }}>{l.err_mm == null ? "—" : l.err_mm.toFixed(2)}</td>
              <td className="text-right" style={{ color: residualColor(l.cal_rms_mm) }}>{l.cal_rms_mm == null ? "—" : l.cal_rms_mm.toFixed(2)}</td>
            </tr>)}</tbody>
          </table>
          <p className="text-xs text-muted-foreground">now = |model − seen| this frame · cal = calibration RMS · <span className="whitespace-nowrap"><span className="text-emerald-400">&lt;2</span> / <span className="text-amber-400">&lt;5</span> / <span className="text-red-400">≥5</span> mm</span></p>
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between">
            <p className="text-sm font-semibold">Follow <span className="font-normal text-muted-foreground">pen = T1/T2 midpoint</span></p>
            {s?.mode === "following"
              ? <Button size="sm" variant="secondary" onClick={() => run.mutate(() => api.armFollow(false))}>Stop following</Button>
              : <Button size="sm" disabled={!connected || !cal || busy} title={s?.pen_ir ? undefined : "Pen not seen by IR right now (T1/T2): following still runs on the reported joints, IR drift correction pauses"} onClick={() => run.mutate(() => api.armFollow(true))}>Start following</Button>}
          </div>
          {s?.mode !== "following" && <p className="text-xs text-muted-foreground">{cal ? "Idle. Start to hold the pen at the set distance from the nearest free dot; it stops if the dot is lost." : "Calibrate first."}</p>}
          <div className="grid grid-cols-3 gap-3">
            <Stat label="Target dot" value={s?.target_id != null ? `#${s.target_id}` : s?.target_lost ? "lost · stopped" : "—"} className={s?.target_lost ? "text-red-400" : undefined} />
            <Stat label="Distance" value={mm(f?.distance_mm)} warning={f?.clamped ? "clamped" : null} />
            <Stat label="Hold error" value={holdErr == null ? "—" : `${holdErr >= 0 ? "+" : ""}${holdErr.toFixed(1)} mm`} className={holdErr == null ? undefined : Math.abs(holdErr) > 10 ? "text-amber-400" : "text-emerald-400"} />
          </div>
          {cfg && <div className="space-y-2">
            <SliderField label="Hold distance" unit="mm" min={40} max={250} step={5} value={cfg.follow.distance_mm} onChange={(v) => setFollow("distance_mm", v)} />
            <SliderField label="Max step / tick" unit="mm" min={2} max={40} step={1} value={cfg.follow.max_step_mm} onChange={(v) => setFollow("max_step_mm", v)} />
            <SliderField label="Gain" min={0.1} max={1} step={0.05} value={cfg.follow.gain} onChange={(v) => setFollow("gain", v)} />
            {draft && <div className="flex gap-2">
              <Button size="sm" onClick={() => run.mutate(() => api.armConfig(draft).then(() => setDraft(null)))}>Apply</Button>
              <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>Discard</Button>
            </div>}
          </div>}
          {cfg && <p className="text-xs text-muted-foreground">No-go: pen stays ≥ {(cfg.workspace.no_go_z_mm + 138).toFixed(0)} mm above the table within {cfg.workspace.no_go_r_mm.toFixed(0)} mm of J1 (base rim).</p>}
        </Card>
      </div>
    </div>
  </div>;
}
