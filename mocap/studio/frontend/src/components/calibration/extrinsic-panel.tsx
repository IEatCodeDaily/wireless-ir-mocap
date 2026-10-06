import { useEffect, useRef, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { AreaView, rigCameras } from "@/app/tracking/area-view";
import { PerCameraTuning, type NodeTuning } from "@/components/per-camera-tuning";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { BoardConfigCard, CaptureConfigCard, boardValid, type Board, type Capture } from "./config";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { LoaderCircle } from "lucide-react";
import { cameraRecords, parseConstellation, readyIntrinsic, simulated, trackingMismatch } from "./records";
import { DetectionView } from "@/components/detection-view";
import { Input } from "@/components/ui/input";

type Pose = { camera_id: number; R: number[][]; t: number[]; reproj_error: number };
const initialBoard: Board = { cols: 9, rows: 7, squareMm: 30, target: "ir_constellation", constellation: "0,0,0\n100,0,0\n0,100,0\n0,0,100" };
const initialCapture: Capture = { resolution: "vga", transport: "udp", fps: 0, frames: 30, shutter: "frex", quality: 12, exposure: 300, gain: 8, targetFrames: 20, hmirror: false, vflip: true };

function Step({ number, title, summary, open, onOpen, children }: { number: number; title: string; summary?: ReactNode; open: boolean; onOpen: () => void; children: ReactNode }) {
  return <Card size="sm" className="shrink-0 gap-0 py-0">
    <button type="button" aria-expanded={open} onClick={onOpen} className="flex w-full items-center gap-2 px-3 py-2.5 text-left">
      <span className={`grid size-5 shrink-0 place-items-center rounded-full text-[11px] font-semibold ${open ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground"}`}>{number}</span>
      <span className="text-sm font-medium">{title}</span>
      <span className="ml-auto min-w-0 truncate text-xs text-muted-foreground">{summary}</span>
    </button>
    {open && <CardContent className="space-y-3 border-t px-3 py-3">{children}</CardContent>}
  </Card>;
}

function base64(bytes: Uint8Array) {
  // HD/FHD JPEGs overflow the argument limit of String.fromCharCode(...bytes).
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
  return btoa(binary);
}

export default function ExtrinsicPanel({ onCalibrate }: { onCalibrate: (id: number) => void }) {
  const nodes = useStore((s) => s.nodes).filter((n) => n.online && n.node_id != null);
  const history = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory });
  const [board, setBoard] = useState<Board>(initialBoard);
  // The constellation is a saved object (rigid_bodies.json): load it on open, save edits back under a name.
  const bodies = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies, staleTime: Infinity });
  const [objectName, setObjectName] = useState("Calibrator");
  const loadedBody = useRef(false);
  useEffect(() => {
    const body = bodies.data?.find((b) => b.name === "Calibrator") ?? bodies.data?.[0];
    if (loadedBody.current || !body) return;
    loadedBody.current = true;
    setObjectName(body.name);
    setBoard((b) => ({ ...b, constellation: body.points_mm.map((p) => p.join(",")).join("\n") }));
  }, [bodies.data]);
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const detecting = system.data?.tracking?.running ?? false;
  const [capture, setCapture] = useState<Capture>(initialCapture);
  const saved = useQuery({ queryKey: ["saved-calibration"], queryFn: api.savedCalibration });
  const [poses, setPoses] = useState<Pose[]>([]);
  const [nodeTuning, setNodeTuning] = useState<Record<string, NodeTuning>>({});
  const [sessionSolvedAt, setSessionSolvedAt] = useState(0);
  const [frames, setFrames] = useState<Record<number, string>>({});
  const urls = useRef<Record<number, string>>({});
  const [errors, setErrors] = useState<Record<number, string>>({});
  const [blobs, setBlobs] = useState<Record<number, [number, number, number][]>>({});
  const [error, setError] = useState("");
  const client = useQueryClient();
  useEffect(() => () => Object.values(urls.current).forEach((url) => URL.revokeObjectURL(url)), []);
  // Only a camera-stream sweep qualifies JPEG capture; tracking sweeps measure the dots-only stream (35 vs ~15 fps at VGA).
  const qualifiedFps = [...(history.data ?? [])].reverse().filter((h) => (h.request.stream ?? "camera") === "camera").flatMap((h) => h.report.profiles).find((p) => p.resolution === capture.resolution)?.fps;
  const calibrated = nodes.filter((n) => readyIntrinsic(saved.data, n.node_id!, capture.resolution));
  const eligible = calibrated.filter((n) => n.ip_address);
  // Only calibrated cameras are captured, so an uncalibrated one cannot break the solve; requiring all of them blocked 3-of-4 rigs.
  const ready = saved.isSuccess && eligible.length >= 2;
  const activePoses = saved.data?.extrinsics && (saved.data.extrinsics_solved_unix_ms ?? 0) >= sessionSolvedAt
    ? saved.data.extrinsics.extrinsics : poses;
  const frameSize = ({ qvga: [320, 240], vga: [640, 480], hd: [1280, 720], fhd: [1920, 1080] } as Record<string, number[]>)[capture.resolution] ?? [640, 480];
  const mutation = useMutation({ mutationFn: async (operation: () => Promise<void>) => operation(), onMutate: () => setError(""), onError: (e) => setError(e instanceof Error ? e.message : String(e)), onSettled: () => client.invalidateQueries({ queryKey: ["system-status"] }) });
  const run = (op: () => Promise<void>) => mutation.mutate(op);
  const blocked = mutation.isPending ? "Operation in progress" : saved.isPending ? "Checking saved intrinsics" : saved.isError ? "Saved calibrations unavailable" : !ready ? "Need two online cameras with matching real intrinsics and Wi-Fi IPs" : !boardValid(board) ? "Correct the target settings" : null;
  const [wandSeconds, setWandSeconds] = useState(30);
  const [wandNotes, setWandNotes] = useState<string[]>([]);
  const constellation = parseConstellation(board.constellation);
  const markers = () => {
    if (constellation.error) throw new Error(constellation.error);
    return constellation.points;
  };
  // Wand modes read the live centroid stream, so tracking must be running at the capture resolution on exactly these cameras.
  const ensureTracking = async () => {
    const ids = eligible.map((n) => n.node_id!);
    const status = await api.trackingStatus();
    const mismatch = trackingMismatch(status, capture.resolution, ids);
    if (mismatch) throw new Error(mismatch);
    if (!status.running) await api.startTracking({ target_node_ids: ids, resolution: capture.resolution });
    await client.invalidateQueries({ queryKey: ["system-status"] });
  };
  const saveObject = async () => {
    const points_mm = markers();
    const name = objectName.trim();
    if (!name) throw new Error("Name the object before saving it.");
    const list = bodies.data ?? [];
    const next = list.some((b) => b.name === name) ? list.map((b) => (b.name === name ? { ...b, points_mm } : b)) : [...list, { name, points_mm, enabled: true }];
    client.setQueryData(["rigid-bodies"], await api.saveRigidBodies(next));
    setWandNotes([`Saved "${name}" as a tracking object (${points_mm.length} markers)`]);
  };
  const recordWand = async () => {
    await ensureTracking();
    const r = await api.solveWand({ markers_mm: markers(), seconds: wandSeconds });
    setPoses(r.solution.extrinsics); // wand route already converts solver metres to saved mm
    setSessionSolvedAt(Date.now());
    await client.invalidateQueries({ queryKey: ["saved-calibration"] });
    setWandNotes([`RMS ${r.rms_px.toFixed(2)} px · ${r.ticks} ticks from ${r.packets} packets`, ...r.notes]);
  };
  const zeroWorld = async () => {
    await ensureTracking();
    const r = await api.zeroWorld({ markers_mm: markers(), seconds: 1 });
    setPoses(r.solution.extrinsics); // wand route already converts solver metres to saved mm
    setSessionSolvedAt(Date.now());
    await client.invalidateQueries({ queryKey: ["saved-calibration"] });
    setWandNotes([`World origin set from ${r.ticks} ticks`, ...r.notes]);
  };
  const captureAndSolve = async () => {
    if (!ready) throw new Error("At least two online cameras with saved intrinsics and Wi-Fi IPs are required.");
    if (!boardValid(board)) throw new Error("Correct the board dimensions before capture.");
    const fps = capture.fps || qualifiedFps || 15;
    if (fps < 1 || fps > 120 || capture.frames < 1 || capture.frames > 200) throw new Error("FPS must be 1–120 and frames per camera 1–200.");
    const constellationPoints = board.target === "ir_constellation" ? markers() : [];
    Object.values(urls.current).forEach((url) => URL.revokeObjectURL(url)); urls.current = {}; setFrames({}); setErrors({}); setBlobs({});
    // Configure resolution before capture; the solve endpoint does not accept a resolution.
    const { session } = await api.startCameraSession({ resolution: capture.resolution, transport: capture.transport, capture_fps: fps, synchronized: true, shutter_mode: capture.shutter, prefer_jpeg: true, jpeg_quality: capture.quality, exposure_lines: capture.exposure, gain: capture.gain, white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, target_node_ids: eligible.map((n) => n.node_id!), node_tuning: nodeTuning });
    // Frame GET starts the configured synchronized stream on each eligible node.
    const attempts = await Promise.allSettled(eligible.map(async (n) => {
      const frame = await api.frame(n.port, n.ip_address!, session, true);
      if (frame.format !== "jpeg") throw new Error(`Node ${n.node_id} returned grayscale; solver needs JPEG.`);
      const [width, height] = ({ qvga: [320, 240], vga: [640, 480], hd: [1280, 720], fhd: [1920, 1080] } as Record<string, number[]>)[capture.resolution];
      if (frame.width !== width || frame.height !== height) throw new Error(`Node ${n.node_id} returned ${frame.width}×${frame.height}, expected ${width}×${height}. Capture was not solved with the selected resolution.`);
      const url = URL.createObjectURL(new Blob([frame.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" }));
      urls.current[n.node_id!] = url; setFrames((current) => ({ ...current, [n.node_id!]: url }));
      return { camera_id: n.node_id!, jpeg_base64: base64(frame.data) };
    }));
    const captured = attempts.flatMap((r, i) => {
      if (r.status === "fulfilled") return [r.value];
      setErrors((current) => ({ ...current, [eligible[i].node_id!]: String(r.reason) })); return [];
    });
    if (captured.length < 2) throw new Error("Fewer than two JPEG frames captured. Check the per-camera errors.");
    if (board.target === "ir_constellation") {
      const found = await api.detectExtrinsicBlobs(captured);
      setBlobs(Object.fromEntries(found.map((f) => [f.camera_id, f.blobs])));
      // A still 3-LED pose is ambiguous (P3P has up to 4 exact solutions); the wand solve is the path for it.
      if (constellationPoints.length < 4) throw new Error(`Frames captured and detections drawn. A still ${constellationPoints.length}-LED constellation cannot fix a camera pose (need 4..8 LEDs). For the L: "Record wand & solve" while moving it, then "Zero world coordinate" with it lying still.`);
    }
    const solved = await api.solveExtrinsics({ target: board.target, cols: board.cols, rows: board.rows, square_size_mm: board.squareMm, constellation_points_mm: constellationPoints, frames: captured });
    setPoses(solved.extrinsics);
    setSessionSolvedAt(Date.now());
    await client.invalidateQueries({ queryKey: ["saved-calibration"] });
  };
  const [step, setStep] = useState(5);
  const ir = board.target === "ir_constellation";
  const tuned = Object.values(nodeTuning).filter((t) => t.exposure_lines != null || t.gain != null).length;
  const s = (n: number) => ({ number: n, open: step === n, onOpen: () => setStep(step === n ? 0 : n) });
  /* Fills the window under the page header: the left pane (3D + live view)
   * takes the spare width, the steps scroll in their own column. */
  return <div className="flex h-full min-h-0 flex-col gap-4 xl:flex-row">
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
      <div className="relative min-h-[280px] flex-1 overflow-hidden rounded-xl border bg-muted">
        {activePoses.length ? <AreaView cams={rigCameras(activePoses, saved.data, capture.resolution)} tracks={[]} bodies={[]} detections={[]} showRays={false} showVelocity={false} highlight={null} viewCam={null} now={Date.now()} /> : <p className="grid h-full place-items-center p-6 text-center text-sm text-muted-foreground">No saved solution yet. Calibrate to place the cameras.</p>}
        <span className="pointer-events-none absolute left-3 top-2 text-xs font-medium text-muted-foreground">3D layout · {activePoses.length} camera{activePoses.length === 1 ? "" : "s"} posed</span>
      </div>
      {ir && detecting && <div className="max-h-[45%] shrink-0 overflow-auto rounded-xl border p-3"><DetectionView nodeIds={eligible.map((n) => n.node_id!)} /></div>}
      {(Object.keys(frames).length > 0 || Object.keys(errors).length > 0) && <div className="max-h-[45%] shrink-0 overflow-auto rounded-xl border p-3"><div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">{eligible.map((n) => <div key={n.node_id}><p className="text-xs">Node {n.node_id}</p><div className="relative flex aspect-[4/3] items-center justify-center rounded border bg-muted">{frames[n.node_id!] ? <><img src={frames[n.node_id!]} alt={`Node ${n.node_id} captured frame`} className="h-full w-full object-contain" />{blobs[n.node_id!] && <svg viewBox={`0 0 ${frameSize[0]} ${frameSize[1]}`} className="pointer-events-none absolute inset-0 h-full w-full" preserveAspectRatio="xMidYMid meet" aria-label={`${blobs[n.node_id!].length} detected points`}>{blobs[n.node_id!].map(([x, y], i) => <g key={i}><circle cx={x} cy={y} r={8} fill="none" stroke="#22d3ee" strokeWidth={2} /><text x={x + 10} y={y - 8} fill="#22d3ee" fontSize={14}>{i + 1}</text></g>)}</svg>}</> : <Badge variant="outline" className="text-amber-500">{errors[n.node_id!] ?? "Waiting"}</Badge>}</div></div>)}</div></div>}
    </div>
    <div className="flex min-h-0 w-full shrink-0 flex-col gap-2 overflow-y-auto pr-1 xl:w-[440px]">
      <Step {...s(1)} title="Cameras" summary={`${calibrated.length}/${nodes.length} with intrinsics`}>{nodes.map((n) => {
        const matching = cameraRecords(saved.data, n.node_id!).filter((entry) => entry.record?.resolution === capture.resolution);
        const real = readyIntrinsic(saved.data, n.node_id!, capture.resolution);
        const reason = real ? n.ip_address ? `✓ Saved ${capture.resolution.toUpperCase()} intrinsics${typeof real.record?.solution.rms === "number" ? ` · ${real.record.solution.rms.toFixed(2)} px` : ""}` : "! No Wi-Fi IP" : matching.filter((entry) => !simulated(entry)).length > 1 ? `! Multiple real ${capture.resolution.toUpperCase()} records for this camera; delete one` : matching.length && matching.every(simulated) ? `! ${capture.resolution.toUpperCase()} intrinsic simulated — calibrate the real camera` : matching.length ? "! Invalid saved intrinsic record" : `! No saved ${capture.resolution.toUpperCase()} intrinsics`;
        return <div key={n.node_id} className="flex items-center justify-between gap-2 text-sm"><span>Node {n.node_id} · {saved.isPending ? "Checking saved records…" : saved.isError ? "Could not load saved calibrations" : reason}</span>{!real && <Button size="sm" variant="outline" onClick={() => onCalibrate(n.node_id!)}>Calibrate →</Button>}</div>;
      })}{!nodes.length && <Badge variant="outline">No cameras online</Badge>}</Step>
      <Step {...s(2)} title="Target" summary={ir ? `IR · ${constellation.points.length} LEDs · ${objectName}` : `Board ${board.cols}×${board.rows} · ${board.squareMm} mm`}>
        <BoardConfigCard embedded value={board} onChange={setBoard} showTargetSelect disabled={mutation.isPending}>
      {ir && <div className="space-y-2"><p className="text-sm font-medium">Calibrator object</p>
        {!!bodies.data?.length && <div className="flex flex-wrap gap-1">{bodies.data.map((b) => <Button key={b.name} size="sm" variant={b.name === objectName ? "default" : "outline"} disabled={mutation.isPending} onClick={() => { setObjectName(b.name); setBoard({ ...board, constellation: b.points_mm.map((p) => p.join(",")).join("\n") }); }}>{b.name} · {b.points_mm.length}</Button>)}</div>}
        <div className="flex gap-2"><Input aria-label="Object name" value={objectName} onChange={(e) => setObjectName(e.target.value)} disabled={mutation.isPending} /><Button variant="outline" disabled={mutation.isPending} onClick={() => run(saveObject)}>Save as object</Button></div>
      </div>}
        </BoardConfigCard>
      </Step>
      <Step {...s(3)} title="Capture setup" summary={`${capture.resolution.toUpperCase()} · ${capture.fps || qualifiedFps || "default"} fps · ${capture.shutter.toUpperCase()}`}>
        <CaptureConfigCard embedded mode="extrinsic" value={capture} onChange={setCapture} nodeCount={eligible.length} qualifiedFps={qualifiedFps} disabled={mutation.isPending} />
      </Step>
      <Step {...s(4)} title="Exposure per camera" summary={tuned ? `${tuned} camera${tuned === 1 ? "" : "s"} overridden` : "fleet default"}>
        <PerCameraTuning nodeIds={eligible.map((n) => n.node_id!)} value={nodeTuning} onChange={setNodeTuning} />
      </Step>
      <Step {...s(5)} title={ir ? "Detect & record wand" : "Capture & solve"} summary={detecting ? <Badge variant="outline" className="text-emerald-400">detecting</Badge> : activePoses.length ? `${activePoses.length} posed` : undefined}>
        {ir && <div className="flex flex-wrap items-center gap-2"><Button variant={detecting ? "outline" : "default"} disabled={!detecting && !!blocked} title={blocked ?? undefined} onClick={() => run(detecting ? async () => { await api.stopTracking(); } : ensureTracking)}>{detecting ? "Stop detection" : "Start detection"}</Button><span className="text-xs text-muted-foreground">Live blobs show on the left; every camera must see all {constellation.points.length} LEDs.</span></div>}
        {ir && <div className="flex items-end gap-2"><div className="w-24"><label htmlFor="wand-seconds" className="text-xs">Record (s)</label><Input id="wand-seconds" type="number" min={5} max={120} value={wandSeconds} onChange={(e) => setWandSeconds(Number(e.target.value))} disabled={mutation.isPending} /></div><Button className="min-w-0 flex-1" disabled={!!blocked || wandSeconds < 5 || wandSeconds > 120} title={blocked ?? (wandSeconds < 5 || wandSeconds > 120 ? "Use 5–120 seconds" : undefined)} onClick={() => run(recordWand)}>{mutation.isPending && <LoaderCircle className="mr-2 size-4 shrink-0 animate-spin" />}Record wand & solve</Button></div>}
        {(!ir || constellation.points.length >= 4) && <Button className="w-full" disabled={!!blocked} title={blocked ?? undefined} onClick={() => run(captureAndSolve)}>{mutation.isPending && <LoaderCircle className="mr-2 size-4 shrink-0 animate-spin" />}Capture & solve</Button>}
        {(blocked || (ir && (wandSeconds < 5 || wandSeconds > 120))) && <Badge variant="outline" className="text-amber-500">{blocked ?? "Use 5–120 seconds"}</Badge>}
        {ir && <div className="flex flex-wrap items-center gap-2 border-t pt-3"><Button variant="secondary" disabled={!!blocked || !activePoses.length} title={blocked ?? (!activePoses.length ? "Solve extrinsics first" : undefined)} onClick={() => run(zeroWorld)}>Zero world coordinate</Button><span className="text-xs text-muted-foreground">Hold the calibrator still at the origin.</span></div>}
        {wandNotes.map((n) => <p key={n} className="text-xs">{n}</p>)}
      </Step>
      <Step {...s(6)} title="Result" summary={activePoses.length ? `worst ${Math.max(...activePoses.map((p) => p.reproj_error)).toFixed(2)} px` : "no solution"}>
        {activePoses.length ? activePoses.map((p) => <div key={p.camera_id} className="flex flex-wrap items-center justify-between gap-2 rounded border p-2 text-xs"><span>cam {p.camera_id} · t=[{p.t.map((v) => v.toFixed(0)).join(", ")}] mm</span><Badge variant="outline">{p.reproj_error.toFixed(2)} px · {p.reproj_error < 0.5 ? "Good" : p.reproj_error <= 1 ? "Fair" : "Re-calibrate"}</Badge></div>) : <Badge variant="outline">No solution yet</Badge>}
      </Step>
      {error && <Card size="sm" className="shrink-0 border-destructive/50 bg-destructive/5"><CardContent role="alert" className="text-sm text-destructive whitespace-pre-wrap">{error}</CardContent></Card>}
    </div>
  </div>;
}
