"use client";

/* Robot arm control: connect, move the tool anywhere it can reach (jog or
 * typed point, robot or IR-world frame), calibrate it against the
 * end-effector body the cameras track, then hold a fixed distance from a
 * chosen dot. All state is server-side (`arm` WS event); this page renders
 * it and posts commands, so it works the same docked or popped out
 * (`?window=1`). */
import { lazy, Suspense, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Circle, ExternalLink, House, OctagonX, Square } from "lucide-react";
import { api, type ArmConfig, type ArmStatus, type V3 } from "@/lib/api";
import { useStore } from "@/lib/store";
import { PageHeader } from "@/components/page-header";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { NativeSelect } from "@/components/ui/native-select";
import { Input } from "@/components/ui/input";
import { Segmented } from "@/components/segmented";
import { Stat } from "@/components/stat";
import { SliderField } from "@/components/slider-field";
import { residualColor } from "./arm-scene";
import { reachable, toolOffset } from "./reach";
import { ReachPad } from "./reach-pad";

const ArmScene = lazy(() => import("./arm-scene").then((x) => ({ default: x.ArmScene })));
const mm = (v: number | null | undefined, d = 1) => (v == null || !Number.isFinite(v) ? "—" : `${v.toFixed(d)} mm`);
const xyz = (p: number[] | null | undefined) => (p ? p.map((v) => v.toFixed(0)).join(", ") : "—");
const POPPED = new URLSearchParams(location.search).has("window");
const TABLE_Z = -138; // robot frame, mm (arm.rs TABLE_Z_MM)
const STEPS = [1, 5, 20] as const;

export default function ArmPage() {
  const status = useQuery({ queryKey: ["arm"], queryFn: api.arm, staleTime: Infinity });
  const ports = useQuery({ queryKey: ["arm-ports"], queryFn: api.armPorts });
  const bodies = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies });
  const wsConnected = useStore((s) => s.wsConnected);
  const [port, setPort] = useState("");
  const [draft, setDraft] = useState<ArmConfig | null>(null);
  const [step, setStep] = useState<(typeof STEPS)[number]>(5);
  const [frame, setFrame] = useState<"robot" | "world">("robot");
  const [goal, setGoal] = useState<string[] | null>(null);
  const [pick, setPick] = useState<number | null>(null);
  const rec = useQuery({ queryKey: ["arm-recording"], queryFn: api.recordingStatus, refetchInterval: 1000 });
  const run = useMutation({ mutationFn: (f: () => Promise<unknown>) => f(), onSettled: () => rec.refetch() });
  const s: ArmStatus | undefined = status.data;
  const cfg = draft ?? s?.config;
  const connected = !!s?.connected;
  const busy = s?.mode === "calibrating" || s?.mode === "following";
  const chosen = port || ports.data?.find((p) => p.likely_dobot)?.name || ports.data?.[0]?.name || "";
  const f = s?.follow;
  const cal = s?.calibration;
  const setFollow = (k: keyof ArmConfig["follow"], v: number) => cfg && setDraft({ ...cfg, follow: { ...cfg.follow, [k]: v } });
  const holdErr = f && cfg ? f.distance_mm - cfg.follow.distance_mm : null;
  const progress = s?.calibration_progress;
  const tool = toolOffset(s?.pose ?? null);
  // Typed goal: starts at the current tool point in the chosen frame.
  const here = frame === "world" ? s?.ee_reported_world : s?.pose?.xyz;
  const fields = goal ?? (here ? here.map((v) => v.toFixed(0)) : ["", "", ""]);
  const goalP = fields.map(Number) as V3;
  const goalOk = fields.every((v) => v !== "" && Number.isFinite(Number(v)));
  const why = !goalOk ? "enter x, y, z" : frame === "robot" && cfg ? reachable(goalP, cfg.workspace, tool) : null;
  // Jog target, and why it can't go there (same check as Go): an unreachable jog is disabled, never sent.
  const jogTo = (axis: number, sign: number): V3 | null => {
    if (!s?.pose) return null;
    const p = [...s.pose.xyz] as V3;
    p[axis] += sign * step;
    return p;
  };
  const jogWhy = (axis: number, sign: number) => { const p = jogTo(axis, sign); return p && cfg ? reachable(p, cfg.workspace, tool) : null; };
  const jog = (axis: number, sign: number) => { const p = jogTo(axis, sign); if (p) run.mutate(() => api.armMove(p)); };
  const lost = !!s?.pose && !!cfg && !!reachable(s.pose.xyz, cfg.workspace, tool);
  // Until a Home finishes the arm's joint angles are unknown: every motion control but Home is off.
  const unhomed = connected && s?.homed === false; // absent = a server without the guard: don't lock the UI
  const picked = pick != null && s?.candidates.some((c) => c.id === pick) ? pick : null;

  return <div className="flex flex-col gap-3 2xl:h-full 2xl:min-h-0">
    <PageHeader title="Arm" description="Dobot Magician: move the tool anywhere it can reach, calibrate it against the end-effector body the cameras track, then hold a fixed distance from a chosen dot.">
      {!POPPED && <Button variant="outline" size="sm" onClick={() => window.open("/arm?window=1", "_blank", "width=1400,height=900")}><ExternalLink /> Open in window</Button>}
      {rec.data?.recording
        ? <Button variant="outline" size="sm" onClick={() => run.mutate(api.stopRecording)} title={rec.data.path ?? undefined}><Square className="text-red-500" /> Stop recording · {rec.data.recorded}</Button>
        : <Button variant="outline" size="sm" onClick={() => run.mutate(() => api.startRecording("tracking", "arm"))} title="Reported joints and tool, IR tool, target and distance, commands, all IR tracks: one .rrd"><Circle className="fill-red-500 text-red-500" /> Record</Button>}
      <Button size="lg" className="bg-red-600 px-5 font-bold text-white hover:bg-red-500" onClick={() => run.mutate(api.armStop)} disabled={!connected} aria-label="Emergency stop"><OctagonX /> STOP</Button>
    </PageHeader>

    {/* Floating, so an error appearing or clearing never moves the page. */}
    {(s?.error || run.error) && <p role="alert" className="pointer-events-none fixed bottom-4 left-1/2 z-50 max-w-[min(40rem,90vw)] -translate-x-1/2 rounded-md border border-destructive/40 bg-background/95 px-3 py-2 text-sm text-destructive shadow-lg">{s?.error ?? String(run.error)}</p>}
    {!wsConnected && <p className="text-sm text-amber-400">Server connection lost — status is stale.</p>}

    {/* < 2xl: controls stacked left, 3D spanning both rows right. 2xl: three columns, one screen. */}
    <div className="grid gap-3 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] 2xl:min-h-0 2xl:flex-1 2xl:grid-cols-[minmax(0,1fr)_minmax(0,1.35fr)_minmax(0,1fr)]">
      {/* Column 1: connection, move */}
      <div className="flex min-h-0 min-w-0 flex-col gap-3 2xl:overflow-y-auto">
        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Connection</p>
            {s?.sim_ee && <Badge variant="outline" className="border-amber-400/40 text-amber-400" title="End-effector body and the demo dot come from the simulator, not the cameras">simulated IR</Badge>}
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
          <div className="grid grid-cols-3 gap-2 rounded-md bg-muted/40 p-2 text-center">
            {["X", "Y", "Z"].map((a, k) => <div key={a}><p className="text-xs text-muted-foreground">Robot {a}</p>
              <p className="text-xl font-semibold tabular-nums">{s?.pose ? s.pose.xyz[k].toFixed(1) : "—"}</p></div>)}
          </div>
          <div className="grid grid-cols-2 gap-3">
            <Stat label="Mode" value={s?.mode ?? "—"} warning={s?.alarm ? "controller alarm" : null} className={s?.mode === "moving" ? "text-amber-300" : undefined} />
            <Stat label="Joints J1 / J2 / J3 (°)" value={s?.pose ? s.pose.joints.slice(0, 3).map((v) => v.toFixed(1)).join(" / ") : "—"} />
            <Stat label="Tool xyz, world (mm)" value={xyz(s?.ee_reported_world)} />
          </div>
          {unhomed
            ? <p className="rounded-md bg-amber-400/10 px-2 py-1.5 text-xs text-amber-300">Press <b>Home</b> before moving: until the arm homes, its joint angles aren't known and the reach limits can't protect it.</p>
            : connected && lost && <p className="rounded-md bg-amber-400/10 px-2 py-1.5 text-xs text-amber-300">The arm is outside its workspace ({reachable(s!.pose!.xyz, cfg!.workspace, tool)}), so no move can start from here. Press <b>Home</b> first.</p>}
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Move</p>
            <Button size="sm" variant={unhomed ? "default" : "outline"} disabled={!connected || busy} onClick={() => run.mutate(api.armHome)}><House /> Home</Button>
          </div>
          {cfg && <ReachPad pose={s?.pose?.xyz ?? null} goal={s?.goal ?? null} ws={cfg.workspace} tool={tool} disabled={!connected || busy || lost || unhomed}
            onMove={(p) => run.mutate(() => api.armMove(p))} />}
          <div className="flex items-center justify-between gap-2 border-t border-border/50 pt-3">
            <span className="text-xs text-muted-foreground">Jog step</span>
            <Segmented label="Jog step" size="sm" value={String(step)} onChange={(v) => setStep(Number(v) as (typeof STEPS)[number])} options={STEPS.map((v) => ({ value: String(v), label: `${v} mm` }))} />
          </div>
          <div className="grid grid-cols-3 gap-1.5">
            {(["X", "Y", "Z"] as const).map((a, k) => <div key={a} className="flex items-center gap-1">
              <Button size="sm" variant="outline" className="h-8 flex-1 px-0 tabular-nums" disabled={!connected || busy || unhomed || !!jogWhy(k, -1)} title={jogWhy(k, -1) ?? undefined} onClick={() => jog(k, -1)} aria-label={`${a} minus ${step} mm`}>−{a}</Button>
              <Button size="sm" variant="outline" className="h-8 flex-1 px-0 tabular-nums" disabled={!connected || busy || unhomed || !!jogWhy(k, 1)} title={jogWhy(k, 1) ?? undefined} onClick={() => jog(k, 1)} aria-label={`${a} plus ${step} mm`}>+{a}</Button>
            </div>)}
          </div>
          <div className="space-y-1.5 border-t border-border/50 pt-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs text-muted-foreground">Go to point</span>
              <Segmented label="Frame" size="sm" value={frame} onChange={(v) => { setFrame(v as "robot" | "world"); setGoal(null); }}
                options={[{ value: "robot", label: "robot" }, { value: "world", label: "IR world", disabled: !cal }]} />
            </div>
            <div className="grid grid-cols-[repeat(3,minmax(0,1fr))_auto] gap-1.5">
              {["x", "y", "z"].map((a, k) => <Input key={a} type="number" step="1" aria-label={`${frame} ${a} mm`} className="h-8 px-2 tabular-nums" value={fields[k]}
                onChange={(e) => setGoal(fields.map((v, i) => (i === k ? e.target.value : v)))} />)}
              <Button size="sm" className="h-8" disabled={!connected || busy || unhomed || !goalOk || !!why} onClick={() => run.mutate(() => api.armMove(goalP, frame).then(() => setGoal(null)))}>Go</Button>
            </div>
            <p className={`text-xs ${why ? "text-amber-400" : "text-muted-foreground"}`}>
              {why ?? (frame === "world" ? "IR world frame: the server converts through the calibration and refuses it if out of reach." : "Reachable. Robot frame: x forward, y left, z up, mm.")}
              {goal && <button className="ml-2 underline" onClick={() => setGoal(null)}>reset to here</button>}
            </p>
          </div>
          {cfg && <div className="border-t border-border/50 pt-3">
            <SliderField label="Speed" unit="%" min={5} max={100} step={5} value={cfg.speed_pct} onChange={(v) => setDraft({ ...cfg, speed_pct: v })} hint="next connect" />
          </div>}
          {cfg && <p className="text-xs text-muted-foreground">Reach: radius {cfg.workspace.r_min_mm}–{cfg.workspace.r_max_mm} mm, z {cfg.workspace.z_min_mm}–{cfg.workspace.z_max_mm} mm, yaw ±{cfg.workspace.yaw_max_deg}°, joint limits; no-go: ≥ {(cfg.workspace.no_go_z_mm - TABLE_Z).toFixed(0)} mm above the table within {cfg.workspace.no_go_r_mm} mm of J1.</p>}
        </Card>
      </div>

      {/* Column 2: 3D */}
      <Card className="relative min-h-[520px] gap-0 overflow-hidden p-0 lg:sticky lg:top-3 lg:row-span-2 lg:h-[calc(100dvh-11rem)] lg:min-h-0 lg:self-start 2xl:relative 2xl:top-0 2xl:row-span-1 2xl:h-full">
        <div className="pointer-events-none absolute inset-x-3 top-2 z-10 flex flex-wrap gap-x-3 gap-y-0.5 text-xs">
          <span className="text-blue-400">▬ arm (reported)</span>
          {s?.ee_ir && <span style={{ color: residualColor(s.ee_error_mm) }}>◇ tool by IR</span>}
          {s?.goal_view && <span className="text-yellow-400">○ move goal</span>}
          {cal && <span className="text-slate-300">● dots · click to pick</span>}
          {s?.target && <span className="text-pink-400">◌ held distance</span>}
          <span className="text-red-400">┅ no-go</span>
          {!cal && <span className="text-muted-foreground">robot frame until calibrated</span>}
        </div>
        <div className="absolute inset-0">{s && <Suspense fallback={null}><ArmScene s={s} pick={picked} onPick={setPick} /></Suspense>}</div>
      </Card>

      {/* Column 3: calibration, follow */}
      <div className="flex min-h-0 min-w-0 flex-col gap-3 2xl:overflow-y-auto">
        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Calibration</p>
            <Button size="sm" disabled={!connected || busy || unhomed || s?.mode === "moving"} onClick={() => run.mutate(api.armCalibrate)}>{cal ? "Recalibrate" : "Calibrate"}</Button>
          </div>
          {cfg && <label className="flex items-center gap-2 text-xs text-muted-foreground">End-effector body
            <NativeSelect className="h-7 min-w-0 flex-1 text-xs" value={cfg.ee_body} disabled={s?.sim_ee} onChange={(e) => setDraft({ ...cfg, ee_body: e.target.value })} aria-label="End-effector body" title="Rigid bodies from the Tracking page">
              {!bodies.data?.some((b) => b.name === cfg.ee_body) && <option value={cfg.ee_body}>{cfg.ee_body || "—"} (not registered)</option>}
              {bodies.data?.map((b) => <option key={b.name} value={b.name}>{b.name}{b.enabled ? "" : " (disabled)"}</option>)}
            </NativeSelect>
            <span className={`whitespace-nowrap font-semibold ${s?.ee_seen ? "text-emerald-400" : "text-red-400"}`}>{s?.ee_seen ? "● seen" : "○ not seen"}</span>
          </label>}
          <ol className="grid grid-cols-3 gap-1 text-center text-xs">
            {([["1 Stops", !!cal && !progress, !!progress], ["2 Solve", !!cal && !progress, false], ["3 Touch tip", !!cal?.tip_set, false]] as const).map(([label, done, active], i) =>
              <li key={i} className={`whitespace-nowrap rounded px-1 py-1 ${active ? "bg-blue-500/25 font-semibold text-blue-200 ring-1 ring-blue-400/50" : done ? "bg-emerald-500/15 text-emerald-300" : "bg-muted text-muted-foreground"}`}>{done && !active ? "✓ " : ""}{label}</li>)}
          </ol>
          {progress
            ? <div className="space-y-1">
                <div className="h-2 overflow-hidden rounded bg-muted"><div className="h-full bg-blue-500 transition-all" style={{ width: `${(100 * progress[0]) / progress[1]}%` }} /></div>
                <p className="text-xs tabular-nums text-muted-foreground">stop {progress[0]}/{progress[1]} · {progress[2]} captured · body {s?.ee_seen ? "seen" : "not seen"}</p>
              </div>
            : <div className="grid grid-cols-3 gap-3">
                <Stat label="RMS" value={mm(cal?.rms_mm, 2)} className={cal ? (cal.rms_mm < 2 ? "text-emerald-400" : cal.rms_mm < 5 ? "text-amber-400" : "text-red-400") : undefined} />
                <Stat label="IR vs reported" value={mm(s?.ee_error_mm, 1)} className={s?.ee_error_mm != null ? (s.ee_error_mm < 2 ? "text-emerald-400" : s.ee_error_mm < 5 ? "text-amber-400" : "text-red-400") : undefined} />
                <Stat label="Stops" value={cal ? String(cal.points) : "—"} />
              </div>}
          {cal && !progress && <div className="flex items-center gap-2 border-t border-border/50 pt-3">
            <Button size="sm" variant={cal.tip_set ? "outline" : "default"} disabled={!connected || busy || picked == null} onClick={() => picked != null && run.mutate(() => api.armTouch(picked))}>{picked == null ? "Tip is on a dot" : `Tip is on #${picked}`}</Button>
            <span className="text-xs text-muted-foreground">{picked == null ? "Pick a dot in the 3D view, jog the tool tip onto it, then press." : `Jog the tool tip onto #${picked}, then press: pins the tip height.`}</span>
          </div>}
          <p className="text-xs text-muted-foreground">{progress ? "The arm visits the stops on its own. STOP aborts; the previous calibration stays until this one solves." : cal ? (cal.tip_set ? "Calibrated and tip pinned. IR keeps trimming drift while the arm is still." : "Calibrated. Touch the tip to a dot once: the stops can't see how far the tip sits below the tracked body.") : "Needs the end-effector body in view. The arm visits up to 12 stops in its workspace and solves arm → IR world and the tool point on the body."}</p>
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between">
            <p className="text-sm font-semibold">Keep distance</p>
            {s?.mode === "following"
              ? <Button size="sm" variant="secondary" onClick={() => run.mutate(() => api.armFollow(false))}>Stop</Button>
              : <Button size="sm" disabled={!connected || !cal || busy || unhomed} onClick={() => run.mutate(() => api.armFollow(true, picked ?? undefined))}>{picked != null ? `Follow #${picked}` : "Follow nearest"}</Button>}
          </div>
          <div className="space-y-1">
            <p className="text-xs text-muted-foreground">Dots (confirmed tracks not in a rigid body){!cal && " — calibrate to see them in the arm's frame"}</p>
            <div className="flex flex-wrap gap-1.5">
              {s?.candidates.length ? s.candidates.map((c) => <button key={c.id} onClick={() => setPick(c.id === picked ? null : c.id)}
                className={`rounded-full px-2 py-0.5 text-xs tabular-nums ring-1 ${c.id === (s.target_id ?? picked) ? "bg-pink-500/20 text-pink-300 ring-pink-400/60" : "text-muted-foreground ring-border hover:text-foreground"}`}>
                #{c.id}{c.distance_mm != null && ` · ${c.distance_mm.toFixed(0)} mm`}</button>)
                : <span className="text-xs text-muted-foreground">none in view</span>}
            </div>
          </div>
          <div className="grid grid-cols-3 gap-3">
            <Stat label="Target" value={s?.target_id != null ? `#${s.target_id}` : s?.target_lost ? "lost · stopped" : "—"} className={s?.target_lost ? "text-red-400" : undefined} />
            <Stat label="Distance" value={mm(f?.distance_mm)} warning={f?.clamped ? "reach limit" : null} />
            <Stat label="Hold error" value={holdErr == null ? "—" : `${holdErr >= 0 ? "+" : ""}${holdErr.toFixed(1)} mm`} className={holdErr == null ? undefined : Math.abs(holdErr) > 10 ? "text-amber-400" : "text-emerald-400"} />
          </div>
          <p className="text-xs text-muted-foreground">{s?.mode === "following" ? "Holding the tool on the line from the dot through the tool, at the set distance. The arm stops the moment the dot is lost; it never switches to another dot." : cal ? "The tool keeps the set distance from the dot, along the line from the dot to the tool. Out-of-reach holds are skipped, not forced." : "Calibrate first."}</p>
          {cfg && <div className="space-y-2">
            <SliderField label="Hold distance" unit="mm" min={40} max={250} step={5} value={cfg.follow.distance_mm} onChange={(v) => setFollow("distance_mm", v)} />
            <SliderField label="Max step / tick" unit="mm" min={2} max={40} step={1} value={cfg.follow.max_step_mm} onChange={(v) => setFollow("max_step_mm", v)} />
            <SliderField label="Gain" min={0.1} max={1} step={0.05} value={cfg.follow.gain} onChange={(v) => setFollow("gain", v)} />
          </div>}
          {draft && <div className="flex gap-2">
            <Button size="sm" onClick={() => run.mutate(() => api.armConfig(draft).then(() => setDraft(null)))}>Apply</Button>
            <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>Discard</Button>
          </div>}
        </Card>
      </div>
    </div>
  </div>;
}
