"use client";

import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Canvas } from "@react-three/fiber";
import { Html, Line, OrbitControls } from "@react-three/drei";
import * as THREE from "three";
import { api, type NodeState, type SavedCalibration } from "@/lib/api";
import { useStore, STUDIO_EVENT, type StudioEvent, type Detection } from "@/lib/store";
import { RecordToggle } from "@/components/record-toggle";
import { CadenceSelect } from "@/components/cadence-select";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import { SliderField } from "@/components/slider-field";
import { Stat } from "@/components/stat";
import { Play, Square } from "lucide-react";

type Extrinsic = NonNullable<SavedCalibration["extrinsics"]>["extrinsics"][number];
type Pose = { id: number; position: [number, number, number]; hits: number };
type Sample = { time: number; counts: Record<number, number> };

// Solver R/t maps world into camera coordinates; invert it for the world-space camera center (metres) and direction.
function cameraPose(ext: Extrinsic) {
  const inverse = new THREE.Matrix3().set(
    ext.R[0][0], ext.R[0][1], ext.R[0][2],
    ext.R[1][0], ext.R[1][1], ext.R[1][2],
    ext.R[2][0], ext.R[2][1], ext.R[2][2],
  ).transpose();
  return { inverse, pos: new THREE.Vector3(...(ext.t as [number, number, number])).applyMatrix3(inverse).multiplyScalar(-0.001) };
}

function CameraFrustum({ ext }: { ext: Extrinsic }) {
  const { inverse, pos } = cameraPose(ext);
  const tip = pos.clone().add(new THREE.Vector3(0, 0, 0.2).applyMatrix3(inverse));
  return <group>
    <Line points={[pos, tip]} color="#22d3ee" lineWidth={2} />
    <mesh position={pos}><boxGeometry args={[0.03, 0.03, 0.04]} /><meshStandardMaterial color="#22d3ee" /></mesh>
    <Html position={pos}><span className="whitespace-nowrap rounded bg-black/70 px-1 text-xs text-white">cam {ext.camera_id}</span></Html>
  </group>;
}

function AreaView({ extrinsics, pose }: { extrinsics: Extrinsic[]; pose: Pose | null }) {
  if (!extrinsics.length) return <p className="grid h-full place-items-center p-8 text-center text-sm text-muted-foreground">No extrinsic solution saved. Solve extrinsics first.</p>;
  /* Frame the rig: orbit around the centre of the camera centres + world
   * origin, backed off along +Z (cameras look down -Z at the board) so every
   * camera fits in the 50° view. */
  const box = new THREE.Box3().setFromPoints([new THREE.Vector3(), ...extrinsics.map((ext) => cameraPose(ext).pos)]);
  const target = box.getCenter(new THREE.Vector3());
  const radius = Math.max(0.3, box.getBoundingSphere(new THREE.Sphere()).radius);
  // Grid covers the rig footprint (≥0.5 m, 10 cm cells) instead of a fixed 2 m around the origin.
  const size = box.getSize(new THREE.Vector3());
  const gridSize = Math.max(0.5, Math.ceil(Math.max(size.x, size.y) * 1.4 * 10) / 10);
  const eye = target.clone().add(new THREE.Vector3(0, -0.6, 1).normalize().multiplyScalar(radius / Math.sin(THREE.MathUtils.degToRad(22))));
  // R3F's Canvas measures its parent, so a full-height parent is all the resize wiring needed.
  return <div className="h-full min-h-0" aria-label="Calibrated 3D tracking area">
    <Canvas camera={{ position: eye.toArray(), fov: 50, up: [0, 0, 1] }}>
      <ambientLight intensity={0.7} /><directionalLight position={[2, 3, 2]} />
      {/* Board frame: the checkerboard is the XY plane, cameras sit at +Z. */}
      <gridHelper args={[gridSize, Math.round(gridSize * 10)]} position={[target.x, target.y, 0]} rotation={[Math.PI / 2, 0, 0]} />
      <axesHelper args={[0.25]} />
      {extrinsics.map((ext) => <CameraFrustum key={ext.camera_id} ext={ext} />)}
      {pose && <mesh position={pose.position.map((v) => v * 0.001) as [number, number, number]}>
        <sphereGeometry args={[0.025, 12, 12]} /><meshStandardMaterial color="#f97316" />
      </mesh>}
      <OrbitControls makeDefault target={target} />
    </Canvas>
  </div>;
}

function MarkerChart({ samples, nodeIds }: { samples: Sample[]; nodeIds: number[] }) {
  const colors = ["#22d3ee", "#f97316", "#a78bfa", "#34d399", "#fbbf24", "#f472b6"];
  const max = Math.max(1, ...samples.flatMap((sample) => nodeIds.map((id) => sample.counts[id] ?? 0)));
  return <div>
    <div className="flex flex-wrap gap-3 text-xs">{nodeIds.map((id, i) => <span key={id} style={{ color: colors[i % colors.length] }}>● Node {id}</span>)}</div>
    <svg className="mt-2 h-40 w-full rounded bg-muted/20" viewBox="0 0 400 140" role="img" aria-label="Rolling marker count per camera">
      <path d="M 12 10 V 122 H 390" fill="none" stroke="currentColor" opacity="0.3" />
      <text x="14" y="20" fill="currentColor" fontSize="10">{max}</text>
      {nodeIds.map((id, i) => <polyline key={id} fill="none" stroke={colors[i % colors.length]} strokeWidth="2"
        points={samples.map((sample, index) => `${12 + index * 378 / Math.max(1, samples.length - 1)},${122 - (sample.counts[id] ?? 0) * 105 / max}`).join(" ")} />)}
    </svg>
    <p className="text-xs text-muted-foreground">Last {samples.length} seconds in this browser tab · newest-frame samples, not every captured frame.</p>
  </div>;
}

function FramePreview({ node, session }: { node: NodeState; session: number | null }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (session === null) return;
    let mounted = true;
    const controller = new AbortController();
    let after: Awaited<ReturnType<typeof api.frame>> | undefined;
    async function loop() {
      while (mounted) {
        try {
          // The camera page uses this same session-bound, newer-than-last-frame path.
          const frame = await api.frame(node.ip_address ?? node.port, node.ip_address ?? "", session!, true, "vga", "udp", false, 0, controller.signal, after);
          if (!mounted) break;
          after = frame;
          const element = canvas.current;
          if (frame.format === "jpeg") {
            const bitmap = await createImageBitmap(new Blob([frame.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" }));
            if (!mounted) { bitmap.close(); break; }
            if (element) {
              if (element.width !== frame.width || element.height !== frame.height) { element.width = frame.width; element.height = frame.height; }
              element.getContext("2d", { alpha: false })?.drawImage(bitmap, 0, 0);
            }
            bitmap.close();
          } else if (element) {
            if (element.width !== frame.width || element.height !== frame.height) { element.width = frame.width; element.height = frame.height; }
            const pixels = new Uint8ClampedArray(frame.width * frame.height * 4);
            for (let i = 0; i < frame.data.length; i++) {
              pixels[4 * i] = pixels[4 * i + 1] = pixels[4 * i + 2] = frame.data[i];
              pixels[4 * i + 3] = 255;
            }
            element.getContext("2d", { alpha: false })?.putImageData(new ImageData(pixels, frame.width, frame.height), 0, 0);
          }
          setError((previous) => previous ? "" : previous);
        } catch (reason) {
          if (!mounted) break;
          setError(reason instanceof Error ? reason.message : String(reason));
          await new Promise((resolve) => setTimeout(resolve, 500));
        }
      }
    }
    void loop();
    return () => { mounted = false; controller.abort(); };
  }, [node.ip_address, node.port, session]);
  if (session === null) return null;
  return <div className="relative min-h-0 flex-1 bg-black"><canvas ref={canvas} className="h-full w-full object-contain" aria-label={`Node ${node.node_id} live JPEG frame`} />
    {error && <span className="absolute bottom-1 left-1 right-1 bg-black/80 p-1 text-xs text-red-300">Preview unavailable: {error}</span>}
  </div>;
}

function CameraTile({ node, detection, previewSession, running, requestedFps }: { node: NodeState; detection?: Detection; previewSession: number | null; running: boolean; requestedFps: number }) {
  const age = detection ? Date.now() - detection.received_ms : Infinity;
  const quiet = running && age > 1500;
  return <Card className="min-h-20 flex-1 gap-0 overflow-hidden py-0">
    <div className="flex items-center justify-between gap-2 whitespace-nowrap px-2 py-1 text-xs">
      <strong>Node {node.node_id}</strong>
      <span className="flex min-w-0 items-center gap-2 tabular-nums">
        <span className="text-muted-foreground" title={detection ? `${Math.max(0, age)} ms since last packet` : "No packet yet"}>{detection?.marker_count ?? "—"} mk</span>
        <span className={`font-semibold ${quiet || !detection?.fps ? "text-muted-foreground" : requestedFps > 0 && detection.fps < requestedFps * 0.9 ? "text-destructive" : "text-emerald-500"}`}>{running && !quiet && detection?.fps ? `${detection.fps.toFixed(1)} FPS` : "— FPS"}</span>
        <Badge variant={quiet ? "destructive" : running ? "default" : "secondary"}>{quiet ? "Stale" : running ? "Live" : "Idle"}</Badge>
      </span>
    </div>
    {previewSession !== null ? <FramePreview node={node} session={previewSession} /> :
      <div className="relative min-h-0 flex-1 bg-black">
        {detection && detection.width > 0 && detection.height > 0 ?
          <svg className="h-full w-full" viewBox={`0 0 ${detection.width} ${detection.height}`} preserveAspectRatio="xMidYMid meet" role="img" aria-label={`Node ${node.node_id} centroid positions`}>
            {detection.markers.map(({ x, y, area, peak }, index) => <circle key={index} cx={x} cy={y}
              r={Math.max(3, Math.min(12, Math.sqrt(area)))} fill="#f8fafc" fillOpacity={Math.max(0.45, peak / 255)} stroke="#22d3ee" strokeWidth={1.5} />)}
          </svg> : <p className="absolute inset-0 grid place-items-center text-xs text-white/70">Waiting for centroid packets</p>}
        <span className="absolute bottom-0.5 left-0.5 bg-black/75 px-1 text-[10px] text-white">Centroids only · no pixels</span>
      </div>}
  </Card>;
}

const LIST_WIDTH_KEY = "mocap.trackingCameraListWidth";
const LIST_MIN = 180;
const LIST_MAX = 640;
const clampWidth = (width: number) => Math.min(LIST_MAX, Math.max(LIST_MIN, width));

export default function TrackingPage() {
  const nodes = useStore((state) => state.nodes);
  const online = nodes.filter((node) => node.online && node.node_id !== null && node.node_id !== undefined).sort((a, b) => a.node_id! - b.node_id!);
  const queryClient = useQueryClient();
  const [resolution, setResolution] = useState("vga");
  const [fps, setFps] = useState(0);
  const [exposure, setExposure] = useState<number | null>(null);
  const [gain, setGain] = useState<number | null>(null);
  const [barCollapsed, setBarCollapsed] = useState(false);
  const [listWidth, setListWidth] = useState(() => clampWidth(Number(localStorage.getItem(LIST_WIDTH_KEY)) || 260));
  const drag = useRef<{ x: number; width: number } | null>(null);
  useEffect(() => { localStorage.setItem(LIST_WIDTH_KEY, String(listWidth)); }, [listWidth]);
  const tuning = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  const tune = useMutation({
    mutationFn: ({ exposure, gain }: { exposure: number; gain: number }) => api.tuneCameras({ jpeg_quality: 20, exposure_lines: exposure, gain, white_balance: 0, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, keep_other: true }),
    /* The server pushes the readback (camera_tuning_state) after every tune. */
    onSuccess: () => { setExposure(null); setGain(null); },
  });
  const readback = tuning.data?.filter((node) => node.online && node.exposure_rows !== null && node.gain !== null) ?? [];
  const shownExposure = exposure ?? Math.min(400, Math.max(1, readback[0]?.exposure_rows ?? 120));
  const shownGain = gain ?? Math.min(64, Math.max(0, readback[0]?.gain ?? 8));
  const mixed = readback.some((node) => node.exposure_rows !== readback[0]?.exposure_rows || node.gain !== readback[0]?.gain);
  const status = useQuery({ queryKey: ["tracking-status"], queryFn: api.trackingStatus });
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const calibration = useQuery({ queryKey: ["saved-calibration"], queryFn: api.savedCalibration });
  const running = !!status.data?.running;
  /* Centroids are pushed per packet over the WS (store.detections); only
   * this generation's packets count, so a stopped run cannot look live. */
  const allDetections = useStore((state) => state.detections);
  const startedAt = useRef(0);
  useEffect(() => { startedAt.current = Date.now(); }, [running, status.data?.generation]);
  const cameras = running ? Object.values(allDetections).filter((cam) => cam.received_ms >= startedAt.current) : [];
  const fresh = (cam?: Detection) => !!cam && Date.now() - cam.received_ms <= 1500;
  /* Staleness needs a clock when packets stop arriving; 2 Hz is enough. */
  const [, tick] = useState(0);
  useEffect(() => { if (!running) return; const id = setInterval(() => tick((n) => n + 1), 500); return () => clearInterval(id); }, [running]);
  const mutation = useMutation({
    mutationFn: (action: "start" | "stop") => action === "start" ? api.startTracking({ resolution, fps }) : api.stopTracking(),
    onSuccess: async () => { await Promise.all([queryClient.invalidateQueries({ queryKey: ["tracking-status"] }), queryClient.invalidateQueries({ queryKey: ["system-status"] })]); },
  });
  /* Marker-count history: sampled once a second from the pushed detections
   * (no fetch). Bounded to 2 minutes; reset per tracking generation. */
  const [history, setHistory] = useState<Sample[]>([]);
  useEffect(() => {
    setHistory([]);
    if (!running) return;
    const id = setInterval(() => {
      const now = Date.now();
      const counts = Object.fromEntries(Object.values(useStore.getState().detections)
        .filter((cam) => cam.received_ms >= startedAt.current && now - cam.received_ms <= 1500)
        .map((cam) => [cam.node_id, cam.marker_count]));
      setHistory((previous) => [...previous, { time: now, counts }].slice(-120));
    }, 1000);
    return () => clearInterval(id);
  }, [running, status.data?.generation]);
  // Pose events are pushed into the same query cache used for server data; no render-per-centroid local state.
  const pose = useQuery<Pose | null>({ queryKey: ["tracking-pose"], queryFn: async () => null, enabled: false });
  useEffect(() => {
    const listener = (raw: Event) => {
      const event = (raw as CustomEvent<StudioEvent<unknown>>).detail;
      if (event.event === "pose3d" && running) queryClient.setQueryData(["tracking-pose"], event.payload as Pose);
    };
    window.addEventListener(STUDIO_EVENT, listener);
    return () => window.removeEventListener(STUDIO_EVENT, listener);
  }, [queryClient, running]);
  useEffect(() => { if (!running) queryClient.setQueryData(["tracking-pose"], null); }, [running, queryClient]);
  const extrinsics = calibration.data?.extrinsics?.extrinsics ?? [];
  const previewSession = !running ? system.data?.preview?.session ?? null : null;
  const recording = status.data?.recording;
  const active = online.filter((node) => status.data?.active_node_ids.includes(node.node_id!));
  const live = active.filter((node) => {
    return fresh(cameras.find((cam) => cam.node_id === node.node_id));
  });
  /* Why the 3D rate is 0: the estimator only triangulates a camera packet with exactly ONE marker (single-marker baseline), seen by >=2 cameras. */
  const seeing = cameras.filter((cam) => fresh(cam) && cam.marker_count > 0);
  const noPoseReason = !running || (status.data?.detect?.pose_hz ?? 0) > 0 ? null
    : !status.data?.detect?.rig_ready ? `no calibrated rig at ${resolution.toUpperCase()}`
    : !seeing.length ? "no markers in view"
    : seeing.filter((cam) => cam.marker_count === 1).length < 2 ? (seeing.length < 2 ? "need ≥2 cameras seeing a marker" : "need ≥2 cameras with exactly 1 marker")
    : null;
  const slowest = running && active.length === live.length && live.length
    ? Math.min(...live.map((node) => cameras.find((cam) => cam.node_id === node.node_id)!.fps)) : 0;
  const fpsHealth = !running || !slowest ? "text-muted-foreground" : fps > 0 && slowest < fps * 0.9 ? "text-destructive" : "text-emerald-500";

  const tuneForm = <form className="flex flex-wrap items-end gap-4" aria-label="Fleet sensor tuning" onSubmit={(event) => { event.preventDefault(); tune.mutate({ exposure: shownExposure, gain: shownGain }); }}
    title={`Current sensor values: ${readback.length ? readback.map((node) => `node ${node.node_id}: ${node.exposure_rows} rows, gain ${node.gain}`).join(" · ") : "unavailable"}`}>
    <SliderField className="w-44" label="Exposure" unit="rows" hint={mixed ? <span className="text-amber-400">cameras differ</span> : undefined} min={1} max={400} value={shownExposure} onChange={setExposure} />
    <SliderField className="w-36" label="Gain" min={0} max={64} value={shownGain} onChange={setGain} />
    <Button type="submit" variant="secondary" disabled={tune.isPending || !online.length || (exposure === null && gain === null)}>Apply to all cameras</Button>
  </form>;
    const errors = [status.error ?? system.error ?? calibration.error ?? mutation.error, status.data?.last_error, tuning.error && `Tuning readback unavailable: ${String(tuning.error)}`, tune.error && `Tuning failed: ${String(tune.error)}`].filter(Boolean);

  // -m-6 + calc height cancels the layout's p-6 so the page owns the viewport and never scrolls.
  return <div className="-m-6 flex h-[calc(100%+3rem)] flex-col gap-2 overflow-hidden p-3">
    <Card className="shrink-0 gap-2 px-3 py-2">
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        <div><h1 className="text-lg font-semibold tracking-tight">Tracking</h1><p className="text-xs text-muted-foreground">{status.data?.phase ?? "loading"}{fps > 0 ? ` · ${fps} FPS requested` : ""}</p></div>
        <div className="flex gap-2"><Button disabled={running || mutation.isPending || status.isPending} onClick={() => mutation.mutate("start")}><Play /> Start</Button>
          <Button variant="destructive" disabled={!running || mutation.isPending} onClick={() => mutation.mutate("stop")}><Square /> Stop</Button></div>
        <div className="ml-auto flex gap-5" aria-label="Tracking statistics">
          <Stat label="Cameras live" value={`${running ? live.length : 0}/${running ? active.length : online.length}`} />
          <Stat label="Slowest camera" value={`${slowest ? slowest.toFixed(1) : "—"} FPS`} className={fpsHealth} />
          <Stat label="3D detect rate" value={<>{`${running ? (status.data?.detect?.pose_hz ?? 0).toFixed(1) : "—"} Hz`}{noPoseReason && <span className="block text-[11px] font-normal text-amber-400">{noPoseReason}</span>}</>} />
          <Stat label="Quorum yield" value={`${running ? ((status.data?.detect?.quorum_yield ?? 0) * 100).toFixed(1) : "—"}%`} />
          <Stat label="Late obs." value={running ? (status.data?.detect?.late_observations ?? 0) : "—"} />
        </div>
        <Button size="sm" variant="ghost" aria-expanded={!barCollapsed} onClick={() => setBarCollapsed((value) => !value)}>{barCollapsed ? "Show controls" : "Hide controls"}</Button>
      </div>
      {!barCollapsed && <div className="flex flex-wrap items-start gap-x-5 gap-y-2 border-t pt-2">
          <label className="space-y-1 text-xs font-medium text-muted-foreground">Resolution<NativeSelect className="block text-foreground" value={resolution} disabled={running || mutation.isPending} onChange={(event) => setResolution(event.target.value)}>
            <option value="qvga">QVGA 320×240</option><option value="vga">VGA 640×480</option><option value="hd">HD 1280×720</option><option value="sxga">SXGA 1280×1024</option><option value="fhd">FHD 1920×1080</option>
          </NativeSelect></label>
          <CadenceSelect value={fps} resolution={resolution} stream="tracking" disabled={running || mutation.isPending} onChange={setFps} autoLabel="Auto · uncapped" />
          {tuneForm}
          <RecordToggle source="tracking" />
      </div>}
      {errors.map((error, index) => <p key={index} role="alert" className="text-xs text-destructive">{String(error)}</p>)}
      {recording?.path && <p className="truncate text-xs text-muted-foreground">MCAP {recording.active ? "recording" : "saved"}: {recording.path} · {recording.written} frames</p>}
    </Card>
    <div className="flex min-h-0 flex-1">
      <Card className="relative min-w-0 flex-1 gap-0 overflow-hidden p-0">
        {calibration.isPending ? <p className="p-4 text-sm text-muted-foreground">Loading calibration…</p> : calibration.error ? <p className="p-4 text-sm text-destructive">Could not load calibration.</p> : <AreaView extrinsics={extrinsics} pose={pose.data ?? null} />}
        <div className="pointer-events-none absolute left-2 top-2 space-y-1">
          {extrinsics.length > 0 && calibration.data?.intrinsics.some(({ file }) => file.endsWith("-sim.json")) && <p className="rounded bg-black/70 px-1 text-xs text-amber-400">Some intrinsics are simulated; verify the rig against real calibration before interpreting this view.</p>}
          {pose.data && <p className="rounded bg-black/70 px-1 font-mono text-xs text-white">Marker #{pose.data.id}: {pose.data.position.map((value) => value.toFixed(1)).join(", ")} mm · {pose.data.hits} estimates</p>}
        </div>
      </Card>
      <div role="separator" aria-orientation="vertical" aria-label="Resize camera list" aria-valuenow={listWidth} aria-valuemin={LIST_MIN} aria-valuemax={LIST_MAX} tabIndex={0}
        className="w-2 shrink-0 cursor-col-resize touch-none rounded hover:bg-primary/30 focus-visible:bg-primary/40"
        onPointerDown={(event) => { event.currentTarget.setPointerCapture(event.pointerId); drag.current = { x: event.clientX, width: listWidth }; }}
        onPointerMove={(event) => { if (drag.current) setListWidth(clampWidth(drag.current.width + drag.current.x - event.clientX)); }}
        onPointerUp={() => { drag.current = null; }}
        onKeyDown={(event) => { if (event.key === "ArrowLeft" || event.key === "ArrowRight") { event.preventDefault(); setListWidth(clampWidth(listWidth + (event.key === "ArrowLeft" ? 20 : -20))); } }} />
      <aside className="flex min-h-0 shrink-0 flex-col gap-2 overflow-y-auto pr-2 [scrollbar-gutter:stable]" style={{ width: listWidth }} aria-label="Camera views">
        {running && <p className="text-[11px] text-muted-foreground">Tracking transmits centroids, not pixels; live frames need a preview session.</p>}
        {online.length ? online.map((node) => <CameraTile key={`${node.node_id}:${node.port}`} node={node} detection={cameras.find((cam) => cam.node_id === node.node_id)} previewSession={previewSession} running={running} requestedFps={fps} />)
          : <p className="rounded border p-3 text-xs text-muted-foreground">No online camera nodes with IDs.</p>}
        <Card className="shrink-0 gap-0 p-2"><details><summary className="cursor-pointer text-sm font-semibold">History</summary><MarkerChart samples={history} nodeIds={online.map((node) => node.node_id!)} />
</details></Card>
      <Card className="shrink-0 gap-0 p-2"><details><summary className="cursor-pointer text-sm font-semibold">Calibration parameters</summary>
      {calibration.isPending ? <p className="text-sm text-muted-foreground">Loading calibration…</p> : calibration.error ? <p role="alert" className="text-sm text-destructive">Calibration unavailable: {String(calibration.error)}</p> : <>
        <p className="text-xs text-muted-foreground">Extrinsic solution: {calibration.data?.extrinsics_solved_unix_ms ? new Date(calibration.data.extrinsics_solved_unix_ms).toLocaleString() : "not saved"} · {calibration.data?.extrinsics?.world ?? "no"} world frame</p>
        <div className="mt-3 grid gap-3 ">
          {online.map((node) => {
            const id = node.node_id!;
            const entries = calibration.data?.intrinsics.filter((entry) => entry.record?.node_id === id) ?? [];
            const ext = extrinsics.find((entry) => entry.camera_id === id);
            return <div key={id} className="min-w-0 space-y-2 rounded border p-3 text-xs">
              <h3 className="font-semibold">Node {id}</h3>
              {entries.length ? entries.map(({ file, record }) => {
                const solution = record?.solution;
                const k = solution?.k;
                const simulated = file.endsWith("-sim.json") || record?.source?.includes("sim");
                return <div key={file} className="space-y-1 font-mono tabular-nums">
                  <p className="break-all text-muted-foreground">{file} · {record?.resolution ?? "unknown resolution"} {simulated && <Badge variant="destructive">simulated</Badge>}</p>
                  {k && k.length >= 2 ? <><p>focal fx {k[0]?.[0]?.toFixed(2) ?? "—"}, fy {k[1]?.[1]?.toFixed(2) ?? "—"} px</p>
                    <p>principal cx {k[0]?.[2]?.toFixed(2) ?? "—"}, cy {k[1]?.[2]?.toFixed(2) ?? "—"} px</p></> : <p>Intrinsic matrix unavailable</p>}
                  <p>distortion [{solution?.dist?.map((value) => value.toFixed(4)).join(", ") ?? "—"}]</p>
                  <p>intrinsic reprojection RMS {solution?.rms?.toFixed(3) ?? solution?.reproj_error?.toFixed(3) ?? "—"} px</p>
                </div>;
              }) : <p className="text-muted-foreground">No saved intrinsics</p>}
              {ext ? <div className="space-y-1 border-t pt-2 font-mono tabular-nums">
                <p>Extrinsic reprojection {ext.reproj_error.toFixed(3)} px</p>
                <p>R (world → camera)</p>
                {ext.R.map((row, index) => <p key={index}>[{row.map((value) => value.toFixed(4)).join(", ")}]</p>)}
                <p>t [{ext.t.map((value) => value.toFixed(2)).join(", ")}] mm</p>
              </div> : <p className="border-t pt-2 text-muted-foreground">No saved extrinsic pose</p>}
            </div>;
          })}
        </div>
      </>}</details>
    </Card>
      </aside>
    </div>
  </div>;
}
