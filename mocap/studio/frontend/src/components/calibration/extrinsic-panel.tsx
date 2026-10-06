import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Check, LoaderCircle, Play, Square } from "lucide-react";
import { AreaView, rigCameras } from "@/app/tracking/area-view";
import { formatShutter, type NodeTuning } from "@/components/per-camera-tuning";
import { SliderField } from "@/components/slider-field";
import { Segmented } from "@/components/segmented";
import { useStore, type Detection } from "@/lib/store";
import { api, type NodeState } from "@/lib/api";
import { BoardConfigCard, CaptureConfigCard, boardValid, type Board, type Capture } from "./config";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { ago, blobReadiness, readyIntrinsic, trackingMismatch, wandActionBlocker, type Point3 } from "./records";

type Target = "wand" | Board["target"];
type Tune = { exposure_lines: number; gain: number; source: "edited" | "sensor" | "default" };
const SIZES: Record<string, [number, number]> = { qvga: [320, 240], vga: [640, 480], hd: [1280, 720] };
const initialBoard: Board = { cols: 9, rows: 7, squareMm: 30, target: "checkerboard_magenta" };
// exposure/gain here are only the fallback for a camera whose sensor readback is unavailable.
const initialCapture: Capture = { resolution: "vga", transport: "udp", fps: 0, shutter: "frex", quality: 12, exposure: 300, gain: 8, targetFrames: 20, hmirror: false, vflip: true };
const TONE = { ok: "border-emerald-500/40 bg-emerald-500/15 text-emerald-400", warn: "border-amber-500/40 bg-amber-500/15 text-amber-400", bad: "border-red-500/50 bg-red-500/15 text-red-400", idle: "text-muted-foreground" } as const;
const TEXT = { ok: "text-emerald-400", warn: "text-amber-400", bad: "text-red-400", idle: "text-muted-foreground" } as const;
const KNOBS_KEY = "mocap.extrinsicLiveKnobs"; // {generation, knobs} of the live view THIS tab started (survives reload)

function base64(bytes: Uint8Array) {
  // HD JPEGs overflow the argument limit of String.fromCharCode(...bytes).
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
  return btoa(binary);
}

/* One camera: readiness pill, a clean 4:3 view of what its detector sees (or
 * the captured board frame), the fix to try BELOW the image, and its own
 * exposure/gain. Wand: a released slider is applied to this camera at once
 * (only while live). Board: the shown values are what the capture sends. */
function CameraTile({ node, width, calibrated, leds, wand, live, detection, frame, frameError, tune, rowNs, maxRows, status, onDraft, onApply, onCopyAll, onCalibrate }: {
  node: NodeState; width: number; calibrated: boolean; leds: number; wand: boolean; live: boolean; detection?: Detection; frame?: string; frameError?: string;
  tune: Tune; rowNs: number | null; maxRows: number; status?: { text: string; tone: keyof typeof TEXT };
  onDraft: (next: NodeTuning) => void; onApply: () => void; onCopyAll: () => void; onCalibrate: () => void;
}) {
  const id = node.node_id!;
  const fresh = live && detection && Date.now() - detection.received_ms <= 1500 ? detection : undefined;
  const ready = blobReadiness(fresh?.marker_count, leds);
  const shutter = formatShutter(tune.exposure_lines, rowNs);
  const locked = wand && !live; // wand tuning acts on the running stream only
  const k = fresh ? fresh.width / Math.max(1, width) : 1; // frame px per screen px: draw dots/labels at a fixed SCREEN size
  const footer = status ?? (!calibrated ? { text: "No saved intrinsics at this resolution", tone: "warn" as const }
    : locked ? { text: "Exposure & gain appear in live view", tone: "idle" as const }
    : wand ? { text: ready.fix, tone: ready.tone } : { text: tune.source === "edited" ? "Capture uses your edit" : tune.source === "sensor" ? "Capture uses sensor's values" : `No exposure readback: capture uses ${tune.exposure_lines} rows`, tone: tune.source === "default" ? "warn" as const : "idle" as const });
  return <Card size="sm" className="min-h-0 gap-0 py-0">
    <div className="flex h-7 shrink-0 items-center gap-2 overflow-hidden whitespace-nowrap px-2 text-xs">
      <strong>Cam {id}</strong>
      {!calibrated ? <Badge variant="outline" className={TONE.warn}>no intrinsics</Badge>
        : wand && live ? <Badge variant="outline" className={TONE[ready.tone]} title={ready.hint}>{ready.label}</Badge> : null}
      {width >= 220 && <span className="ml-auto tabular-nums text-muted-foreground">{fresh ? `${fresh.fps.toFixed(0)} fps` : ""}</span>}
    </div>
    <div className="relative min-h-16 flex-1 bg-black">
      {frame ? <img src={frame} alt={`Cam ${id} captured frame`} className="absolute inset-0 h-full w-full object-contain" />
        : fresh && fresh.width > 0 ? <svg className="absolute inset-0 h-full w-full" viewBox={`0 0 ${fresh.width} ${fresh.height}`} preserveAspectRatio="xMidYMid meet" role="img" aria-label={`Cam ${id}: ${fresh.marker_count} blobs`}>
          <rect width={fresh.width} height={fresh.height} fill="#0b0f14" stroke="#1e293b" strokeWidth={k} />
          {fresh.markers.map(({ x, y, area }, i) => <g key={i}>
            <circle cx={x} cy={y} r={Math.max(4 * k, Math.sqrt(area))} fill="#f8fafc" stroke="#22d3ee" strokeWidth={1.5 * k} />
            {width >= 240 && <text x={x > fresh.width * 0.75 ? x - 8 * k : x + 8 * k} y={y + 4 * k} textAnchor={x > fresh.width * 0.75 ? "end" : "start"} fill="#67e8f9" fontSize={11 * k} fontFamily="ui-monospace, monospace">{area}px</text>}
          </g>)}
        </svg>
        : <p className="absolute inset-0 grid place-items-center p-2 text-center text-xs text-white/50">{frameError ?? (!wand ? "Captured board frame" : live ? "Waiting for detections…" : "Live view off")}</p>}
      {!calibrated && <Button size="xs" variant="secondary" className="absolute right-1 top-1" onClick={onCalibrate}>Calibrate lens →</Button>}
    </div>
    <p className={`h-5 shrink-0 truncate px-2 pt-0.5 text-[11px] ${TEXT[footer.tone]}`} title={wand && live ? ready.hint : footer.text}>{footer.text}</p>
    {calibrated && !locked && <div className="grid shrink-0 grid-cols-2 gap-x-3 px-2 pb-1.5">
      <SliderField label={width >= 220 ? "Exposure rows" : "Exp. rows"} hint={width >= 260 ? shutter?.text : undefined} min={1} max={maxRows} value={tune.exposure_lines} disabled={locked} onChange={(v) => onDraft({ exposure_lines: v, gain: tune.gain })} onCommit={onApply} className="min-w-0" />
      <SliderField label="Gain" hint={width >= 220 ? "0–64" : undefined} min={0} max={64} value={tune.gain} disabled={locked} onChange={(v) => onDraft({ exposure_lines: tune.exposure_lines, gain: v })} onCommit={onApply} className="min-w-0" />
      <button type="button" disabled={locked} onClick={onCopyAll} className="col-span-2 justify-self-start text-[11px] text-foreground/70 underline-offset-2 hover:text-foreground hover:underline disabled:opacity-50 disabled:no-underline"title="Identical modules still differ: use this as a starting point, then fine-tune each camera">Copy to all cameras</button>
    </div>}
  </Card>;
}

export default function ExtrinsicPanel({ onCalibrate }: { onCalibrate: (id: number) => void }) {
  const client = useQueryClient();
  const nodes = useStore((s) => s.nodes).filter((n) => n.online && n.node_id != null).sort((a, b) => a.node_id! - b.node_id!);
  const detections = useStore((s) => s.detections);
  const saved = useQuery({ queryKey: ["saved-calibration"], queryFn: api.savedCalibration });
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const bodies = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies, staleTime: Infinity });
  const tuning = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  const history = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory });
  // React state = unsaved form values + what THIS session did; everything else comes from the queries above.
  const [target, setTarget] = useState<Target>("wand");
  const [resolution, setResolution] = useState("vga");
  const [objectName, setObjectName] = useState<string>();
  const [minArea, setMinArea] = useState(4); // same default as the Tracking page
  const [threshold, setThreshold] = useState(180);
  const [liveKnobs, setLiveKnobs] = useState<{ generation: number; knobs: string } | null>(() => { try { return JSON.parse(sessionStorage.getItem(KNOBS_KEY) ?? "null"); } catch { return null; } });
  const [wandSeconds, setWandSeconds] = useState(30);
  const [board, setBoard] = useState<Board>(initialBoard);
  const [capture, setCapture] = useState<Capture>(initialCapture);
  const [drafts, setDrafts] = useState<Record<string, NodeTuning>>({});
  const [frames, setFrames] = useState<Record<number, string>>({});
  const [frameErrors, setFrameErrors] = useState<Record<number, string>>({});
  const [notes, setNotes] = useState<string[]>([]);
  const [session, setSession] = useState({ recorded: false, origin: false, captured: false });
  const urls = useRef<string[]>([]);
  useEffect(() => () => urls.current.forEach((url) => URL.revokeObjectURL(url)), []);
  useEffect(() => { sessionStorage.setItem(KNOBS_KEY, JSON.stringify(liveKnobs)); }, [liveKnobs]);

  const wand = target === "wand";
  const tracking = system.data?.tracking;
  const detecting = !!tracking?.running;
  // 1 Hz clock so a camera that goes silent drops to "no data" even when no packet arrives.
  const [, setTick] = useState(0);
  useEffect(() => { if (!detecting) return; const t = setInterval(() => setTick((n) => n + 1), 1000); return () => clearInterval(t); }, [detecting]);
  const body = bodies.data?.find((b) => b.name === objectName) ?? bodies.data?.find((b) => b.name === "Calibrator") ?? bodies.data?.[0];
  const markers = (body?.points_mm ?? []) as Point3[];
  const calibrated = (id: number) => !!readyIntrinsic(saved.data, id, resolution);
  const eligible = nodes.filter((n) => calibrated(n.node_id!) && n.ip_address);
  const ids = eligible.map((n) => n.node_id!);
  const ready = eligible.filter((n) => { const d = detections[n.node_id!]; return d && Date.now() - d.received_ms <= 1500 && d.marker_count === markers.length; }).length;
  const solution = saved.data?.extrinsics;
  const rig = useMemo(() => rigCameras(saved.data?.extrinsics?.extrinsics ?? [], saved.data, resolution), [saved.data, resolution]);
  const unposed = eligible.filter((n) => !rig.some((c) => c.id === n.node_id)).map((n) => `Cam ${n.node_id}`);
  const qualifiedFps = [...(history.data ?? [])].reverse().filter((h) => (h.request.stream ?? "camera") === "camera").flatMap((h) => h.report.profiles).find((p) => p.resolution === resolution)?.fps;
  /* The detector knobs reach the nodes only at start (main.rs detector_knobs,
   * applied before `mode live`) and the server does not report them back. So a
   * live view this tab did not start (or started with other values) has
   * UNKNOWN knobs: treat it as stale and require a deliberate restart. */
  const knobs = `${minArea}/${threshold}`;
  const knobsStale = detecting && !(liveKnobs?.generation === tracking?.generation && liveKnobs?.knobs === knobs);
  const mismatch = tracking ? trackingMismatch(tracking, resolution, ids) : null;

  // Effective per-camera exposure/gain: edited draft, else the sensor's live readback, else the fleet fallback.
  const readback = (id: number) => tuning.data?.find((t) => t.node_id === id);
  const effective = (id: number): Tune => {
    const d = drafts[String(id)] ?? {}, r = readback(id);
    const exposure_lines = d.exposure_lines ?? r?.exposure_rows ?? capture.exposure;
    const gain = d.gain ?? (r?.gain != null ? Math.round(r.gain) : capture.gain);
    return { exposure_lines, gain, source: d.exposure_lines != null || d.gain != null ? "edited" : r?.exposure_rows != null ? "sensor" : "default" };
  };
  const tuningFor = (list: number[]) => Object.fromEntries(list.map((id) => { const { exposure_lines, gain } = effective(id); return [String(id), { exposure_lines, gain }]; }));

  const mutation = useMutation({
    mutationFn: async ({ op }: { label: string; op: () => Promise<void> }) => op(),
    onMutate: () => setNotes([]),
    onSettled: () => Promise.all([client.invalidateQueries({ queryKey: ["system-status"] }), client.invalidateQueries({ queryKey: ["saved-calibration"] })]),
  });
  const run = (label: string, op: () => Promise<void>) => mutation.mutate({ label, op });
  const busy = mutation.isPending ? mutation.variables?.label : null;
  /* Live tune of some cameras, then read the registers back and drop the
   * drafts: the slider then shows what the sensor ACTUALLY holds. */
  type Values = Record<string, { exposure_lines: number; gain: number }>;
  const tune = useMutation({
    mutationFn: async (values: Values) => { await api.tuneCamerasPerNode(values, Object.keys(values).map(Number)); },
    onSuccess: async (_, values) => {
      await client.invalidateQueries({ queryKey: ["camera-tuning-state"] });
      setDrafts((all) => Object.fromEntries(Object.entries(all).filter(([id]) => !(id in values))));
    },
  });
  const tileStatus = (id: number): { text: string; tone: keyof typeof TEXT } | undefined =>
    !tune.variables || !(String(id) in tune.variables) ? undefined : tune.isPending ? { text: "Applying…", tone: "idle" } : tune.isError ? { text: `Not applied: ${String(tune.error)}`, tone: "bad" } : undefined;

  // Wand modes read the live centroid stream: tracking must run at this resolution on exactly these cameras.
  const startLive = async () => {
    const status = await api.trackingStatus();
    const why = trackingMismatch(status, resolution, ids);
    if (why) throw new Error(why);
    if (status.running) return;
    await api.startTracking({ target_node_ids: ids, resolution, min_area: minArea, threshold });
    setLiveKnobs({ generation: (await api.trackingStatus()).generation, knobs });
  };
  const stopLive = async () => { await api.stopTracking(); setLiveKnobs(null); };
  const restartLive = async () => { await stopLive(); await startLive(); };
  const recordWand = async () => {
    await startLive();
    const r = await api.solveWand({ markers_mm: markers, seconds: wandSeconds });
    setSession((s) => ({ ...s, recorded: true, origin: false }));
    setNotes([`Solved ${r.solution.extrinsics.length} cameras · RMS ${r.rms_px.toFixed(2)} px · ${r.ticks} ticks from ${r.packets} packets`, ...r.notes]);
  };
  const setOrigin = async () => {
    await startLive();
    const r = await api.zeroWorld({ markers_mm: markers, seconds: 1 });
    setSession((s) => ({ ...s, origin: true }));
    setNotes([`Origin set from ${r.ticks} ticks`, ...r.notes]);
  };
  const captureAndSolve = async () => {
    const fps = capture.fps || qualifiedFps || 15;
    if (fps < 1 || fps > 120) throw new Error("Capture FPS must be 1–120.");
    urls.current.forEach((url) => URL.revokeObjectURL(url)); urls.current = []; setFrames({}); setFrameErrors({});
    // Every camera gets its effective values (shown on its tile), so the fleet exposure/gain below never retunes one.
    const { session: preview } = await api.startCameraSession({ resolution, transport: capture.transport, capture_fps: fps, synchronized: true, shutter_mode: capture.shutter, prefer_jpeg: true, jpeg_quality: capture.quality, exposure_lines: capture.exposure, gain: capture.gain, white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, target_node_ids: ids, node_tuning: tuningFor(ids) });
    // The frame GET is what starts the configured synchronized stream on each node.
    const attempts = await Promise.allSettled(eligible.map(async (n) => {
      const frame = await api.frame(n.port, n.ip_address!, preview, true);
      if (frame.format !== "jpeg") throw new Error("Returned grayscale; the solver needs JPEG.");
      const [w, h] = SIZES[resolution];
      if (frame.width !== w || frame.height !== h) throw new Error(`Returned ${frame.width}×${frame.height}, expected ${w}×${h}.`);
      const url = URL.createObjectURL(new Blob([frame.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" }));
      urls.current.push(url); setFrames((f) => ({ ...f, [n.node_id!]: url }));
      return { camera_id: n.node_id!, jpeg_base64: base64(frame.data) };
    }));
    const captured = attempts.flatMap((r, i) => {
      if (r.status === "fulfilled") return [r.value];
      setFrameErrors((e) => ({ ...e, [eligible[i].node_id!]: String(r.reason) })); return [];
    });
    if (captured.length < 2) throw new Error("Fewer than two cameras returned a frame; see the camera tiles.");
    const solved = await api.solveExtrinsics({ target: target as Board["target"], cols: board.cols, rows: board.rows, square_size_mm: board.squareMm, constellation_points_mm: [], frames: captured });
    setSession((s) => ({ ...s, captured: true }));
    setNotes([`Solved ${solved.extrinsics.length} cameras from the board`]);
  };

  /* State machine, driven by live status + what THIS session did (a saved
   * solve from earlier is context, never a completed step):
   *   wand:  live off / mismatched / detector unknown -> Start|Restart live view
   *          -> Record wand -> Set origin -> Open Tracking
   *   board: live on -> Stop live view -> Capture & solve
   * Record, Record again and Set origin share ONE guard (wandActionBlocker). */
  const who = body?.name ?? "wand";
  const blocked = saved.isPending ? "Checking saved intrinsics…" : saved.isError ? "Saved calibrations unavailable"
    : eligible.length < 2 ? `Need 2+ online cameras with ${resolution.toUpperCase()} intrinsics` : wand && markers.length < 3 ? "Save a wand object (3+ LEDs) on the Tracking page"
    : !wand && !boardValid(board) ? "Fix the board settings" : null;
  const wandGuard = wandActionBlocker({ blocked, busy: !!busy, detecting, mismatch, knobsStale, ready, total: eligible.length, leds: markers.length });
  const restart = detecting && (!!mismatch || knobsStale);
  const steps = wand ? [
    { label: "Live view", button: restart ? "Restart live view" : "Start live view", act: () => run(restart ? "Restarting" : "Starting", restart ? restartLive : startLive), guard: blocked,
      hint: mismatch ? `Live view runs with other settings (${mismatch.replace(/^Tracking is running /, "").replace(/; this.*$/, "")}). Restart it for this calibration.`
        : knobsStale ? `Live view was started elsewhere or with other detector settings. Restart it to apply Min blob ${minArea} px / Threshold ${threshold}.`
        : `Start live view, hold the ${who} where all cameras see it, and tune each camera until it reads ${markers.length}/${markers.length} LEDs.` },
    { label: "Record wand", button: `Record wand · ${wandSeconds} s`, act: () => run("Recording", recordWand), guard: wandGuard,
      hint: `Press Record, then wave the ${who} slowly through the whole volume for ${wandSeconds} s. Cameras that are not ready can still be tuned on their tiles.` },
    { label: "Set origin", button: "Set origin", act: () => run("Setting origin", setOrigin), guard: wandGuard,
      hint: `Lay the ${who} still on the floor where the world origin should be, then press Set origin.` },
  ] : [
    { label: "Stop live view", button: "Stop live view", act: () => run("Stopping", stopLive), guard: null, hint: "Live view holds the cameras. Stop it before a board capture." },
    { label: "Capture & solve", button: "Capture & solve", act: () => run("Capturing", captureAndSolve), guard: blocked,
      hint: "Lay the board flat where every camera sees all of it, check each camera's exposure on its tile, then Capture & solve." },
  ];
  const current = wand ? (!detecting || restart ? 0 : !session.recorded ? 1 : !session.origin ? 2 : -1) : detecting ? 0 : session.captured ? -1 : 1;
  const step = current >= 0 ? steps[current] : null;
  const state = (i: number) => i === current ? "active" : current === -1 || i < current ? "done" : "upcoming";
  const hint = busy === "Recording" ? `Recording: wave the ${who} through the whole volume for ${wandSeconds} s…` : step?.hint
    ?? (wand ? "Calibrated and origin set. Check the 3D layout, then open Tracking." : "Board solve saved. Check the 3D layout, then open Tracking.");
  const reason = busy ? null : step?.guard ?? (wand && detecting ? `${ready}/${eligible.length} cameras seeing all ${markers.length} LEDs (2 needed)`
    : !wand && current === 1 ? `${board.cols}×${board.rows} corners · ${board.squareMm} mm · ${capture.shutter.toUpperCase()} · ${capture.fps || qualifiedFps || 15} fps · q${capture.quality}` : null);
  const primary = "min-w-44";
  // Live view off: the grid's own banner holds the single Start button (no duplicate in the bar).
  const offBanner = wand && !detecting && nodes.length > 0;
  const startButton = (label: string) => <Button className={primary} disabled={!!busy || !!blocked} onClick={steps[0].act}>{busy ? <LoaderCircle className="animate-spin" /> : <Play />}{busy ? `${busy}…` : label}</Button>;

  /* Plain CSS 2x2 grid fills the area; the preview letterboxes the 4:3 frame
   * inside its cell (SVG viewBox / object-contain), so layout never depends on
   * a measurement. The one ResizeObserver only reads the cell width for dot and
   * label sizing; its result never changes the grid's size (no feedback loop). */
  const grid = useRef<HTMLDivElement>(null);
  const cols = nodes.length <= 1 ? 1 : 2;
  const [cellW, setCellW] = useState(320);
  useEffect(() => {
    const el = grid.current; if (!el) return;
    const ro = new ResizeObserver(([e]) => setCellW(Math.max(120, Math.floor((e.contentRect.width - 12 * (cols - 1)) / cols))));
    ro.observe(el); return () => ro.disconnect();
  }, [cols]);

  return <div className="flex h-full min-h-0 flex-col gap-3">
    <Card size="sm" className="shrink-0 px-3 py-2">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-x-4 gap-y-2">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <Segmented label="Calibration target" value={target} disabled={!!busy} onChange={(v) => { setTarget(v); if (v !== "wand") setBoard((b) => ({ ...b, target: v })); }}
            options={[{ value: "wand", label: "IR wand" }, { value: "checkerboard_magenta", label: "Magenta board" }, { value: "checkerboard_ambiguous", label: "Plain board" }]} />
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">Resolution
            <NativeSelect className="h-7 text-xs text-foreground" value={resolution} disabled={detecting || !!busy} title={detecting ? "Stop live view to change resolution" : undefined} onChange={(e) => setResolution(e.target.value)}>
              <option value="qvga">QVGA 320×240</option><option value="vga">VGA 640×480</option><option value="hd">HD 1280×720</option>
            </NativeSelect></label>
          {wand && <>
            <label className="flex items-center gap-1.5 text-xs text-muted-foreground">Wand object
              <NativeSelect className="h-7 max-w-44 text-xs text-foreground" value={body?.name ?? ""} disabled={!!busy || !bodies.data?.length} onChange={(e) => { setObjectName(e.target.value); setSession({ recorded: false, origin: false, captured: false }); /* a solve of another object must not unlock Set origin */ }}>
                {bodies.data?.length ? bodies.data.map((b) => <option key={b.name} value={b.name}>{b.name} · {b.points_mm.length} LEDs</option>) : <option value="">none saved</option>}
              </NativeSelect></label>
            <fieldset className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
              <legend className="sr-only">Blob detector</legend>
              <label className="flex items-center gap-1.5">Min blob
                <Input type="number" min={1} max={64} className="h-7 w-14 text-xs" value={minArea} disabled={!!busy} onChange={(e) => setMinArea(Math.min(64, Math.max(1, Number(e.target.value) || 1)))} />px <span className="text-muted-foreground">1–64</span></label>
              <label className="flex items-center gap-1.5">Threshold
                <Input type="number" min={0} max={255} className="h-7 w-16 text-xs" value={threshold} disabled={!!busy} onChange={(e) => setThreshold(Math.min(255, Math.max(0, Number(e.target.value) || 0)))} /><span className="text-muted-foreground">brightness 0–255</span></label>
              <span className="whitespace-nowrap text-muted-foreground">(applied when live view starts)</span>
            </fieldset>
          </>}
        </div>
        <div className="row-span-2 flex flex-col items-end gap-1">
          <div className="flex items-center gap-2">
            {wand && current === 1 && <label className="flex items-center gap-1 text-xs text-muted-foreground">Record for<Input type="number" min={5} max={120} className="h-7 w-14 text-xs" value={wandSeconds} disabled={!!busy} onChange={(e) => setWandSeconds(Math.min(120, Math.max(5, Number(e.target.value) || 5)))} />s</label>}
            {wand && detecting && <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => run("Stopping", stopLive)}><Square /> Stop live view</Button>}
            {wand && (current === 2 || current === -1) && <Button size="sm" variant="link" disabled={!!wandGuard} title={wandGuard ?? undefined} onClick={steps[1].act}>Record again</Button>}
            {offBanner ? null : step ? <Button className={primary} disabled={!!busy || !!step.guard} onClick={step.act}>
              {busy ? <LoaderCircle className="animate-spin" /> : wand && current === 0 ? <Play /> : null}{busy ? `${busy}…` : step.button}
            </Button> : <Link to="/tracking" className={`${buttonVariants()} ${primary}`}>Open Tracking →</Link>}
          </div>
          {reason && !offBanner && <p role="status" className={`max-w-[24rem] text-right text-xs ${step?.guard ? "text-amber-400" : "text-muted-foreground"}`}>{reason}</p>}
        </div>
        <div className="flex min-w-0 items-start gap-3 text-xs">
          <ol className="flex shrink-0 items-center gap-1" aria-label="Steps">{steps.map((s, i) => {
            const st = state(i);
            return <li key={s.label} aria-current={st === "active" ? "step" : undefined} className={`flex items-center gap-1 rounded-full px-2 py-0.5 ${st === "active" && step?.guard && !busy ? "bg-amber-500/20 font-medium text-amber-300 ring-1 ring-amber-500/50" : st === "active" ? "bg-primary font-medium text-primary-foreground" : st === "done" ? "bg-emerald-500/15 text-emerald-400" : "text-muted-foreground ring-1 ring-border"}`}>
              {st === "done" ? <Check className="size-3" /> : <span>{i + 1}</span>}{s.label}</li>;
          })}</ol>
          <p className="min-w-0 pt-0.5 text-muted-foreground">{hint}</p>
        </div>
      </div>
    </Card>

    <div className="flex min-h-0 flex-1 gap-3">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
      <div ref={grid} className="relative min-h-0 flex-1">
        {offBanner && <div className="absolute inset-0 z-10 grid place-items-center bg-background/40 p-4">
          <Card size="sm" className="max-w-md items-center gap-3 px-5 py-4 text-center shadow-lg">
            <p className="text-sm font-medium">Live view is off</p>
            <p className="text-xs text-muted-foreground">Start it, hold the {body?.name ?? "calibrator"} where the cameras see it, then tune each camera until it reads {markers.length}/{markers.length} LEDs.{blocked ? ` ${blocked}.` : ""}</p>
            {startButton("Start live view")}
          </Card>
        </div>}
        {nodes.length ? <div className="grid h-full gap-3" style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`, gridTemplateRows: `repeat(${Math.ceil(nodes.length / cols)}, minmax(0, 1fr))` }}>
          {nodes.map((n) => { const id = n.node_id!; const r = readback(id); return <CameraTile key={id} node={n} width={cellW} calibrated={calibrated(id)} leds={markers.length} wand={wand} live={detecting}
            detection={detections[id]} frame={frames[id]} frameError={frameErrors[id]} tune={effective(id)} rowNs={r?.row_period_ns ?? null} maxRows={r?.max_exposure_rows ?? 983} status={tileStatus(id)}
            onCalibrate={() => onCalibrate(id)} onDraft={(next) => setDrafts((all) => ({ ...all, [String(id)]: next }))}
            onApply={() => { if (wand && detecting) tune.mutate(tuningFor([id])); }}
            onCopyAll={() => { const { exposure_lines, gain } = effective(id); const all: Values = Object.fromEntries(ids.map((x) => [String(x), { exposure_lines, gain }])); setDrafts(all); if (wand && detecting) tune.mutate(all); }} />; })}
        </div> : <p className="grid h-full place-items-center rounded-xl border text-sm text-muted-foreground">No cameras online. Power the nodes and join the studio Wi-Fi.</p>}
      </div>
      </div>
      <aside className="flex min-h-0 w-[clamp(260px,26vw,440px)] shrink-0 flex-col gap-3 overflow-y-auto" aria-label="Solution">
        {!wand && <Card size="sm" className="shrink-0 gap-3 px-3">
          <BoardConfigCard embedded value={board} onChange={setBoard} disabled={!!busy} />
          <CaptureConfigCard embedded mode="extrinsic" value={{ ...capture, resolution }} onChange={setCapture} qualifiedFps={qualifiedFps} disabled={!!busy} />
        </Card>}
        <div className="relative min-h-[150px] flex-1 overflow-hidden rounded-xl border bg-muted">
          <AreaView cams={rig} tracks={[]} bodies={[]} detections={[]} showRays={false} showVelocity={false} highlight={null} viewCam={null} now={0} />
          <span className="pointer-events-none absolute left-2 top-1.5 text-xs font-medium text-muted-foreground">3D layout · saved solution</span>
          {rig.length > 0 && unposed.length > 0 && <span className="pointer-events-none absolute inset-x-2 bottom-1.5 text-xs text-amber-400">{unposed.join(", ")} not posed in this solution</span>}
        </div>
        <Card size="sm" className="shrink-0 gap-1 px-3">
          <p className="text-xs font-medium">Saved solution <span className="font-normal text-muted-foreground">
            {solution ? `· ${solution.world} frame${saved.data?.extrinsics_solved_unix_ms ? ` · ${ago(saved.data.extrinsics_solved_unix_ms)}` : ""} · ${rig.length}/${eligible.length} posed${session.recorded || session.captured ? "" : " · from an earlier session"}` : "· none"}</span></p>
          <div className="grid grid-cols-2 gap-x-3 gap-y-1">{eligible.map((n) => { const p = solution?.extrinsics.find((x) => x.camera_id === n.node_id); return <p key={n.node_id} className="flex items-center justify-between text-xs tabular-nums">
            <span>Cam {n.node_id}</span>{p ? <Badge variant="outline" className={p.reproj_error <= 1 ? TONE.ok : TONE.warn}>{p.reproj_error.toFixed(2)} px</Badge> : <Badge variant="outline" className={TONE.idle}>not posed</Badge>}</p>; })}</div>
          {notes.map((n) => <p key={n} className="text-xs text-muted-foreground">{n}</p>)}
          {mutation.error && <p role="alert" className="whitespace-pre-wrap text-xs text-destructive">{String(mutation.error)}</p>}
        </Card>
      </aside>
    </div>
  </div>;
}
