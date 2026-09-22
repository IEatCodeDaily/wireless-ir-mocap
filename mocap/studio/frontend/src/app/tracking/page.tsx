"use client";

import { RecordToggle } from "@/components/record-toggle";
import { CadenceSelect, cadenceShortfall, latestProfileFor } from "@/components/cadence-select";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { STUDIO_EVENT, useStore, type StudioEvent } from "@/lib/store";
import { api } from "@/lib/api";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Play, Square } from "lucide-react";

interface MarkerData {
  x: number;
  y: number;
  area: number;
  peak: number;
}

interface CentroidEvent {
  camera_id: number;
  source_ip: string;
  boot_nonce: number;
  sequence: number;
  capture_us: number;
  width: number;
  height: number;
  frame_ready_us: number;
  detection_us: number;
  preprocess_us: number;
  flags: number;
  clock_rev: number;
  clock_uncertainty_us: number;
  host_stream_generation: number;
  markers: MarkerData[];
}

interface CamState {
  camera_id: number;
  sequence: number;
  count: number;
  markers: MarkerData[];
  last_update: number;
  width: number;
  height: number;
  fps: number;
  dropped: number;
  frame_ready_us: number;
  preprocess_us: number;
  detection_us: number;
  clock_valid: boolean;
  clock_rev: number;
  clock_uncertainty_us: number;
}

interface Pose3D {
  id: number;
  position: [number, number, number];
  hits: number;
}

export default function TrackingPage() {
  const nodes = useStore((s) => s.nodes);
  const [pose, setPose] = useState<Pose3D | null>(null);
  /* Cadence and resolution are unsaved form input until Start sends them. */
  const [resolution, setResolution] = useState("qvga");
  const [cadence, setCadence] = useState(0);
  const sweepHistory = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory, staleTime: 15_000 });
  const [running, setRunning] = useState(false);
  const [phase, setPhase] = useState("stopped");
  const [busy, setBusy] = useState(true);
  const [controlError, setControlError] = useState<string | null>(null);
  const [cams, setCams] = useState<Record<number, CamState>>({});
  const [totalFrames, setTotalFrames] = useState(0);
  const [streamWarning, setStreamWarning] = useState<string | null>(null);
  const [recording, setRecording] = useState<Awaited<ReturnType<typeof api.trackingStatus>>["recording"] | null>(null);
  const arrivalsRef = useRef<Record<number, number[]>>({});
  const sequenceRef = useRef<Record<number, number>>({});
  const streamIdentityRef = useRef<Record<number, string>>({});
  const latestRef = useRef<Record<number, CamState>>({});
  const pendingRef = useRef<Record<number, CamState>>({});
  const pendingFramesRef = useRef(0);
  const renderFrameRef = useRef<number | null>(null);
  const runningRef = useRef(false);
  const runGenerationRef = useRef(0);

  useEffect(() => {
    const handleEvent = (raw: Event) => {
      const event = (raw as CustomEvent<StudioEvent<CentroidEvent>>).detail;
      if (event.event === "ws_lag") {
        const skipped = Number((event.payload as unknown as { skipped?: number }).skipped ?? 0);
        setStreamWarning(`Studio dropped ${skipped} WebSocket events; measurements may be incomplete.`);
        return;
      }
      if (event.event === "pose3d") {
        const p = event.payload as unknown as Pose3D;
        if (!runningRef.current) return;
        setPose({ id: p.id, position: p.position, hits: p.hits });
        return;
      }
      if (event.event !== "centroids") return;
      if (!runningRef.current) return;
      const p = event.payload;
      const streamIdentity = `${p.source_ip}:${p.boot_nonce}`;
      if (streamIdentityRef.current[p.camera_id] !== streamIdentity) {
        streamIdentityRef.current[p.camera_id] = streamIdentity;
        delete sequenceRef.current[p.camera_id];
        delete arrivalsRef.current[p.camera_id];
        delete latestRef.current[p.camera_id];
      }
      const priorSequence = sequenceRef.current[p.camera_id];
      if (priorSequence !== undefined) {
        const delta = (p.sequence - priorSequence) >>> 0;
        if (delta === 0 || delta >= 0x80000000) return;
      }
      sequenceRef.current[p.camera_id] = p.sequence;
      const now = performance.now();
      const arrivals = arrivalsRef.current[p.camera_id] ?? [];
      arrivals.push(now);
      while (arrivals.length > 1 && arrivals[0] < now - 1000) arrivals.shift();
      arrivalsRef.current[p.camera_id] = arrivals;
      const fps = arrivals.length > 1
        ? ((arrivals.length - 1) * 1000) / (arrivals[arrivals.length - 1] - arrivals[0])
        : 0;
      const previous = latestRef.current[p.camera_id];
      const sequenceDelta = previous ? (p.sequence - previous.sequence) >>> 0 : 1;
      const skipped = sequenceDelta > 0 && sequenceDelta < 0x80000000
        ? sequenceDelta - 1
        : 0;
      const next: CamState = {
        camera_id: p.camera_id,
        sequence: p.sequence,
        count: p.markers.length,
        markers: p.markers,
        last_update: Date.now(),
        width: p.width,
        height: p.height,
        fps,
        dropped: (previous?.dropped ?? 0) + skipped,
        frame_ready_us: p.frame_ready_us,
        preprocess_us: p.preprocess_us,
        detection_us: p.detection_us,
        clock_valid: (p.flags & 0x01) !== 0,
        clock_rev: p.clock_rev,
        clock_uncertainty_us: p.clock_uncertainty_us,
      };
      latestRef.current[p.camera_id] = next;
      pendingRef.current[p.camera_id] = next;
      pendingFramesRef.current++;

      /* Telemetry can arrive at hundreds of packets/s across the nodes. Keep
       * every ingress/sequence count, but publish only the latest marker set
       * once per display frame so React rendering cannot backpressure the WS. */
      if (renderFrameRef.current === null) {
        const renderGeneration = runGenerationRef.current;
        renderFrameRef.current = window.requestAnimationFrame(() => {
          if (!runningRef.current || renderGeneration !== runGenerationRef.current) {
            renderFrameRef.current = null;
            return;
          }
          const updates = pendingRef.current;
          const received = pendingFramesRef.current;
          pendingRef.current = {};
          pendingFramesRef.current = 0;
          renderFrameRef.current = null;
          setCams((current) => ({ ...current, ...updates }));
          setTotalFrames((count) => count + received);
        });
      }
    };
    window.addEventListener(STUDIO_EVENT, handleEvent);
    return () => {
      window.removeEventListener(STUDIO_EVENT, handleEvent);
      if (renderFrameRef.current !== null) {
        window.cancelAnimationFrame(renderFrameRef.current);
        renderFrameRef.current = null;
      }
      runningRef.current = false;
      runGenerationRef.current++;
      pendingRef.current = {};
      pendingFramesRef.current = 0;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    api.trackingStatus()
      .then((status) => {
        if (cancelled) return;
        runningRef.current = status.running;
        setRunning(status.running);
        setPhase(status.phase);
        setControlError(status.last_error);
        setRecording(status.recording);
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setControlError(error instanceof Error ? error.message : String(error));
        }
      })
      .finally(() => {
        if (!cancelled) setBusy(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const watchdog = window.setInterval(() => {
      const now = Date.now();
      setCams((current) => {
        let changed = false;
        const next = { ...current };
        for (const [id, camera] of Object.entries(current)) {
          if (now - camera.last_update > 1500 && (camera.fps !== 0 || camera.clock_valid)) {
            next[Number(id)] = { ...camera, fps: 0, clock_valid: false };
            latestRef.current[Number(id)] = next[Number(id)];
            changed = true;
          }
        }
        return changed ? next : current;
      });
    }, 500);
    return () => window.clearInterval(watchdog);
  }, []);

  async function start() {
    if (busy) return;
    setBusy(true);
    setPhase("starting");
    setControlError(null);
    try {
      const msg = await api.startTracking({ resolution, fps: cadence > 0 ? cadence : undefined });
      arrivalsRef.current = {};
      sequenceRef.current = {};
      latestRef.current = {};
      streamIdentityRef.current = {};
      pendingRef.current = {};
      pendingFramesRef.current = 0;
      runGenerationRef.current++;
      runningRef.current = true;
      setStreamWarning(null);
      setCams({});
      setTotalFrames(0);
      setPose(null);
      setRunning(true);
      setPhase("running");
      setRecording((await api.trackingStatus()).recording);
      console.log(msg);
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      setControlError(message);
      try {
        const status = await api.trackingStatus();
        runningRef.current = status.running;
        setRunning(status.running);
        setPhase(status.phase);
      } catch {
        setPhase("stopped");
      }
    } finally {
      setBusy(false);
    }
  }

  async function stop() {
    if (busy) return;
    setBusy(true);
    setPhase("stopping");
    setControlError(null);
    try {
      const msg = await api.stopTracking();
      runningRef.current = false;
      runGenerationRef.current++;
      if (renderFrameRef.current !== null) {
        window.cancelAnimationFrame(renderFrameRef.current);
        renderFrameRef.current = null;
      }
      pendingRef.current = {};
      pendingFramesRef.current = 0;
      setPose(null);
      setRunning(false);
      setPhase("stopped");
      setRecording((await api.trackingStatus()).recording);
      console.log(msg);
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      setControlError(message);
      try {
        const status = await api.trackingStatus();
        runningRef.current = status.running;
        setRunning(status.running);
        setPhase(status.phase);
      } catch {
        runningRef.current = true;
        setRunning(true);
        setPhase("degraded");
      }
    } finally {
      setBusy(false);
    }
  }

  const cameraNodes = nodes.filter((n) => n.node_id !== null);
  const camList = Object.values(cams).sort((a, b) => a.camera_id - b.camera_id);
  /* Judge the run by the slowest camera: tracking needs every camera on the
   * same slot, so one node lagging is the failure the operator must see. */
  const slowestFps = camList.length ? Math.min(...camList.map((camera) => camera.fps)) : 0;
  const verifiedFps = latestProfileFor(sweepHistory.data, resolution, "tracking")?.profile.fps ?? null;
  const sweepShortfall = running ? cadenceShortfall(cadence > 0 ? cadence : verifiedFps ?? 0, slowestFps, verifiedFps) : null;

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Tracking</h1>
          <p className="text-sm text-muted-foreground">
            {cameraNodes.length} camera nodes · {totalFrames} telemetry frames ·{" "}
            {busy ? phase : running ? "LIVE" : phase}
          </p>
          {recording?.path && (
            <p className="max-w-3xl truncate font-mono text-xs text-muted-foreground" title={recording.path}>
              MCAP {recording.active ? "recording" : "saved"}: {recording.path} · {recording.written} frames
              {recording.dropped > 0 ? ` · ${recording.dropped} recorder drops` : ""}
            </p>
          )}
        </div>
        <div className="flex gap-2">
          <Button onClick={start} disabled={running || busy}>
            <Play className="mr-2 h-4 w-4" /> {phase === "starting" ? "Starting…" : "Start"}
          </Button>
          <Button onClick={stop} disabled={!running || busy} variant="destructive">
            <Square className="mr-2 h-4 w-4" /> {phase === "stopping" ? "Stopping…" : "Stop"}
          </Button>
        </div>
      </div>

      <Card className="flex flex-wrap items-end gap-4 p-4">
        <label className="space-y-1.5 text-xs font-medium text-muted-foreground">
          Resolution
          <select
            className="ml-0 block rounded border bg-background px-2 py-1.5 text-sm text-foreground"
            value={resolution}
            disabled={running || busy}
            onChange={(event) => setResolution(event.target.value)}
          >
            <option value="qvga">320×240 (QVGA)</option>
            <option value="vga">640×480 (VGA)</option>
            <option value="hd">1280×720 (HD)</option>
          </select>
        </label>
        <CadenceSelect
          value={cadence}
          resolution={resolution}
          stream="tracking"
          disabled={running || busy}
          autoLabel="Auto · uncapped"
          onChange={setCadence}
        />
        <div className="ml-auto">
          <RecordToggle source="tracking" />
        </div>
      </Card>

      {sweepShortfall && (
        <div className="rounded-md border border-amber-500/50 bg-amber-500/10 px-3 py-2 text-sm text-amber-300">
          {sweepShortfall}
        </div>
      )}

      {streamWarning && (
        <div className="rounded-md border border-destructive/50 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {streamWarning}
        </div>
      )}

      {controlError && (
        <div className="rounded-md border border-destructive/50 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {controlError}
        </div>
      )}

      {pose && (
        <Card className="px-4 py-3">
          <div className="flex flex-wrap items-center gap-x-6 gap-y-1">
            <Badge>3D marker #{pose.id}</Badge>
            <span className="font-mono text-sm tabular-nums">
              X {pose.position[0].toFixed(1)} · Y {pose.position[1].toFixed(1)} · Z{" "}
              {pose.position[2].toFixed(1)} mm
            </span>
            <span className="text-xs text-muted-foreground">{pose.hits} estimates</span>
          </div>
        </Card>
      )}

      {!running && camList.length === 0 ? (
        <div className="rounded-lg border border-border p-8 text-center text-muted-foreground">
          Press <strong>Start</strong> to put every camera node into uncapped centroid mode.
          Only marker telemetry is transferred; no preview pixels use USB or Wi-Fi bandwidth.
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {camList.map((cam) => (
            <Card key={cam.camera_id} className="overflow-hidden">
              <div className="flex items-center justify-between border-b border-border px-3 py-2">
                <div className="flex items-center gap-2">
                  <Badge variant="secondary">cam {cam.camera_id}</Badge>
                  <span className="text-xs text-muted-foreground">
                    seq {cam.sequence}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <Badge variant="outline" className="tabular-nums">
                    {cam.fps.toFixed(1)} FPS
                  </Badge>
                  <Badge variant={cam.clock_valid ? "secondary" : "destructive"}>
                    {cam.clock_valid
                      ? `clock ±${cam.clock_uncertainty_us} µs`
                      : "clock invalid"}
                  </Badge>
                  <span className="text-sm font-bold text-primary">{cam.count} dots</span>
                </div>
              </div>
              <div className="aspect-[4/3] bg-black">
                <svg
                  viewBox={`0 0 ${cam.width} ${cam.height}`}
                  role="img"
                  aria-label={`Camera ${cam.camera_id} centroid preview`}
                  className="h-full w-full"
                >
                  {cam.markers.map((marker, index) => (
                    <circle
                      key={`${cam.sequence}:${index}`}
                      cx={marker.x}
                      cy={marker.y}
                      r={Math.max(3, Math.min(12, Math.sqrt(marker.area)))}
                      fill="rgb(248 250 252)"
                      fillOpacity={Math.max(0.45, marker.peak / 255)}
                      stroke="rgb(34 211 238)"
                      strokeWidth="1.5"
                    />
                  ))}
                </svg>
              </div>
              <div className="grid grid-cols-2 gap-x-3 border-t border-border px-3 py-2 font-mono text-[10px] text-muted-foreground">
                <span>capture→ready {cam.frame_ready_us} µs</span>
                <span>undistort {cam.preprocess_us} µs</span>
                <span>detect {cam.detection_us} µs</span>
                <span>dropped {cam.dropped}</span>
              </div>
            </Card>
          ))}
        </div>
      )}
    </div>
  );
}
