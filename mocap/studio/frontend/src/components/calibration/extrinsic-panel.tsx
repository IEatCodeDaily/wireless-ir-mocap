import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Check, Copy, LoaderCircle, Pencil, Play, Plus, Square } from "lucide-react";
import { AreaView, rigCameras } from "@/app/tracking/area-view";
import { formatShutter, type NodeTuning } from "@/components/per-camera-tuning";
import { Segmented } from "@/components/segmented";
import { useStore, type Detection } from "@/lib/store";
import { api } from "@/lib/api";
import { ObjectEditor, editObjectDraft, newObjectDraft, type ObjectDraft } from "@/app/tracking/objects-panel";
import { BoardConfigCard, CaptureConfigCard, boardValid, type Board, type Capture } from "./config";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { ago, blobReadiness, cameraColumns, settleDrafts, readyIntrinsic, trackingMismatch, wandActionBlocker, type Point3 } from "./records";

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

/* One camera's view: what its detector sees (or the captured board frame),
 * readiness pill, saved pose error, and the fix to try. Settings live in the
 * Cameras list, not here: they must be reachable before anything streams. */
function CameraTile({ id, width, used, leds, wand, live, detection, frame, frameError, pose, solved, status }: {
  id: number; width: number; used: boolean; leds: number; wand: boolean; live: boolean; detection?: Detection; frame?: string; frameError?: string;
  pose?: number; solved: boolean; status?: { text: string; tone: keyof typeof TEXT };
}) {
  const fresh = live && used && detection && Date.now() - detection.received_ms <= 1500 ? detection : undefined;
  const ready = blobReadiness(fresh?.marker_count, leds);
  const k = fresh ? fresh.width / Math.max(1, width) : 1; // frame px per screen px: draw dots/labels at a fixed SCREEN size
  const footer = status ?? (wand && live && used ? { text: ready.fix, tone: ready.tone } : null);
  return <Card size="sm" className={`min-h-0 gap-0 py-0 ${used ? "" : "opacity-50"}`}>
    <div className="flex h-7 shrink-0 items-center gap-2 overflow-hidden whitespace-nowrap px-2 text-xs">
      <strong>Cam {id}</strong>
      {!used ? <Badge variant="outline" className={TONE.idle}>not used</Badge>
        : wand && live ? <Badge variant="outline" className={TONE[ready.tone]} title={ready.hint}>{ready.label}</Badge> : null}
      <span className="ml-auto flex items-center gap-2 tabular-nums text-muted-foreground">
        {fresh && width >= 300 ? `${fresh.fps.toFixed(0)} fps` : ""}
      </span>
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
        : <p className="absolute inset-0 grid place-items-center p-2 text-center text-xs text-white/50">{frameError ?? (!used ? "Not used in this calibration" : !wand ? "Board frame appears after Capture" : live ? "Waiting for detections…" : "Detection off · press Start detection")}</p>}
    </div>
    <p className="flex h-5 shrink-0 items-center gap-2 overflow-hidden whitespace-nowrap px-2 text-[11px]">
      <span className={`min-w-0 truncate ${footer ? TEXT[footer.tone] : ""}`} title={footer?.text}>{footer?.text}</span>
      {solved && <span className="ml-auto shrink-0 italic text-muted-foreground/70" title="From the saved solution of an earlier solve, not live detection">{pose == null ? "no saved pose" : `saved pose ${pose.toFixed(2)} px`}</span>}
    </p>
  </Card>;
}

/* Exposure/gain cell in the Cameras list: typing edits a draft, Enter/blur commits. */
function NumberCell({ label, value, min, max, edited, disabled, title, onChange, onCommit }: { label: string; value: number; min: number; max: number; edited: boolean; disabled: boolean; title?: string; onChange: (v: number) => void; onCommit: () => void }) {
  return <input type="number" aria-label={label} title={title} min={min} max={max} value={value} disabled={disabled}
    className={`h-7 w-full min-w-0 rounded-md border bg-transparent px-1.5 text-right text-xs tabular-nums outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-40 dark:bg-input/30 ${edited ? "border-amber-500/70" : "border-input"}`}
    onChange={(e) => { const v = Number(e.target.value); if (e.target.value !== "" && Number.isFinite(v)) onChange(Math.min(max, Math.max(min, Math.round(v)))); }}
    onBlur={onCommit} onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); /* one commit, via blur */ }} />;
}

const Section = ({ n, title, aside, children }: { n: number; title: string; aside?: ReactNode; children: ReactNode }) =>
  <section className="grid gap-2 border-b px-3 py-2.5 last:border-b-0" aria-label={title}>
    <h3 className="flex items-center gap-2 text-xs font-semibold"><span className="grid size-4 place-items-center rounded-full bg-muted text-[10px]">{n}</span>{title}<span className="ml-auto font-normal">{aside}</span></h3>
    {children}
  </section>;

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
  const [objectDraft, setObjectDraft] = useState<ObjectDraft | null>(null);
  const [excluded, setExcluded] = useState<number[]>([]);
  const [view, setView] = useState<"cameras" | "layout">("cameras");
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
  // Cameras that CAN take part (lens calibrated at this resolution, on Wi-Fi), then the ones the operator kept.
  const usable = nodes.filter((n) => calibrated(n.node_id!) && n.ip_address);
  const eligible = usable.filter((n) => !excluded.includes(n.node_id!));
  const ids = eligible.map((n) => n.node_id!);
  const ready = eligible.filter((n) => { const d = detections[n.node_id!]; return d && Date.now() - d.received_ms <= 1500 && d.marker_count === markers.length; }).length;
  const solution = saved.data?.extrinsics;
  const rig = useMemo(() => rigCameras(saved.data?.extrinsics?.extrinsics ?? [], saved.data, resolution), [saved.data, resolution]);
  const qualifiedFps = [...(history.data ?? [])].reverse().filter((h) => (h.request.stream ?? "camera") === "camera").flatMap((h) => h.report.profiles).find((p) => p.resolution === resolution)?.fps;
  /* The detector knobs reach the nodes only at start (main.rs detector_knobs,
   * applied before `mode live`) and the server does not report them back. So a
   * detection run this tab did not start (or started with other values) has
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
  /* Push some cameras' exposure/gain (sensor state: works in any node mode),
   * then read the registers back and drop those drafts so the list shows what
   * the sensor ACTUALLY holds. */
  type Values = Record<string, { exposure_lines: number; gain: number }>;
  // ponytail: one queue for every tune write (so writes to a node never overlap); per-node queues if it ever feels slow.
  const tuneQueue = useRef<Promise<unknown>>(Promise.resolve());
  const pushTune = (values: Values) => {
    const next = tuneQueue.current.catch(() => undefined).then(async () => {
      if (!Object.keys(values).length) return;
      await api.tuneCamerasPerNode(values, Object.keys(values).map(Number));
      await client.invalidateQueries({ queryKey: ["camera-tuning-state"] });
      setDrafts((all) => settleDrafts(all, values)); // an edit typed during the write survives
    });
    tuneQueue.current = next;
    return next;
  };
  const tune = useMutation({ mutationFn: pushTune });
  const edited = () => tuningFor(ids.filter((id) => drafts[String(id)]));
  const rowStatus = (id: number): { text: string; tone: keyof typeof TEXT } | undefined =>
    !tune.variables || !(String(id) in tune.variables) ? undefined : tune.isPending ? { text: "Applying…", tone: "idle" } : tune.isError ? { text: `Not applied: ${String(tune.error)}`, tone: "bad" } : undefined;

  // Wand modes read the live centroid stream: detection must run at this resolution on exactly these cameras.
  const startLive = async () => {
    const status = await api.trackingStatus();
    const why = trackingMismatch(status, resolution, ids);
    if (why) throw new Error(why);
    if (status.running) return;
    await api.startTracking({ target_node_ids: ids, resolution, min_area: minArea, threshold });
    setLiveKnobs({ generation: (await api.trackingStatus()).generation, knobs });
    await pushTune(edited()); // values typed while detection was off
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
    // Every camera gets its effective values (shown in the Cameras list), so the fleet exposure/gain below never retunes one.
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
    if (captured.length < 2) throw new Error("Fewer than two cameras returned a frame; see the camera views.");
    const solved = await api.solveExtrinsics({ target: target as Board["target"], cols: board.cols, rows: board.rows, square_size_mm: board.squareMm, constellation_points_mm: [], frames: captured });
    setSession((s) => ({ ...s, captured: true }));
    setNotes([`Solved ${solved.extrinsics.length} cameras from the board`]);
  };

  /* State machine, driven by detection status + what THIS session did (a saved
   * solve from earlier is context, never a completed step):
   *   wand:  detection off / mismatched / detector unknown -> Start|Restart detection
   *          -> Record wand -> Set origin -> Open Tracking
   *   board: detection on -> Stop detection -> Capture & solve
   * Record, Record again and Set origin share ONE guard (wandActionBlocker). */
  const who = body?.name ?? "wand";
  const blocked = saved.isPending ? "Checking saved intrinsics…" : saved.isError ? "Saved calibrations unavailable"
    : eligible.length < 2 ? `Tick 2+ cameras in the Cameras list (${usable.length} have ${resolution.toUpperCase()} lens calibration)` : wand && markers.length < 3 ? "Add a wand object (3+ LEDs): Wand object → New"
    : !wand && !boardValid(board) ? "Fix the board pattern (Target → Board pattern)" : null;
  const wandGuard = wandActionBlocker({ blocked, busy: !!busy, detecting, mismatch, knobsStale, ready, total: eligible.length, leds: markers.length });
  const restart = detecting && (!!mismatch || knobsStale);
  const steps = wand ? [
    { label: detecting && !restart ? "Detecting" : "Detect", button: restart ? "Restart detection" : "Start detection", act: () => run(restart ? "Restarting" : "Starting", restart ? restartLive : startLive), guard: blocked,
      hint: mismatch ? "Detection is running with another camera set or resolution (maybe from Tracking). Restart stops that run and starts one for this calibration."
        : knobsStale ? `Detection was started elsewhere or with other blob settings. Restart stops that run and starts one with Min blob ${minArea} px / Threshold ${threshold}.`
        : `Start detection, hold the ${who} where all cameras see it, and tune each camera until it reads ${markers.length}/${markers.length} LEDs.` },
    { label: "Record wand", button: `Record wand · ${wandSeconds} s`, act: () => run("Recording", recordWand), guard: wandGuard,
      hint: `Press Record, then wave the ${who} slowly through the whole volume for ${wandSeconds} s.` },
    { label: "Set origin", button: "Set origin", act: () => run("Setting origin", setOrigin), guard: wandGuard,
      hint: `Lay the ${who} still on the floor where the world origin should be, then press Set origin.` },
  ] : [
    { label: "Cameras free", button: "Stop detection", act: () => run("Stopping", stopLive), guard: null, hint: "Detection holds the cameras. Stop it before a board capture." },
    { label: "Capture & solve", button: "Capture & solve", act: () => run("Capturing", captureAndSolve), guard: blocked,
      hint: "Lay the board flat where every camera sees all of it, then Capture & solve." },
  ];
  const current = wand ? (!detecting || restart ? 0 : !session.recorded ? 1 : !session.origin ? 2 : -1) : detecting ? 0 : session.captured ? -1 : 1;
  const step = current >= 0 ? steps[current] : null;
  const state = (i: number) => i === current ? "active" : current === -1 || i < current ? "done" : "upcoming";
  const hint = busy === "Recording" ? `Recording: wave the ${who} through the whole volume for ${wandSeconds} s…` : step?.hint
    ?? (wand ? "Calibrated and origin set. Check the 3D layout, then open Tracking." : "Board solve saved. Check the 3D layout, then open Tracking.");
  const reason = busy ? null : step?.guard ?? (wand && detecting ? `${ready}/${eligible.length} cameras see all ${markers.length} LEDs (Record needs 2)` : null);

  /* Plain CSS grid fills the area; each preview letterboxes the 4:3 frame
   * inside its cell (SVG viewBox / object-contain), so layout never depends on
   * a measurement. The one ResizeObserver only reads the cell width for dot and
   * label sizing; its result never changes the grid's size (no feedback loop). */
  const grid = useRef<HTMLDivElement>(null);
  // Camera previews form one regular block; the 3D layout is a separate view.
  const cols = cameraColumns(nodes.length);
  const rows = Math.max(1, Math.ceil(nodes.length / cols));
  const [cellW, setCellW] = useState(320);
  useEffect(() => {
    const el = grid.current; if (!el) return;
    const ro = new ResizeObserver(([e]) => setCellW(Math.max(120, Math.floor((e.contentRect.width - 12 * (cols - 1)) / cols))));
    ro.observe(el); return () => ro.disconnect();
  }, [cols]);
  const liveTune = wand && detecting; // while detecting, a committed value goes to that camera at once
  const field = "flex items-center gap-1.5 text-xs text-muted-foreground";

  return <div className="flex h-full min-h-0 gap-3">
    {/* Setup column: everything to configure, in the order it is used. */}
    <Card size="sm" className="flex min-h-0 w-[clamp(300px,27vw,380px)] shrink-0 flex-col gap-0 overflow-y-auto py-0" aria-label="Calibration setup">
      <Section n={1} title="Target">
        <Segmented label="Calibration target" value={target} disabled={!!busy} onChange={(v) => { setTarget(v); if (v !== "wand") setBoard((b) => ({ ...b, target: v })); }}
          options={[{ value: "wand", label: "IR wand" }, { value: "checkerboard_magenta", label: "Magenta board" }, { value: "checkerboard_ambiguous", label: "Plain board" }]} />
        <div className={field}>Resolution
          <Segmented size="sm" label="Resolution" value={resolution} disabled={detecting || !!busy} onChange={setResolution}
            options={[{ value: "qvga", label: "QVGA", title: "320×240" }, { value: "vga", label: "VGA", title: "640×480" }, { value: "hd", label: "HD", title: "1280×720" }]} />
          {detecting && <span className="text-[11px]">stop detection to change</span>}
        </div>
        {wand ? <div className="grid gap-1">
          <div className={field}><label htmlFor="wand-object">Wand object</label>
            <Button size="xs" variant="outline" className="ml-auto" disabled={!body || !!busy} onClick={() => bodies.data && body && setObjectDraft(editObjectDraft(bodies.data, bodies.data.indexOf(body)))}><Pencil />Edit</Button>
            <Button size="xs" variant={markers.length < 3 ? "default" : "outline"} disabled={!!busy} onClick={() => setObjectDraft(newObjectDraft())}><Plus />New object</Button></div>
            <NativeSelect id="wand-object" className="h-7 w-full text-xs text-foreground" value={body?.name ?? ""} disabled={!!busy || !bodies.data?.length} onChange={(e) => { setObjectName(e.target.value); setSession({ recorded: false, origin: false, captured: false }); /* a solve of another object must not unlock Set origin */ }}>
              {bodies.data?.length ? bodies.data.map((b) => <option key={b.name} value={b.name}>{b.name} · {b.points_mm.length} LEDs</option>) : <option value="">none saved</option>}
            </NativeSelect>
          <p className="text-[11px] text-muted-foreground">Calibrating with a checkerboard instead? Pick Magenta or Plain board above.</p>
        </div> : <details className="text-xs" open={!boardValid(board) || undefined}>
          <summary className="cursor-pointer text-muted-foreground"><span className="text-foreground">Board pattern</span> · {board.cols}×{board.rows} corners · {board.squareMm} mm {!boardValid(board) && <Badge variant="outline" className={TONE.bad}>fix</Badge>}</summary>
          <div className="pt-2"><BoardConfigCard embedded value={board} onChange={setBoard} disabled={!!busy} /></div>
        </details>}
      </Section>

      <Section n={2} title="Cameras" aside={<span className="text-muted-foreground">{detecting ? "Use locked while detecting · " : ""}{eligible.length}/{nodes.length} used</span>}>
        {nodes.length ? <div className="grid grid-cols-[auto_minmax(0,1fr)_4.5rem_3.5rem_auto] items-center gap-x-2 gap-y-1 text-xs" role="table" aria-label="Per-camera settings">
          <span role="columnheader" className="text-[11px] text-muted-foreground">Use</span><span role="columnheader" />
          <span role="columnheader" className="text-right text-[11px] text-muted-foreground" title="Exposure in sensor rows; hover a value for the shutter time">Exp. rows</span>
          <span role="columnheader" className="text-right text-[11px] text-muted-foreground">Gain</span><span role="columnheader" />
          {nodes.map((n) => {
            const id = n.node_id!, ok = usable.includes(n), used = ok && !excluded.includes(id), t = effective(id), r = readback(id);
            const status = rowStatus(id), shutter = formatShutter(t.exposure_lines, r?.row_period_ns ?? null);
            const commit = () => { if (liveTune && drafts[String(id)] && ids.includes(id)) tune.mutate(tuningFor([id])); };
            return <div key={id} role="row" className="contents">
              <input type="checkbox" aria-label={`Use Cam ${id}`} checked={used} disabled={!ok || !!busy || detecting} title={detecting ? "Stop detection to change which cameras take part" : undefined} onChange={(e) => setExcluded((x) => e.target.checked ? x.filter((v) => v !== id) : [...x, id])} />
              {ok ? <span className="min-w-0 truncate"><strong>Cam {id}</strong> <span className={status ? TEXT[status.tone] : "text-muted-foreground"} title={status?.text}>{status?.text ?? (t.source === "edited" ? (liveTune ? "Enter to apply" : "on Start") : "")}</span></span>
                : <span className="min-w-0 truncate"><strong>Cam {id}</strong> <button type="button" className="text-amber-400 underline-offset-2 hover:underline" title={!n.ip_address ? "No Wi-Fi address" : `No saved ${resolution.toUpperCase()} lens calibration`} onClick={() => onCalibrate(id)}>{!n.ip_address ? "no Wi-Fi" : "Calibrate lens →"}</button></span>}
              <NumberCell label={`Cam ${id} exposure rows`} value={t.exposure_lines} min={1} max={r?.max_exposure_rows ?? 983} edited={t.source === "edited"} disabled={!used} title={shutter ? `${shutter.text} (${shutter.fraction} s)` : "Sensor rows"}
                onChange={(v) => setDrafts((all) => ({ ...all, [String(id)]: { exposure_lines: v, gain: t.gain } }))} onCommit={commit} />
              <NumberCell label={`Cam ${id} gain`} value={t.gain} min={0} max={64} edited={t.source === "edited"} disabled={!used} title="0–64"
                onChange={(v) => setDrafts((all) => ({ ...all, [String(id)]: { exposure_lines: t.exposure_lines, gain: v } }))} onCommit={commit} />
              <Button size="icon-xs" variant="ghost" disabled={!used} aria-label={`Copy Cam ${id} settings to all cameras`} title="Copy to all cameras (a starting point: identical modules still differ)"
                onClick={() => { const all: Values = Object.fromEntries(ids.map((x) => [String(x), { exposure_lines: t.exposure_lines, gain: t.gain }])); setDrafts(all); if (liveTune) tune.mutate(all); }}><Copy /></Button>
            </div>;
          })}
        </div> : <p className="text-xs text-muted-foreground">No cameras online. Power the nodes and join the studio Wi-Fi.</p>}
        <p className="text-[11px] text-muted-foreground">{wand ? (liveTune ? "Enter or click away to apply a value to that camera now." : "Edits apply when detection starts.") : "Capture uses these values."} Too many blobs → lower; LEDs missing → raise.</p>
        {wand && <fieldset className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
          <legend className="sr-only">Blob detector, all cameras</legend>
          <label className="flex items-center gap-1.5" title="Smallest blob counted, 1–64 px">Min blob
            <Input type="number" min={1} max={64} className="h-7 w-14 text-xs" value={minArea} disabled={!!busy} onChange={(e) => setMinArea(Math.min(64, Math.max(1, Number(e.target.value) || 1)))} />px</label>
          <label className="flex items-center gap-1.5" title="Brightness cutoff 0–255">Threshold
            <Input type="number" min={0} max={255} className="h-7 w-16 text-xs" value={threshold} disabled={!!busy} onChange={(e) => setThreshold(Math.min(255, Math.max(0, Number(e.target.value) || 0)))} /></label>
          {knobsStale && <Badge variant="outline" className={TONE.warn}>restart to apply</Badge>}
        </fieldset>}
      </Section>

      {!wand && <Section n={3} title="Capture">
        <details className="text-xs">
          <summary className="cursor-pointer text-muted-foreground"><span className="text-foreground">Capture settings</span> · {capture.transport === "udp" ? "Wi-Fi" : "USB"} · {capture.fps || qualifiedFps || 15} fps · {capture.shutter.toUpperCase()} · JPEG q{capture.quality}</summary>
          <div className="pt-2"><CaptureConfigCard embedded mode="extrinsic" value={{ ...capture, resolution }} onChange={setCapture} qualifiedFps={qualifiedFps} disabled={!!busy} /></div>
        </details>
      </Section>}
    </Card>

    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
      {/* Action bar: the one next step, its reason, and the step pills. */}
      <Card size="sm" className="@container shrink-0 px-3 py-2">
        <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1">
          <ol className="flex min-w-0 items-center gap-1 overflow-hidden whitespace-nowrap text-xs" aria-label="Steps">{steps.map((s, i) => {
            const st = state(i);
            return <li key={s.label} title={s.label} aria-current={st === "active" ? "step" : undefined} className={`flex items-center gap-1 rounded-full px-2 py-0.5 ${st === "active" && step?.guard && !busy ? "bg-amber-500/20 font-medium text-amber-300 ring-1 ring-amber-500/50" : st === "active" ? "bg-primary font-medium text-primary-foreground" : st === "done" ? "bg-emerald-500/15 text-emerald-400" : "text-muted-foreground ring-1 ring-border"}`}>
              {st === "done" ? <Check className="size-3" /> : <span>{i + 1}</span>}<span className={st === "active" ? "" : "hidden @2xl:inline"}>{s.label}</span></li>;
          })}</ol>
          <div className="flex items-center gap-2">
            {wand && detecting && <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => run("Stopping", stopLive)}><Square /> Stop detection</Button>}
            {wand && current === 1 && <label className={field}>for<Input type="number" min={5} max={120} className="h-7 w-14 text-xs" value={wandSeconds} disabled={!!busy} onChange={(e) => setWandSeconds(Math.min(120, Math.max(5, Number(e.target.value) || 5)))} />s</label>}
            {wand && (current === 2 || current === -1) && <Button size="sm" variant="link" disabled={!!wandGuard} title={wandGuard ?? undefined} onClick={steps[1].act}>Record again</Button>}
            {step ? <Button className="min-w-44" disabled={!!busy || !!step.guard} title={step.guard ?? undefined} onClick={step.act}>
              {busy ? <LoaderCircle className="animate-spin" /> : wand && current === 0 ? <Play /> : null}{busy ? `${busy}…` : step.button}
            </Button> : <Link to="/tracking" className={`${buttonVariants()} min-w-44`}>Open Tracking →</Link>}
          </div>
          <p role="status" className={`col-span-2 line-clamp-2 h-8 min-w-0 text-xs leading-4 ${mutation.error ? "text-destructive" : reason && step?.guard ? "text-amber-400" : "text-muted-foreground"}`} title={String(mutation.error ?? reason ?? hint)}>
            {mutation.error ? String(mutation.error) : reason ? `${reason} · ${hint}` : hint}</p>
        </div>
      </Card>

      <div className="flex shrink-0 items-center justify-between gap-3 text-xs">
        <span className="font-medium">{view === "cameras" ? `Camera views · ${nodes.length}` : "Saved 3D layout"}</span>
        <Segmented label="View" size="sm" value={view} onChange={setView} options={[{ value: "cameras", label: "Cameras" }, { value: "layout", label: "3D layout" }]} />
      </div>
      <div className="relative min-h-0 flex-1">
        <div ref={grid} className={`grid h-full gap-3 ${view === "layout" ? "invisible" : ""}`} style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`, gridTemplateRows: `repeat(${rows}, minmax(0, 1fr))` }}>
          {nodes.map((n) => { const id = n.node_id!; return <CameraTile key={id} id={id} width={cellW} used={ids.includes(id)} leds={markers.length} wand={wand} live={detecting}
            detection={detections[id]} frame={frames[id]} frameError={frameErrors[id]} pose={solution?.extrinsics.find((x) => x.camera_id === id)?.reproj_error} solved={!!solution} status={rowStatus(id)} />; })}
        </div>
        {view === "layout" && <div className="absolute inset-0 overflow-hidden rounded-xl border bg-muted">
          <AreaView cams={rig} tracks={[]} bodies={[]} detections={[]} showRays={false} showVelocity={false} highlight={null} viewCam={null} now={0} />
          <span className="pointer-events-none absolute left-2 top-1.5 text-xs font-medium text-muted-foreground">3D layout · {solution ? `${rig.length} posed${saved.data?.extrinsics_solved_unix_ms ? ` · ${ago(saved.data.extrinsics_solved_unix_ms)}` : ""}` : "no solution"}</span>
        </div>}
        {notes.length > 0 && <div className="absolute inset-x-2 bottom-1.5 max-h-[40%] overflow-y-auto rounded bg-background/80 p-1 text-[11px]">{notes.map((t) => <p key={t}>{t}</p>)}</div>}
      </div>
    </div>
    <ObjectEditor draft={objectDraft} setDraft={setObjectDraft} onSaved={(name) => { setObjectName(name ?? undefined); setSession({ recorded: false, origin: false, captured: false }); }} />
  </div>;
}
