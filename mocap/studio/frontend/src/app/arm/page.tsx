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
import { nearest, reachable, TABLE_Z, toolOffset } from "./reach";
import { ReachPad } from "./reach-pad";

const ArmScene = lazy(() => import("./arm-scene").then((x) => ({ default: x.ArmScene })));
const mm = (v: number | null | undefined, d = 1) => (v == null || !Number.isFinite(v) ? "—" : `${v.toFixed(d)} mm`);
const xyz = (p: number[] | null | undefined) => (p ? p.map((v) => v.toFixed(0)).join(", ") : "—");
const POPPED = new URLSearchParams(location.search).has("window");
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
  // A jog past the limit goes as far as it can (the server snaps it); only a jog already on the limit is off.
  const jogWhy = (axis: number, sign: number) => {
    const p = jogTo(axis, sign);
    if (!p || !cfg || !s?.pose) return null;
    const why = reachable(p, cfg.workspace, tool), n = why ? nearest(p, s.pose.xyz, cfg.workspace, tool) : p;
    return why && (!n || Math.hypot(n[0] - s.pose.xyz[0], n[1] - s.pose.xyz[1], n[2] - s.pose.xyz[2]) < 0.5) ? why : null;
  };
  const jog = (axis: number, sign: number) => { const p = jogTo(axis, sign); if (p) run.mutate(() => api.armMove(p)); };
  const lost = !!s?.pose && !!cfg && !!reachable(s.pose.xyz, cfg.workspace, tool);
  // Until a Home finishes the arm's joint angles are unknown: every motion control but Home is off.
  const unhomed = connected && s?.homed === false; // absent = a server without the guard: don't lock the UI
  // Moved / lost steps: everything but Re-home is off until it re-homes.
  const untrusted = connected && s?.trusted === false;
  const locked = unhomed || untrusted;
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
    {/* Floating too: the banner coming and going never moves the controls under the cursor. */}
    {untrusted && <div role="alert" className="fixed left-1/2 top-3 z-50 flex max-w-[min(48rem,94vw)] -translate-x-1/2 items-center gap-3 rounded-md border border-red-500/60 bg-red-950/95 px-4 py-2.5 text-sm text-red-100 shadow-xl">
      <OctagonX className="size-5 shrink-0 text-red-400" />
      <span className="min-w-0"><b>Arm position no longer trusted — re-home.</b> <span className="text-red-200/80">{s?.untrusted_why}. Follow is paused.</span></span>
      <Button size="sm" variant="secondary" className="shrink-0" onClick={() => run.mutate(api.armHome)}><House /> Re-home</Button>
      {!!s?.alarms.length && <Button size="sm" variant="outline" className="shrink-0" onClick={() => run.mutate(api.armClearAlarms)}>Clear alarms</Button>}
    </div>}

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
          <div className="grid grid-cols-3 gap-2 rounded-md bg-muted/40 p-2 text-center">
            {[0, 1, 2].map((k) => { const lim = cfg?.workspace.joint_limits[k]; const v = s?.pose?.joints[k];
              const near = lim && v != null && Math.min(v - lim[0], lim[1] - v) < 3;
              return <div key={k} title={lim ? `limit ${lim[0]}…${lim[1]}°` : undefined}><p className="text-xs text-muted-foreground">J{k + 1}</p>
                <p className={`text-base font-semibold tabular-nums ${near ? "text-amber-300" : ""}`}>{v != null ? `${v.toFixed(1)}°` : "—"}</p></div>; })}
          </div>
          <div className="grid grid-cols-2 gap-3">
            <Stat label="Mode" value={s?.mode ?? "—"} className={s?.mode === "moving" ? "text-amber-300" : undefined} />
            <Stat label="Position" value={!connected ? "—" : unhomed ? "not homed" : untrusted ? "not trusted" : "trusted"} className={!connected ? undefined : locked ? "text-red-400" : "text-emerald-400"} />
            <Stat label="Tool, IR world (mm)" value={xyz(s?.ee_ir)} />
            <Stat label="Tool, reported → world (mm)" value={xyz(s?.ee_reported_world)} />
          </div>
          <Residual history={s?.residual_history ?? []} now={s?.ee_error_mm ?? null} limit={cfg?.trust.residual_mm ?? 5} />
          {/* Fixed-height row: alarms coming and going don't move the page. */}
          <div className="flex h-6 items-center gap-1.5 overflow-hidden text-xs">
            <span className="shrink-0 text-muted-foreground">Alarms</span>
            {s?.alarms.length
              ? <>{s.alarms.map((a) => <span key={a.code} title={`0x${a.code.toString(16).padStart(2, "0")} · ${a.kind === "lost_step" ? "re-home to recover" : a.kind === "limit" ? "jog back the other way" : "clear to reset"}`} className={`shrink-0 truncate rounded px-1.5 py-0.5 ${a.kind === "lost_step" ? "bg-red-500/25 text-red-200" : a.kind === "limit" ? "bg-amber-400/15 text-amber-300" : "bg-muted text-muted-foreground"}`}>{a.name}</span>)}
                  <button className="ml-auto shrink-0 underline" onClick={() => run.mutate(api.armClearAlarms)}>clear</button></>
              : <span className="text-muted-foreground/70">{connected ? "none" : "—"}</span>}
          </div>
          {unhomed
            ? <p className="rounded-md bg-amber-400/10 px-2 py-1.5 text-xs text-amber-300">{s?.homing ? <>Homing… (about 25 s). Other controls unlock when it finishes.</> : <>Press <b>Home</b> before moving: until the arm homes, its joint angles aren't known and the reach limits can't protect it.</>}</p>
            : connected && lost && <p className="rounded-md bg-amber-400/10 px-2 py-1.5 text-xs text-amber-300">The arm is outside its workspace ({reachable(s!.pose!.xyz, cfg!.workspace, tool)}), so no move can start from here. Press <b>Home</b> first.</p>}
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between gap-2">
            <p className="text-sm font-semibold">Move</p>
            <Button size="sm" variant={unhomed ? "default" : "outline"} disabled={!connected || busy} onClick={() => run.mutate(api.armHome)}><House /> Home</Button>
          </div>
          {cfg && <ReachPad pose={s?.pose?.xyz ?? null} goal={s?.goal ?? null} ws={cfg.workspace} tool={tool} disabled={!connected || busy || lost || locked}
            onMove={(p) => run.mutate(() => api.armMove(p))} />}
          <div className="flex items-center justify-between gap-2 border-t border-border/50 pt-3">
            <span className="text-xs text-muted-foreground">Jog step</span>
            <Segmented label="Jog step" size="sm" value={String(step)} onChange={(v) => setStep(Number(v) as (typeof STEPS)[number])} options={STEPS.map((v) => ({ value: String(v), label: `${v} mm` }))} />
          </div>
          <div className="grid grid-cols-3 gap-1.5">
            {(["X", "Y", "Z"] as const).map((a, k) => <div key={a} className="flex items-center gap-1">
              <Button size="sm" variant="outline" className="h-8 flex-1 px-0 tabular-nums" disabled={!connected || busy || locked || !!jogWhy(k, -1)} title={jogWhy(k, -1) ?? undefined} onClick={() => jog(k, -1)} aria-label={`${a} minus ${step} mm`}>−{a}</Button>
              <Button size="sm" variant="outline" className="h-8 flex-1 px-0 tabular-nums" disabled={!connected || busy || locked || !!jogWhy(k, 1)} title={jogWhy(k, 1) ?? undefined} onClick={() => jog(k, 1)} aria-label={`${a} plus ${step} mm`}>+{a}</Button>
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
              <Button size="sm" className="h-8" disabled={!connected || busy || locked || !goalOk || !!why} onClick={() => run.mutate(() => api.armMove(goalP, frame).then(() => setGoal(null)))}>Go</Button>
            </div>
            <p className={`text-xs ${why ? "text-amber-400" : "text-muted-foreground"}`}>
              {why ?? (frame === "world" ? "IR world frame: the server converts through the calibration and refuses it if out of reach." : "Reachable. Robot frame: x forward, y left, z up, mm.")}
              {goal && <button className="ml-2 underline" onClick={() => setGoal(null)}>reset to here</button>}
            </p>
          </div>
          {cfg && <div className="border-t border-border/50 pt-3">
            <SliderField label="Speed" unit="%" min={5} max={100} step={5} value={cfg.speed_pct} onChange={(v) => setDraft({ ...cfg, speed_pct: v })} />
          </div>}
          {/* Fixed height: the clamp hint never moves the controls. */}
          <p className="h-4 truncate text-xs text-amber-400">{s?.clamped_from && s.mode === "moving" ? `Clamped: ${xyz(s.clamped_from)} is out of reach, going to ${xyz(s.goal)} instead.` : ""}</p>
          {cfg && <Limits cfg={cfg} onChange={(w) => setDraft({ ...cfg, workspace: w })} dirty={!!draft} onApply={() => draft && run.mutate(() => api.armConfig(draft).then(() => setDraft(null)))} onDiscard={() => setDraft(null)} />}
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
            <Button size="sm" disabled={!connected || busy || locked || s?.mode === "moving"} onClick={() => run.mutate(api.armCalibrate)}>{cal ? "Recalibrate" : "Calibrate"}</Button>
          </div>
          {cfg && <label className="flex items-center gap-2 text-xs text-muted-foreground">End-effector body
            <NativeSelect className="h-7 min-w-0 flex-1 text-xs" value={cfg.ee_body} disabled={s?.sim_ee} onChange={(e) => setDraft({ ...cfg, ee_body: e.target.value })} aria-label="End-effector body" title="Rigid bodies from the Tracking page">
              {!bodies.data?.some((b) => b.name === cfg.ee_body) && <option value={cfg.ee_body}>{cfg.ee_body || "—"} (not registered)</option>}
              {bodies.data?.map((b) => <option key={b.name} value={b.name}>{b.name}{b.enabled ? "" : " (disabled)"}</option>)}
            </NativeSelect>
            <span className={`whitespace-nowrap font-semibold ${s?.ee_seen ? "text-emerald-400" : "text-red-400"}`}>{s?.ee_seen ? "● seen" : "○ not seen"}</span>
          </label>}
          <ol className="grid grid-cols-2 gap-1 text-center text-xs">
            {([["1 Stops", !!cal && !progress, !!progress], ["2 Solve", !!cal && !progress, false]] as const).map(([label, done, active], i) =>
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
          <p className="text-xs text-muted-foreground">{progress ? "The arm visits the stops on its own. STOP aborts; the previous calibration stays until this one solves." : cal ? "Calibrated. IR keeps trimming drift while the arm is still." : "Needs the end-effector body in view. The arm visits up to 12 stops in its workspace and solves arm → IR world and the tool point on the body."}</p>
        </Card>

        <Card className="shrink-0 gap-3 p-4">
          <div className="flex items-center justify-between">
            <p className="text-sm font-semibold">Keep distance</p>
            {s?.mode === "following"
              ? <Button size="sm" variant="secondary" onClick={() => run.mutate(() => api.armFollow(false))}>Stop</Button>
              : <Button size="sm" disabled={!connected || !cal || busy || locked} onClick={() => run.mutate(() => api.armFollow(true, picked ?? undefined))}>{picked != null ? `Follow #${picked}` : "Follow nearest"}</Button>}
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
          {s?.mode === "following" && <p className="text-xs tabular-nums text-muted-foreground">Control loop {s.loop_hz.toFixed(0)} Hz · serial {s.serial_ms.toFixed(1)} ms</p>}
          <p className="text-xs text-muted-foreground">{s?.mode === "following" ? "Holding the tool level with the dot, the set distance out horizontally on the tool's side. The arm stops the moment the dot is lost; it never switches to another dot." : cal ? "The tool matches the dot's height and keeps the set horizontal distance from it. Out of reach: the nearest reachable spot at that distance." : "Calibrate first."}</p>
          {cfg && <div className="space-y-2">
            <SliderField label="Hold distance" unit="mm" min={0} max={300} step={1} value={cfg.follow.distance_mm} onChange={(v) => setFollow("distance_mm", v)} />
            <SliderField label="Max speed" unit="mm/s" min={50} max={1000} step={10} value={cfg.follow.max_speed_mm_s} onChange={(v) => setFollow("max_speed_mm_s", v)} />
            <SliderField label="Max accel" unit="mm/s²" min={200} max={5000} step={100} value={cfg.follow.max_accel_mm_s2} onChange={(v) => setFollow("max_accel_mm_s2", v)} />
            <SliderField label="Stiffness" unit="/s" hint="higher keeps closer, lower is smoother" min={2} max={30} step={0.5} value={cfg.follow.stiffness} onChange={(v) => setFollow("stiffness", v)} />
            <SliderField label="Lead" unit="s" hint="aim ahead along the dot's motion" min={0} max={0.3} step={0.01} value={cfg.follow.lead_s} onChange={(v) => setFollow("lead_s", v)} />
            <SliderField label="Rest band" unit="mm" hint="a still dot inside this doesn't move the arm; 0 = always chase" min={0} max={6} step={0.5} value={cfg.follow.deadband_mm ?? 2} onChange={(v) => setFollow("deadband_mm", v)} />
            <SliderField label="Arm planner accel" unit="mm/s²" hint="lower is smoother; 800 tops out near 200 mm/s" min={200} max={3000} step={100} value={cfg.cp_accel_mm_s2} onChange={(v) => setDraft({ ...cfg, cp_accel_mm_s2: v })} />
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

/* |IR - reported| live: number + 10 s sparkline against the trust threshold. */
function Residual({ history, now, limit }: { history: (number | null)[]; now: number | null; limit: number }) {
  const W = 200, H = 28;
  const seen = history.filter((v): v is number => v != null && Number.isFinite(v));
  const top = Math.max(limit * 2, ...seen);
  const y = (v: number) => H - (Math.min(v, top) / top) * H;
  // Gaps (body not seen) break the line instead of bridging it.
  const runs: string[][] = [[]];
  history.forEach((v, i) => { if (v == null || !Number.isFinite(v)) { if (runs.at(-1)!.length) runs.push([]); } else runs.at(-1)!.push(`${((i / 199) * W).toFixed(1)},${y(v).toFixed(1)}`); });
  return <div className="flex items-center gap-3">
    <div className="w-28 shrink-0"><p className="text-xs text-muted-foreground">IR vs reported</p>
      <p className={`text-base font-semibold tabular-nums ${now == null ? "" : now < limit * 0.5 ? "text-emerald-400" : now < limit ? "text-amber-400" : "text-red-400"}`}>{mm(now)}</p></div>
    <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="h-8 min-w-0 flex-1 rounded bg-muted/40" role="img" aria-label="IR vs reported, last 10 s">
      <line x1={0} x2={W} y1={y(limit)} y2={y(limit)} className="stroke-red-400/60" strokeDasharray="3 3" vectorEffect="non-scaling-stroke" />
      {runs.filter((r) => r.length > 1).map((r, i) => <polyline key={i} points={r.join(" ")} className="fill-none stroke-sky-400" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />)}
    </svg>
  </div>;
}

/* Per-arm joint limits (inside the manual's; tighten after a jog test) and the table floor. */
function Limits({ cfg, onChange, dirty, onApply, onDiscard }: { cfg: ArmConfig; onChange: (w: ArmConfig["workspace"]) => void; dirty: boolean; onApply: () => void; onDiscard: () => void }) {
  const w = cfg.workspace;
  const set = (k: number, side: 0 | 1, v: number) => onChange({ ...w, joint_limits: w.joint_limits.map((l, i) => (i === k ? (side ? [l[0], v] : [v, l[1]]) : l)) as [number, number][] });
  return <details className="border-t border-border/50 pt-3 text-xs text-muted-foreground">
    <summary className="cursor-pointer select-none">Limits <span className="text-muted-foreground/80">· {w.joint_limits.map((l, k) => `J${k + 1} ${l.join("…").replaceAll("-", "−")}°`).join(", ")} · floor {(w.floor_z_mm - TABLE_Z).toFixed(0)} mm above the table</span></summary>
    <p className="mt-1.5">Also always: J3 − J2 within −15…59° (the parallelogram; measured on this arm), and no lower than {(w.no_go_z_mm - TABLE_Z).toFixed(0)} mm above the table within {w.no_go_r_mm} mm of J1 (base rim).</p>
    <div className="mt-2 grid grid-cols-[auto_1fr_1fr] items-center gap-x-2 gap-y-1.5">
      <span /><span>min °</span><span>max °</span>
      {w.joint_limits.map((l, k) => [<span key={`l${k}`}>J{k + 1}</span>,
        <Input key={`a${k}`} type="number" step="1" className="h-7 px-2 tabular-nums" value={l[0]} aria-label={`J${k + 1} min`} onChange={(e) => set(k, 0, Number(e.target.value))} />,
        <Input key={`b${k}`} type="number" step="1" className="h-7 px-2 tabular-nums" value={l[1]} aria-label={`J${k + 1} max`} onChange={(e) => set(k, 1, Number(e.target.value))} />])}
      <span>Floor</span>
      <Input type="number" step="1" className="col-span-2 h-7 px-2 tabular-nums" value={Math.round(w.floor_z_mm - TABLE_Z)} aria-label="Floor, mm above the table" onChange={(e) => onChange({ ...w, floor_z_mm: TABLE_Z + Number(e.target.value) })} />
    </div>
    <div className="mt-1.5 flex items-center gap-2"><span className="flex-1">Only tightens the manual's ranges; the server refuses anything wider.</span>
      <Button size="sm" disabled={!dirty} onClick={onApply}>Apply</Button><Button size="sm" variant="ghost" disabled={!dirty} onClick={onDiscard}>Discard</Button></div>
  </details>;
}
