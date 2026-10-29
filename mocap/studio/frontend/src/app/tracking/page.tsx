"use client";

import { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { api, type NodeState } from "@/lib/api";
import { useStore, STUDIO_EVENT, UI_FLUSH_MS, type StudioEvent, type Detection } from "@/lib/store";
import { effectiveIntrinsic } from "@/components/calibration/records";
import { RecordToggle } from "@/components/record-toggle";
import { CadenceSelect } from "@/components/cadence-select";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import { SliderField } from "@/components/slider-field";
import { Segmented } from "@/components/segmented";
import { Stat } from "@/components/stat";
import { ChevronDown, Play, Square } from "lucide-react";
import { AreaView, VolumeLegend, rigCameras } from "./area-view";
import { computeVolume, densestZ, volumeSlice, volumeStats } from "@/lib/volume";
import { BODY_DROP_MS, ingest, ingestBodies, trackColor, visibleTracks, type Bodies, type Tracks } from "./tracks";
import { ObjectsPanel } from "./objects-panel";
import { CameraSettings, GAIN_MAX } from "@/components/camera-settings";

/* Placeholder-aware value: one "—" for every missing stat, unit only with a number. */
const withUnit = (value: number | null | undefined, unit: string, digits = 1) => value == null || !Number.isFinite(value) ? "—" : `${value.toFixed(digits)}${unit}`;
const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;
// DEV-ONLY: `/tracking?sim=1` feeds synthetic markers through the saved rig (sim.ts, separate chunk).
const SIM = new URLSearchParams(location.search).has("sim");

type Sample = { time: number; counts: Record<number, number> };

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
  const connected = useStore((state) => state.wsConnected);
  const lost = running && !connected && !SIM; // the ?sim source runs without a server
  return <Card className="min-h-20 flex-1 gap-0 overflow-hidden py-0">
    <div className="flex items-center justify-between gap-2 whitespace-nowrap px-2 py-1 text-xs">
      <span className="flex items-center gap-1"><strong>Node {node.node_id}</strong>{node.node_id != null && <CameraSettings nodeId={node.node_id} />}</span>
      <span className="flex min-w-0 items-center gap-2 tabular-nums">
        <span className="text-muted-foreground" title={detection ? `${Math.max(0, age)} ms since last packet` : "No packet yet"}>{detection?.marker_count ?? "—"} mk</span>
        <span className={`font-semibold ${quiet || !detection?.fps ? "text-muted-foreground" : requestedFps > 0 && detection.fps < requestedFps * 0.9 ? "text-destructive" : "text-emerald-500"}`}>{running && !quiet && !lost && detection?.fps ? `${detection.fps.toFixed(1)} FPS` : "— FPS"}</span>
        <Badge variant={lost || quiet ? "destructive" : running ? "default" : "secondary"}>{lost ? "Offline" : quiet ? "Stale" : running ? "Live" : "Idle"}</Badge>
      </span>
    </div>
    {previewSession !== null ? <FramePreview node={node} session={previewSession} /> :
      <div className="relative min-h-0 flex-1 bg-black">
        {/* Centroids are drawn only while fresh: stale dots would read as live positions. */}
        {detection && !quiet && !lost && detection.width > 0 && detection.height > 0 ?
          <svg className="h-full w-full" viewBox={`0 0 ${detection.width} ${detection.height}`} preserveAspectRatio="xMidYMid meet" role="img" aria-label={`Node ${node.node_id} centroid positions`}>
            {detection.markers.map(({ x, y, area, peak }, index) => <circle key={index} cx={x} cy={y}
              r={Math.max(3, Math.min(12, Math.sqrt(area)))} fill="#f8fafc" fillOpacity={Math.max(0.45, peak / 255)} stroke="#22d3ee" strokeWidth={1.5} />)}
          </svg> : <p className="absolute inset-0 grid place-items-center text-xs text-white/70">{lost ? "Studio connection lost" : quiet ? "No recent centroid packets" : "Waiting for centroid packets"}</p>}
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
  // Detector knobs, applied at Start. 4 px keeps small/far markers; firmware default 12 drops them.
  const [minArea, setMinArea] = useState(4);
  const [threshold, setThreshold] = useState(60); // measured: dim exposure + 60 sees every LED; 180 dropped dim ones
  const [minCameras, setMinCameras] = useState<"2" | "3">("2");
  // Two rays always meet somewhere: this residual cap is the only 2-camera ghost filter.
  const [twoRayGate, setTwoRayGate] = useState(5);
  // Start from this studio's last-used knobs (saved server-side at Start), once.
  const saved = useQuery({ queryKey: ["tracking-settings"], queryFn: api.trackingSettings, staleTime: Infinity });
  const seeded = useRef(false);
  useEffect(() => {
    const k = saved.data;
    if (!k || seeded.current) return;
    seeded.current = true;
    if (k.resolution) setResolution(k.resolution);
    if (k.fps != null) setFps(k.fps);
    if (k.min_area != null) setMinArea(k.min_area);
    if (k.threshold != null) setThreshold(k.threshold);
    if (k.min_cameras === 2 || k.min_cameras === 3) setMinCameras(String(k.min_cameras) as "2" | "3");
    if (k.two_ray_gate_mm != null) setTwoRayGate(k.two_ray_gate_mm);
  }, [saved.data]);
  const [listWidth, setListWidth] = useState(() => clampWidth(Number(localStorage.getItem(LIST_WIDTH_KEY)) || 260));
  const drag = useRef<{ x: number; width: number } | null>(null);
  useEffect(() => { localStorage.setItem(LIST_WIDTH_KEY, String(listWidth)); }, [listWidth]);
  const tuning = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  const tune = useMutation({
    mutationFn: ({ exposure, gain }: { exposure: number; gain: number }) => api.tuneCameras({ jpeg_quality: 20, exposure_lines: exposure, gain, white_balance: 0, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, keep_other: true }),
    /* The server pushes the readback (camera_tuning_state) after every tune. */
    onSuccess: () => { setExposure(null); setGain(null); },
  });
  /* Set origin: the chosen body's markers become the world frame (same route as the
   * calibration page). The estimator only reloads the rig on Start, so restart. */
  const bodyList = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies, staleTime: Infinity });
  const [originBody, setOriginBody] = useState("Calibrator");
  const origin = useMutation({
    mutationFn: async () => {
      const body = bodyList.data?.find((b) => b.name === originBody);
      if (!body) throw new Error(`no body named ${originBody}`);
      const r = await api.zeroWorld({ markers_mm: body.points_mm as [number, number, number][], seconds: 1 });
      await api.stopTracking();
      await api.startTracking({ resolution, fps, min_area: minArea, threshold, min_cameras: Number(minCameras), two_ray_gate_mm: twoRayGate });
      return r;
    },
    onSettled: () => Promise.all([queryClient.invalidateQueries({ queryKey: ["tracking-status"] }), queryClient.invalidateQueries({ queryKey: ["saved-calibration"] })]),
  });
  const autotune = useMutation({ mutationFn: api.autotuneExposure, onSuccess: () => { setExposure(null); setGain(null); } });
  const readback = tuning.data?.filter((node) => node.online && node.exposure_rows !== null && node.gain !== null) ?? [];
  // The sensor's own ceiling (rows below VTS), not a fixed 400: at VGA that is 983.
  const maxRows = Math.max(1, Math.min(...readback.map((n) => n.max_exposure_rows ?? 984)) - 1);
  const shownExposure = exposure ?? Math.min(maxRows, Math.max(1, readback[0]?.exposure_rows ?? 120));
  const shownGain = gain ?? Math.min(GAIN_MAX, Math.max(0, Math.round(readback[0]?.gain ?? 8))); // readback is 1/16 steps; the control is whole
  const mixed = readback.some((node) => node.exposure_rows !== readback[0]?.exposure_rows || node.gain !== readback[0]?.gain);
  const status = useQuery({ queryKey: ["tracking-status"], queryFn: api.trackingStatus });
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const calibration = useQuery({ queryKey: ["saved-calibration"], queryFn: api.savedCalibration });
  const running = !!status.data?.running;
  const feeding = running || SIM;
  const wsConnected = useStore((state) => state.wsConnected);
  /* Centroids are pushed per packet over the WS (store.detections); only
   * this generation's packets count, so a stopped run cannot look live. */
  const allDetections = useStore((state) => state.detections);
  const startedAt = useRef(0);
  useEffect(() => { startedAt.current = Date.now(); }, [running, status.data?.generation]);
  const cameras = feeding ? Object.values(allDetections).filter((cam) => cam.received_ms >= startedAt.current) : [];
  const fresh = (cam?: Detection) => !!cam && Date.now() - cam.received_ms <= 1500;
  /* Staleness, ray fade and track ageing need a clock when packets stop arriving. */
  const [now, setNow] = useState(Date.now());
  useEffect(() => { if (!feeding) return; const id = setInterval(() => setNow(Date.now()), 100); return () => clearInterval(id); }, [feeding]);
  const mutation = useMutation({
    mutationFn: (action: "start" | "stop") => action === "start" ? api.startTracking({ resolution, fps, min_area: minArea, threshold, min_cameras: Number(minCameras), two_ray_gate_mm: twoRayGate }) : api.stopTracking(),
    onSuccess: async () => { await Promise.all([queryClient.invalidateQueries({ queryKey: ["tracking-status"] }), queryClient.invalidateQueries({ queryKey: ["system-status"] })]); },
  });
  /* Marker-count history: sampled once a second from the pushed detections
   * (no fetch). Bounded to 2 minutes; reset per tracking generation. */
  const [history, setHistory] = useState<Sample[]>([]);
  useEffect(() => {
    setHistory([]);
    if (!feeding) return;
    const id = setInterval(() => {
      const now = Date.now();
      const counts = Object.fromEntries(Object.values(useStore.getState().detections)
        .filter((cam) => cam.received_ms >= startedAt.current && now - cam.received_ms <= 1500)
        .map((cam) => [cam.node_id, cam.marker_count]));
      setHistory((previous) => [...previous, { time: now, counts }].slice(-120));
    }, 1000);
    return () => clearInterval(id);
  }, [feeding, status.data?.generation]);
  /* pose3d events land in the query cache (setQueryData, no fetch), coalesced
   * to one write per UI_FLUSH_MS like the centroid store. */
  const trackData = useQuery<Tracks>({ queryKey: ["tracking-tracks"], queryFn: async () => ({}), enabled: false, initialData: {} });
  const bodyData = useQuery<Bodies>({ queryKey: ["tracking-bodies"], queryFn: async () => ({}), enabled: false, initialData: {} });
  useEffect(() => {
    if (!feeding) { queryClient.setQueryData(["tracking-tracks"], {}); queryClient.setQueryData(["tracking-bodies"], {}); return; }
    let pending: [unknown, number][] = [];
    let frame: number | undefined;
    const listener = (raw: Event) => {
      const event = (raw as CustomEvent<StudioEvent<unknown>>).detail;
      if (event.event !== "pose3d") return;
      pending.push([event.payload, Date.now()]); // arrival time: a batch holds several updates per track
      frame ??= window.setTimeout(() => {
        frame = undefined;
        const batch = pending; pending = [];
        queryClient.setQueryData<Tracks>(["tracking-tracks"], (old = {}) => batch.reduce<Tracks>((tracks, [payload, at]) => ingest(tracks, payload, at), old));
        queryClient.setQueryData<Bodies>(["tracking-bodies"], (old = {}) => batch.reduce<Bodies>((bodies, [payload, at]) => ingestBodies(bodies, payload, at), old));
      }, UI_FLUSH_MS);
    };
    window.addEventListener(STUDIO_EVENT, listener);
    return () => { window.removeEventListener(STUDIO_EVENT, listener); if (frame !== undefined) window.clearTimeout(frame); };
  }, [queryClient, feeding]);
  const tracks = visibleTracks(trackData.data, now);
  const liveBodies = Object.values(bodyData.data).filter((body) => now - body.lastMs <= BODY_DROP_MS);
  const [highlight, setHighlight] = useState<number | null>(null);
  const [pinned, setPinned] = useState<number | null>(null);
  const [showRays, setShowRays] = useState(true);
  const [showVolume, setShowVolume] = useState(false);
  const [showVelocity, setShowVelocity] = useState(false);
  const [showTrace, setShowTrace] = useState(true);
  const [objectFocus, setObjectFocus] = useState(false);
  const [viewCam, setViewCam] = useState<number | null>(null);
  const extrinsics = calibration.data?.extrinsics?.extrinsics ?? [];
  const rig = useMemo(() => rigCameras(calibration.data?.extrinsics?.extrinsics ?? [], calibration.data, resolution), [calibration.data, resolution]);
  useEffect(() => { if (!SIM || !rig.length) return; let stop: (() => void) | undefined; let dead = false; void import("./sim").then(({ startSim }) => { if (!dead) stop = startSim(rig); }); return () => { dead = true; stop?.(); }; }, [rig]);
  const simulatedK = rig.length > 0 && extrinsics.some((ext) => effectiveIntrinsic(calibration.data, ext.camera_id, resolution)?.simulated);
  const volume = useMemo(() => showVolume ? computeVolume(rig) : undefined, [showVolume, rig]);
  const volumeSummary = useMemo(() => {
    if (!volume) return null;
    if (!volume.voxels.length) return "Volume: no point seen by ≥2 calibrated cams";
    const s = volumeStats(volume);
    return `${s.m3.toFixed(1)} m³ (≥2 cams) · median ${s.median.toFixed(1)} mm · 3+ cams ${Math.round(s.three * 100)}%`;
  }, [volume]);
  // Slice height: null = auto (densest voxel layer); deferred so dragging stays smooth while the slice recomputes.
  const [sliceZ, setSliceZ] = useState<number | null>(null);
  const volumeTop = volume?.voxels.length ? Math.max(...volume.voxels.map((v) => v.z)) + volume.step / 2 : 2000;
  const autoZ = volume?.voxels.length ? Math.round(densestZ(volume.voxels)) : 1000;
  const shownZ = Math.min(sliceZ ?? autoZ, Math.round(volumeTop));
  const deferredZ = useDeferredValue(shownZ);
  const slice = useMemo(() => volume?.voxels.length ? volumeSlice(rig, deferredZ) : null, [volume, rig, deferredZ]);
  const missingK = rig.filter((cam) => !cam.K).map((cam) => cam.id);
  /* Settings fold away while tracking runs (the 3D view needs the height);
   * an explicit toggle wins until the next start/stop. */
  const [settingsOverride, setSettingsOverride] = useState<boolean | null>(null);
  useEffect(() => { setSettingsOverride(null); }, [running]);
  const settingsOpen = settingsOverride ?? !running;
  const previewSession = !running ? system.data?.preview?.session ?? null : null;
  const recording = status.data?.recording;
  const active = online.filter((node) => status.data?.active_node_ids.includes(node.node_id!));
  const live = active.filter((node) => {
    return fresh(cameras.find((cam) => cam.node_id === node.node_id));
  });
  /* Why the 3D rate is 0: every marker is triangulated, but a point needs >=2 cameras seeing it. */
  const seeing = cameras.filter((cam) => fresh(cam) && cam.marker_count > 0);
  const noPoseReason = !running || (status.data?.detect?.pose_hz ?? 0) > 0 ? null
    : !status.data?.detect?.rig_ready ? `no calibrated rig at ${resolution.toUpperCase()}`
    : !seeing.length ? "no markers in view"
    : seeing.length < 2 ? "need ≥2 cameras seeing markers"
    : "markers not matching across cameras";
  const slowest = running && active.length === live.length && live.length
    ? Math.min(...live.map((node) => cameras.find((cam) => cam.node_id === node.node_id)!.fps)) : 0;
  const fpsHealth = !running || !slowest ? "text-muted-foreground" : fps > 0 && slowest < fps * 0.9 ? "text-destructive" : "text-emerald-500";

  const tuneForm = <form className="flex flex-wrap items-end gap-4" aria-label="Fleet sensor tuning" onSubmit={(event) => { event.preventDefault(); tune.mutate({ exposure: shownExposure, gain: shownGain }); }}
    title={`Current sensor values: ${readback.length ? readback.map((node) => `node ${node.node_id}: ${node.exposure_rows} rows, gain ${node.gain}`).join(" · ") : "unavailable"}`}>
    <SliderField className="w-44" label="Exposure" unit="rows" hint={mixed ? <span className="text-amber-400">cameras differ</span> : undefined} min={1} max={maxRows} value={shownExposure} onChange={setExposure} />
    <SliderField className="w-36" label="Gain" min={0} max={GAIN_MAX} value={shownGain} onChange={setGain} />
    <Button type="submit" variant="secondary" disabled={tune.isPending || !online.length || (exposure === null && gain === null)}>Apply to all cameras</Button>
    <Button type="button" variant="secondary" disabled={autotune.isPending || !running} title="Hold the markers still in view (~1 min). Picks each camera's dimmest exposure/gain that still sees every marker."
      onClick={() => autotune.mutate()}>{autotune.isPending ? "Auto-tuning…" : "Auto-tune exposure"}</Button>
    <SliderField className="w-40" label="Min blob" unit="px" min={1} max={64} value={minArea} onChange={setMinArea} />
    <SliderField className="w-36" label="Threshold" min={60} max={250} value={threshold} onChange={setThreshold} />
    <label className="space-y-1 text-xs font-medium text-muted-foreground">Triangulate from<Segmented className="flex" label="Cameras needed to triangulate" value={minCameras} onChange={setMinCameras}
      options={[{ value: "2", label: "2 cameras" }, { value: "3", label: "3 cameras" }]} /></label>
    <SliderField className="w-40" label="2-camera gate" unit="mm" min={1} max={20} value={twoRayGate} onChange={setTwoRayGate} disabled={minCameras !== "2"} />
    <span className="text-xs text-muted-foreground">Detector and triangulation settings apply on the next Start.</span>
  </form>;
    const errors = [status.error ?? system.error ?? calibration.error ?? mutation.error, status.data?.last_error, tuning.error && `Tuning readback unavailable: ${String(tuning.error)}`, tune.error && `Tuning failed: ${String(tune.error)}`, autotune.error && `Auto-tune failed: ${String(autotune.error)}`, origin.error && `Set origin failed: ${String(origin.error)}`].filter(Boolean);

  const focus = highlight ?? pinned;
  // Sim with no fleet online: tile the rig's cameras so the centroid view can be checked against the 3D rays.
  const tiles = online.length || !SIM ? online : rig.map((cam) => ({ node_id: cam.id, port: `sim-${cam.id}`, online: true }) as NodeState);
  const mcapName = recording?.path ? baseName(recording.path) : null;

  // -m-6 + calc height cancels the layout's p-6 so the page owns the viewport and never scrolls.
  return <div className="-m-6 flex h-[calc(100%+3rem)] flex-col gap-2 overflow-hidden p-3">
    <Card className="shrink-0 gap-2 px-3 py-2">
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        <div><h1 className="text-lg font-semibold tracking-tight">Tracking</h1><p className="text-xs text-muted-foreground">{status.data?.phase ?? "loading"}{running && !wsConnected ? <Badge variant="destructive" className="ml-1">Studio offline · last known</Badge> : null}{fps > 0 ? ` · ${fps} FPS requested` : ""}{SIM ? " · simulated source" : ""}</p></div>
        <div className="flex gap-2"><Button disabled={running || mutation.isPending || status.isPending || status.data?.phase === "starting" || status.data?.phase === "stopping"} onClick={() => mutation.mutate("start")}><Play /> Start</Button>
          <Button variant="destructive" disabled={!running || mutation.isPending} onClick={() => mutation.mutate("stop")}><Square /> Stop</Button></div>
        <RecordToggle source="tracking" />
        <div className="flex items-center gap-2" title="Lay the body still where 0,0,0 should be; its marker frame becomes the world frame">
          <NativeSelect className="h-8 text-xs" aria-label="Origin body" value={originBody} onChange={(event) => setOriginBody(event.target.value)}>
            {(bodyList.data ?? []).map((b) => <option key={b.name} value={b.name}>{b.name}</option>)}
          </NativeSelect>
          <Button variant="secondary" disabled={!running || origin.isPending} onClick={() => origin.mutate()}>{origin.isPending ? "Setting origin…" : "Set origin"}</Button>
          {origin.data && <span className="text-xs text-emerald-500">origin set ({origin.data.ticks} ticks)</span>}
        </div>
        <div className="ml-auto flex gap-5" aria-label="Tracking statistics">
          <Stat label="Cameras live" value={`${running ? live.length : 0}/${running ? active.length : online.length}`} />
          <Stat label="Slowest camera" value={withUnit(slowest || null, " FPS")} className={fpsHealth} />
          <Stat label="Triangulation rate" warning={noPoseReason} value={withUnit(running ? status.data?.detect?.pose_hz ?? 0 : null, " Hz")} />
          <Stat label="Quorum yield" value={withUnit(running ? (status.data?.detect?.quorum_yield ?? 0) * 100 : null, "%")} />
          <Stat label="Late obs." value={withUnit(running ? status.data?.detect?.late_observations ?? 0 : null, "", 0)} />
        </div>
        <Button size="sm" variant="ghost" aria-expanded={settingsOpen} aria-controls="tracking-settings" onClick={() => setSettingsOverride(!settingsOpen)}>
          Settings <ChevronDown className={`transition-transform duration-200 ${settingsOpen ? "rotate-180" : ""}`} />
        </Button>
      </div>
      {settingsOpen && <div id="tracking-settings" className="flex flex-wrap items-start gap-x-5 gap-y-2 border-t pt-2">
          <label className="space-y-1 text-xs font-medium text-muted-foreground">Resolution<NativeSelect className="block text-foreground" value={resolution} disabled={running || mutation.isPending} onChange={(event) => setResolution(event.target.value)}>
            <option value="qvga">QVGA 320×240</option><option value="vga">VGA 640×480</option><option value="hd">HD 1280×720</option><option value="sxga">SXGA 1280×1024</option><option value="fhd">FHD 1920×1080</option>
          </NativeSelect></label>
          <CadenceSelect value={fps} resolution={resolution} stream="tracking" disabled={running || mutation.isPending} onChange={setFps} autoLabel="Auto · paced" />
          {tuneForm}
      </div>}
      {errors.map((error, index) => <p key={index} role="alert" className="text-xs text-destructive">{String(error)}</p>)}
      {mcapName && <p className="flex min-w-0 gap-1 text-xs text-muted-foreground">
        <span className="shrink-0">MCAP {recording!.active ? "recording" : "saved"}:</span>
        <span className="min-w-0 truncate font-mono" title={recording!.path!}>{mcapName}</span>
        <span className="shrink-0 tabular-nums">· {recording!.written} frames ·</span>
        <Link to="/recordings" className="shrink-0 underline underline-offset-2 hover:text-foreground">Recordings</Link>
      </p>}
    </Card>
    <div className="flex min-h-0 flex-1">
      <Card className="relative flex min-w-0 flex-1 flex-col gap-0 overflow-hidden p-0">
        {(simulatedK || missingK.length > 0) && <p role="status" className="shrink-0 border-b border-amber-500/30 bg-amber-500/10 px-2 py-1 text-xs text-amber-400">
          {simulatedK ? `Simulated intrinsics in effect at ${resolution.toUpperCase()}; verify against a real calibration before trusting this view.` : ""}
          {missingK.length > 0 ? ` No ${resolution.toUpperCase()} intrinsics for cam ${missingK.join(", ")}: drawn without a frustum.` : ""}
        </p>}
        <div className="relative min-h-0 flex-1">
          {calibration.isPending ? <p className="p-4 text-sm text-muted-foreground">Loading calibration…</p> : calibration.error ? <p className="p-4 text-sm text-destructive">Could not load calibration.</p>
            : <AreaView cams={rig} tracks={tracks} bodies={liveBodies} detections={cameras} showRays={showRays} showVelocity={showVelocity} showTrace={showTrace} objectFocus={objectFocus} highlight={focus} viewCam={viewCam} now={now} volume={volume} slice={slice} />}
          {rig.length > 0 && <div className="absolute right-2 top-2 flex items-center gap-3 rounded-lg bg-black/60 px-2 py-1 text-xs text-white" aria-label="3D view options">
            <label className="flex items-center gap-1.5"><input type="checkbox" checked={showRays} onChange={(event) => setShowRays(event.target.checked)} /> Rays</label>
            <label className="flex items-center gap-1.5" title="Region seen by ≥2 cameras, coloured by expected worst-axis 1σ at 0.3 px centroid noise"><input type="checkbox" checked={showVolume} onChange={(event) => setShowVolume(event.target.checked)} /> Volume</label>
            <label className="flex items-center gap-1.5"><input type="checkbox" checked={showVelocity} onChange={(event) => setShowVelocity(event.target.checked)} /> Velocity</label>
            <label className="flex items-center gap-1.5" title="Path of each object over the last 5 s"><input type="checkbox" checked={showTrace} onChange={(event) => setShowTrace(event.target.checked)} /> Trace</label>
            <label className="flex items-center gap-1.5" title="Markers as small dots; rigid bodies show origin, axes and heading (+X)"><input type="checkbox" checked={objectFocus} onChange={(event) => setObjectFocus(event.target.checked)} /> Objects</label>
            <NativeSelect aria-label="3D viewpoint" className="h-7 text-xs" value={viewCam ?? ""} onChange={(event) => setViewCam(event.target.value === "" ? null : Number(event.target.value))}>
              <option value="">Orbit view</option>
              {rig.map((cam) => <option key={cam.id} value={cam.id} disabled={!cam.K}>Through cam {cam.id}</option>)}
            </NativeSelect>
          </div>}
          {volumeSummary && <VolumeLegend>
            {slice && <label className="flex items-center gap-2 text-white/80">Slice z
              <input type="range" className="min-w-0 flex-1 accent-white" min={0} max={Math.round(volumeTop)} step={10} value={shownZ} onChange={(event) => setSliceZ(Number(event.target.value))} />
              <span className="w-14 text-right tabular-nums">{shownZ} mm</span></label>}
            <p className="tabular-nums text-white/70">{volumeSummary}</p>
          </VolumeLegend>}
        </div>
      </Card>
      <div role="separator" aria-orientation="vertical" aria-label="Resize camera list" aria-valuenow={listWidth} aria-valuemin={LIST_MIN} aria-valuemax={LIST_MAX} tabIndex={0}
        className="w-2 shrink-0 cursor-col-resize touch-none rounded hover:bg-primary/30 focus-visible:bg-primary/40"
        onPointerDown={(event) => { event.currentTarget.setPointerCapture(event.pointerId); drag.current = { x: event.clientX, width: listWidth }; }}
        onPointerMove={(event) => { if (drag.current) setListWidth(clampWidth(drag.current.width + drag.current.x - event.clientX)); }}
        onPointerUp={() => { drag.current = null; }}
        onKeyDown={(event) => { if (event.key === "ArrowLeft" || event.key === "ArrowRight") { event.preventDefault(); setListWidth(clampWidth(listWidth + (event.key === "ArrowLeft" ? 20 : -20))); } }} />
      <aside className="flex min-h-0 shrink-0 flex-col gap-2 overflow-y-auto pr-2 [scrollbar-gutter:stable]" style={{ width: listWidth }} aria-label="Tracks and camera views">
        <Card className="shrink-0 gap-0 px-2 py-1.5">
          <p className="text-xs font-semibold">Tracks <span className="font-normal text-muted-foreground">{tracks.length || ""}</span></p>
          {/* Fixed height (drag the corner to resize) and fixed columns: tracks coming and going, or
            * numbers changing width, must not move the camera tiles below. */}
          <div className="h-36 min-h-12 resize-y overflow-y-auto">
          {tracks.length ? <table className="w-full table-fixed text-[11px] tabular-nums" onMouseLeave={() => setHighlight(null)}>
            <colgroup><col className="w-[22%]" /><col className="w-[30%]" /><col className="w-[16%]" /><col className="w-[18%]" /><col className="w-[14%]" /></colgroup>
            <thead className="sticky top-0 bg-card text-muted-foreground"><tr className="text-left"><th className="font-normal">ID</th><th className="font-normal">State</th><th className="text-right font-normal">Age</th><th className="text-right font-normal">mm/s</th><th className="text-right font-normal">Q</th></tr></thead>
            <tbody>{tracks.map((track) => <tr key={track.id} tabIndex={0} aria-selected={pinned === track.id}
              className={`cursor-pointer ${focus === track.id ? "bg-muted" : "hover:bg-muted/50"} ${track.state === "tentative" ? "opacity-60" : ""}`}
              onMouseEnter={() => setHighlight(track.id)} onFocus={() => setHighlight(track.id)} onBlur={() => setHighlight(null)}
              onClick={() => setPinned(pinned === track.id ? null : track.id)} onKeyDown={(event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); setPinned(pinned === track.id ? null : track.id); } }}>
              <td className="font-mono" style={{ color: trackColor(track.id) }}>● #{track.id}</td>
              <td className={track.state === "coasting" ? "italic text-muted-foreground" : ""}>{track.state}</td>
              <td className="text-right">{withUnit((now - track.firstMs) / 1000, "s")}</td>
              <td className="text-right">{withUnit(track.velocity && Math.hypot(...track.velocity), "", 0)}</td>
              <td className="text-right">{withUnit(track.quality, "", 2)}</td>
            </tr>)}</tbody>
          </table> : <p className="text-[11px] text-muted-foreground">{feeding ? "No 3D tracks yet." : "Start tracking to see 3D tracks."}</p>}
          </div>
        </Card>
        <ObjectsPanel tracks={tracks} bodies={bodyData.data} now={now} />
        {tiles.length ? tiles.map((node) => <CameraTile key={`${node.node_id}:${node.port}`} node={node} detection={cameras.find((cam) => cam.node_id === node.node_id)} previewSession={previewSession} running={feeding} requestedFps={fps} />)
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
