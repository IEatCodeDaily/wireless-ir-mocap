import { Suspense, useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Canvas } from "@react-three/fiber";
import { OrbitControls, Html, Line } from "@react-three/drei";
import * as THREE from "three";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { BoardConfigCard, CaptureConfigCard, boardValid, type Board, type Capture } from "./config";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { LoaderCircle } from "lucide-react";
import { cameraRecords, readyIntrinsic, simulated } from "./records";
import { DetectionView } from "@/components/detection-view";
import { Input } from "@/components/ui/input";

type Pose = { camera_id: number; R: number[][]; t: number[]; reproj_error: number };
const initialBoard: Board = { cols: 9, rows: 7, squareMm: 30, target: "ir_constellation", constellation: "0,0,0\n100,0,0\n0,100,0\n0,0,100" };
const initialCapture: Capture = { resolution: "vga", transport: "udp", fps: 0, frames: 30, shutter: "frex", quality: 12, exposure: 300, gain: 8, targetFrames: 20, hmirror: false, vflip: true };

function CameraFrustum({ pose, color }: { pose: Pose; color: string }) {
  const pos = new THREE.Vector3(pose.t[0] * 0.001, pose.t[1] * 0.001, pose.t[2] * 0.001);
  const r = pose.R;
  const rotation = new THREE.Matrix3().set(r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2]);
  const tip = pos.clone().add(new THREE.Vector3(0, 0, -1).applyMatrix3(rotation.transpose()).multiplyScalar(0.2));
  return <group><Line points={[pos, tip]} color={color} lineWidth={2} /><mesh position={pos}><boxGeometry args={[0.03, 0.03, 0.04]} /><meshStandardMaterial color={color} /></mesh><Html position={pos} distanceFactor={8} occlude><div className="rounded bg-muted px-2 py-1 text-xs font-mono">cam {pose.camera_id}</div></Html></group>;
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
  const frameSize = ({ qvga: [320, 240], vga: [640, 480], hd: [1280, 720], fhd: [1920, 1080] } as Record<string, number[]>)[capture.resolution] ?? [640, 480];
  const mutation = useMutation({ mutationFn: async (operation: () => Promise<void>) => operation(), onMutate: () => setError(""), onError: (e) => setError(e instanceof Error ? e.message : String(e)), onSettled: () => client.invalidateQueries({ queryKey: ["system-status"] }) });
  const run = (op: () => Promise<void>) => mutation.mutate(op);
  const [wandSeconds, setWandSeconds] = useState(30);
  const [wandNotes, setWandNotes] = useState<string[]>([]);
  const markers = () => board.constellation.trim().split(/\n+/).map((line) => {
    const v = line.split(/[,\s]+/).filter(Boolean).map(Number);
    if (v.length !== 3 || v.some((n) => !Number.isFinite(n))) throw new Error(`Invalid marker point: ${line}`);
    return v as [number, number, number];
  });
  // Wand modes read the live centroid stream, so tracking must be running at the capture resolution.
  const ensureTracking = async () => {
    const status = await api.trackingStatus();
    if (!status.running) await api.startTracking({ target_node_ids: eligible.map((n) => n.node_id!), resolution: capture.resolution });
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
  const toMm = (e: { camera_id: number; R: number[][]; t: number[]; reproj_error: number }[]) => e.map((p) => ({ ...p, t: p.t.map((v) => v * 1000) }));
  const recordWand = async () => {
    await ensureTracking();
    const r = await api.solveWand({ markers_mm: markers(), seconds: wandSeconds });
    setPoses(toMm(r.solution.extrinsics));
    setWandNotes([`RMS ${r.rms_px.toFixed(2)} px · ${r.ticks} ticks from ${r.packets} packets`, ...r.notes]);
  };
  const zeroWorld = async () => {
    await ensureTracking();
    const r = await api.zeroWorld({ markers_mm: markers(), seconds: 1 });
    setPoses(toMm(r.solution.extrinsics));
    setWandNotes([`World origin set from ${r.ticks} ticks`, ...r.notes]);
  };
  const captureAndSolve = async () => {
    if (!ready) throw new Error("At least two online cameras with saved intrinsics and Wi-Fi IPs are required.");
    if (!boardValid(board)) throw new Error("Correct the board dimensions before capture.");
    const fps = capture.fps || qualifiedFps || 15;
    if (fps < 1 || fps > 120 || capture.frames < 1 || capture.frames > 200) throw new Error("FPS must be 1–120 and frames per camera 1–200.");
    const constellationPoints = board.target === "ir_constellation" ? board.constellation.trim().split(/\n+/).map((line) => {
      const values = line.split(",").map(Number);
      if (values.length !== 3 || values.some((n) => !Number.isFinite(n))) throw new Error(`Invalid constellation point: ${line}`);
      return values as [number, number, number];
    }) : [];
    Object.values(urls.current).forEach((url) => URL.revokeObjectURL(url)); urls.current = {}; setFrames({}); setErrors({}); setBlobs({});
    // Configure resolution before capture; the solve endpoint does not accept a resolution.
    const { session } = await api.startCameraSession({ resolution: capture.resolution, transport: capture.transport, capture_fps: fps, synchronized: true, shutter_mode: capture.shutter, prefer_jpeg: true, jpeg_quality: capture.quality, exposure_lines: capture.exposure, gain: capture.gain, white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, target_node_ids: eligible.map((n) => n.node_id!) });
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
    await client.invalidateQueries({ queryKey: ["saved-calibration"] });
  };
  return <div className="grid gap-6 xl:grid-cols-[1fr_380px]">
    <div className="space-y-6"><Card><CardHeader><CardTitle>3D layout</CardTitle></CardHeader><CardContent><div className="h-[420px] rounded-md border bg-muted"><Canvas camera={{ position: [2, 1.5, 2], fov: 50 }}><Suspense fallback={null}><ambientLight intensity={0.5} /><pointLight position={[2, 2, 2]} intensity={0.5} /><gridHelper args={[4, 20, 0x333333, 0x222222]} />{poses.map((pose, i) => <CameraFrustum key={pose.camera_id} pose={pose} color={["#5b9dff", "#4ade80", "#fbbf24", "#f87171"][i % 4]} />)}{!poses.length && <Html center><div className="rounded bg-muted p-2 text-xs">Capture a shared static board and solve to place cameras here.</div></Html>}<OrbitControls makeDefault /></Suspense></Canvas></div></CardContent></Card>
      {board.target === "ir_constellation" && <Card><CardHeader><CardTitle>Live detection</CardTitle></CardHeader><CardContent className="space-y-3">
        <div className="flex gap-2"><Button disabled={detecting || !ready || mutation.isPending} onClick={() => run(ensureTracking)}>{detecting ? "Detecting" : "Start detection"}</Button><Button variant="destructive" disabled={!detecting || mutation.isPending} onClick={() => run(async () => { await api.stopTracking(); })}>Stop</Button></div>
        {detecting ? <DetectionView nodeIds={eligible.map((n) => n.node_id!)} /> : <p className="text-xs text-muted-foreground">Start detection to see each camera's blobs before recording. Every camera must show exactly {(() => { try { return markers().length; } catch { return "N"; } })()} blobs for a tick to count.</p>}
      </CardContent></Card>}
      <Card><CardHeader><CardTitle>Captured frames</CardTitle></CardHeader><CardContent>{Object.keys(frames).length || Object.keys(errors).length ? <div className="grid gap-4 sm:grid-cols-2">{eligible.map((n) => <div key={n.node_id}><p className="mb-2 font-mono text-xs">Node {n.node_id}</p><div className="relative flex aspect-[4/3] items-center justify-center rounded border bg-muted">{frames[n.node_id!] ? <><img src={frames[n.node_id!]} alt={`Node ${n.node_id} captured frame`} className="h-full w-full object-contain" />{blobs[n.node_id!] && <svg viewBox={`0 0 ${frameSize[0]} ${frameSize[1]}`} className="pointer-events-none absolute inset-0 h-full w-full" preserveAspectRatio="xMidYMid meet" aria-label={`${blobs[n.node_id!].length} detected points`}>{blobs[n.node_id!].map(([x, y], i) => <g key={i}><circle cx={x} cy={y} r={8} fill="none" stroke="#22d3ee" strokeWidth={2} /><text x={x + 10} y={y - 8} fill="#22d3ee" fontSize={14} fontFamily="monospace">{i + 1}</text></g>)}</svg>}</> : <span className="p-2 text-xs text-destructive">{errors[n.node_id!] ?? "Waiting…"}</span>}</div>{blobs[n.node_id!] && <p className="font-mono text-xs">{blobs[n.node_id!].length} point{blobs[n.node_id!].length === 1 ? "" : "s"} detected</p>}{poses.find((p) => p.camera_id === n.node_id) && <p className="font-mono text-xs">{poses.find((p) => p.camera_id === n.node_id)!.reproj_error.toFixed(2)} px</p>}</div>)}</div> : <p className="text-sm text-muted-foreground">No frames captured yet. Point every camera at the same static board, with the magenta origin visible.</p>}</CardContent></Card>
    </div><div className="space-y-6">
      <Card><CardHeader><CardTitle>Ready to solve · {calibrated.length} of {nodes.length} cameras</CardTitle></CardHeader><CardContent className="space-y-2">{nodes.map((n) => {
        const matching = cameraRecords(saved.data, n.node_id!).filter((entry) => entry.record?.resolution === capture.resolution);
        const real = readyIntrinsic(saved.data, n.node_id!, capture.resolution);
        const reason = real ? n.ip_address ? `✓ Saved ${capture.resolution.toUpperCase()} intrinsics${typeof real.record?.solution.rms === "number" ? ` · ${real.record.solution.rms.toFixed(2)} px` : ""}` : "! No Wi-Fi IP" : matching.filter((entry) => !simulated(entry)).length > 1 ? `! Multiple real ${capture.resolution.toUpperCase()} records for this camera; delete one` : matching.length && matching.every(simulated) ? `! ${capture.resolution.toUpperCase()} intrinsic simulated — calibrate the real camera` : matching.length ? "! Invalid saved intrinsic record" : `! No saved ${capture.resolution.toUpperCase()} intrinsics`;
        return <div key={n.node_id} className="flex items-center justify-between gap-2 text-sm"><span>Node {n.node_id} · {saved.isPending ? "Checking saved records…" : saved.isError ? "Could not load saved calibrations" : reason}</span>{!real && <Button size="sm" variant="outline" onClick={() => onCalibrate(n.node_id!)}>Calibrate →</Button>}</div>;
      })}{!nodes.length && <p className="text-sm text-muted-foreground">No cameras online.</p>}<p className="text-xs text-muted-foreground">Only real host calibration records at the selected resolution count. Simulated records cannot qualify a real capture.</p></CardContent></Card>
      <BoardConfigCard value={board} onChange={setBoard} showTargetSelect disabled={mutation.isPending} />
      {board.target === "ir_constellation" && <Card><CardHeader><CardTitle>Calibrator object</CardTitle></CardHeader><CardContent className="space-y-2">
        {!!bodies.data?.length && <div className="flex flex-wrap gap-1">{bodies.data.map((b) => <Button key={b.name} size="sm" variant={b.name === objectName ? "default" : "outline"} disabled={mutation.isPending} onClick={() => { setObjectName(b.name); setBoard({ ...board, constellation: b.points_mm.map((p) => p.join(",")).join("\n") }); }}>{b.name} · {b.points_mm.length}</Button>)}</div>}
        <div className="flex gap-2"><Input aria-label="Object name" value={objectName} onChange={(e) => setObjectName(e.target.value)} disabled={mutation.isPending} /><Button variant="outline" disabled={mutation.isPending} onClick={() => run(saveObject)}>Save as object</Button></div>
        <p className="text-xs text-muted-foreground">Saved objects are tracked as rigid bodies on the Tracking page. The LED coordinates above load from the selected object.</p>
      </CardContent></Card>}<CaptureConfigCard mode="extrinsic" value={capture} onChange={setCapture} nodeCount={eligible.length} qualifiedFps={qualifiedFps} disabled={mutation.isPending} />
      <Card><CardHeader><CardTitle>Synchronized capture</CardTitle></CardHeader><CardContent className="space-y-3"><Button className="w-full" disabled={!ready || !boardValid(board) || mutation.isPending} onClick={() => run(captureAndSolve)}>{mutation.isPending && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Capture & solve</Button>{!ready && <p className="text-xs text-destructive">{saved.isPending ? "Checking saved intrinsics…" : saved.isError ? "Could not load saved calibrations; capture is blocked." : "At least two cameras are required; at least two cameras need real saved intrinsics at this resolution and a Wi-Fi IP; uncalibrated cameras are left out of the solve. Calibrate missing cameras first."}</p>}<p className="text-xs text-muted-foreground">The selected resolution is applied before capture. Keep the board still and fully visible in every camera.</p></CardContent></Card>
      {board.target === "ir_constellation" && <Card><CardHeader><CardTitle>Wand calibration</CardTitle></CardHeader><CardContent className="space-y-3">
        <p className="text-xs text-muted-foreground">Uses the LED coordinates above; any number of markers (1 or more). Straight-line wands need unequal gaps so the ends can be told apart.</p>
        <div className="flex items-end gap-2"><div className="flex-1"><label htmlFor="wand-seconds" className="text-xs">Record for (s)</label><input id="wand-seconds" type="number" min={5} max={120} value={wandSeconds} onChange={(e) => setWandSeconds(Number(e.target.value) || 30)} disabled={mutation.isPending} className="w-full rounded-md border bg-background px-2 py-1 text-sm" /></div>
          <Button className="flex-1" disabled={!ready || mutation.isPending} onClick={() => run(recordWand)}>{mutation.isPending && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Record wand & solve</Button></div>
        <Button variant="secondary" className="w-full" disabled={!ready || mutation.isPending} onClick={() => run(zeroWorld)}>Zero world coordinate</Button>
        <p className="text-xs text-muted-foreground">Record: wave the calibrator through the whole volume. Zero: place it where the world origin should be, hold it still, then press.</p>
        {wandNotes.map((n) => <p key={n} className="text-xs">{n}</p>)}
      </CardContent></Card>}
      {poses.length > 0 && <Card><CardHeader><CardTitle>Extrinsic result</CardTitle></CardHeader><CardContent className="space-y-2">{poses.map((p) => <div key={p.camera_id} className="flex justify-between gap-2 rounded border p-2 text-xs"><span>cam {p.camera_id} · t=[{p.t.map((v) => v.toFixed(0)).join(", ")}] mm</span><Badge variant="outline">{p.reproj_error.toFixed(2)} px · {p.reproj_error < 0.5 ? "Good" : p.reproj_error <= 1 ? "Fair" : "Re-calibrate"}</Badge></div>)}<p className="text-xs text-muted-foreground">Poses are in the calibration target frame.</p></CardContent></Card>}
      {error && <Card className="border-destructive/50 bg-destructive/5"><CardContent role="alert" className="pt-6 text-sm text-destructive whitespace-pre-wrap">{error}</CardContent></Card>}
    </div>
  </div>;
}
