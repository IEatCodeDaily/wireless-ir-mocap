"use client";

import { useState, useEffect, useRef, Suspense } from "react";
import { Canvas, useFrame } from "@react-three/fiber";
import { OrbitControls, Html } from "@react-three/drei";
import * as THREE from "three";
import { useStore } from "@/lib/store";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Radar, Play, Square, LoaderCircle, Activity, Zap } from "lucide-react";

/** A tracked marker point that updates from websocket data. */
function TrackedPoint({ positionRef }: { positionRef: React.MutableRefObject<[number, number, number]> }) {
  const meshRef = useRef<THREE.Mesh>(null);
  useFrame(() => {
    if (meshRef.current) {
      const [x, y, z] = positionRef.current;
      meshRef.current.position.set(x / 1000, y / 1000, z / 1000);
    }
  });
  return (
    <mesh ref={meshRef}>
      <sphereGeometry args={[0.02, 16, 16]} />
      <meshStandardMaterial color="#4ade80" emissive="#4ade80" emissiveIntensity={0.8} />
    </mesh>
  );
}

export default function TrackingPage() {
  const nodes = useStore((s) => s.nodes);
  const cal = useStore((s) => s.calibration);
  const [mode, setMode] = useState<"synced" | "async">("synced");
  const [staggerMs, setStaggerMs] = useState(30);
  const [fps, setFps] = useState(15);
  const [running, setRunning] = useState(false);
  const [playbackRunning, setPlaybackRunning] = useState(false);
  const [trackedPoints, setTrackedPoints] = useState<number[][]>([]);
  const pointRefs = useRef<React.MutableRefObject<[number, number, number]>[]>([]);

  const onlineCams = nodes.filter((n) => n.online && n.ip_address && n.node_id !== null);

  // Listen for tracking updates from the websocket.
  // Only depend on the specific fields we consume to avoid re-render storms.
  const trackPoints = cal?.phase === "track" ? cal.points : null;
  useEffect(() => {
    if (!trackPoints) return;
    setTrackedPoints(trackPoints);
    // Grow refs array synchronously to avoid undefined access in render.
    while (pointRefs.current.length < trackPoints.length) {
      pointRefs.current.push({ current: [0, 0, 0] });
    }
    // Trim on shrink.
    if (pointRefs.current.length > trackPoints.length) {
      pointRefs.current = pointRefs.current.slice(0, trackPoints.length);
    }
    trackPoints.forEach((p: number[], i: number) => {
      if (pointRefs.current[i]) {
        pointRefs.current[i].current = [p[0], p[1], p[2]];
      }
    });
  }, [trackPoints]);

  const [error, setError] = useState("");

  async function start() {
    setError("");
    setRunning(true);
    setTrackedPoints([]);
    pointRefs.current = [];
    try {
      const params = new URLSearchParams({ mode, fps: String(fps), stagger_ms: String(staggerMs) });
      const res = await fetch(`/api/tracking/start?${params}`, { method: "POST" });
      if (!res.ok) {
        const err = await res.text();
        setError(err);
        setRunning(false);
      }
    } catch (e: any) {
      setError(e.message || String(e));
      setRunning(false);
    }
  }

  async function stop() {
    try {
      await fetch("/api/tracking/stop", { method: "POST" });
    } catch (e: any) {
      setError(e.message || String(e));
    } finally {
      setRunning(false);
    }
  }

  // Reset playbackRunning when playback completes.
  useEffect(() => {
    if (cal?.phase === "playback_done") {
      setPlaybackRunning(false);
    }
  }, [cal?.phase]);

  return (
    <div className="space-y-6">
      {error && (
        <div className="rounded-md border border-red-600/30 bg-red-600/10 p-3 text-sm text-red-400">
          {error}
        </div>
      )}
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Live Tracking</h1>
          <p className="text-sm text-muted-foreground">
            Real-time multi-camera marker triangulation · {onlineCams.length} cameras available
          </p>
        </div>
        <Badge variant={running ? "default" : "secondary"}>
          {running ? (
            <><Activity className="mr-1 h-3 w-3 animate-pulse" /> tracking</>
          ) : "stopped"}
        </Badge>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        {/* 3D live view */}
        <div className="lg:col-span-2">
          <Card>
            <CardHeader>
              <CardTitle className="flex items-center gap-2">
                <Radar className="h-4 w-4" /> 3D Position
              </CardTitle>
            </CardHeader>
            <CardContent>
              <div className="h-[450px] rounded-md border border-border bg-black/70">
                <Canvas camera={{ position: [1.5, 1, 2], fov: 55 }}>
                  <Suspense fallback={null}>
                    <ambientLight intensity={0.4} />
                    <gridHelper args={[4, 20, 0x333333, 0x222222]} />
                    {trackedPoints.map((_, i) => {
                      // Grow refs synchronously during render to avoid undefined.
                      while (pointRefs.current.length <= i) {
                        pointRefs.current.push({ current: [0, 0, 0] });
                      }
                      // Trim trailing refs if point count decreased.
                      if (i === trackedPoints.length - 1 && pointRefs.current.length > trackedPoints.length) {
                        pointRefs.current = pointRefs.current.slice(0, trackedPoints.length);
                      }
                      return pointRefs.current[i] ? (
                        <TrackedPoint key={i} positionRef={pointRefs.current[i]} />
                      ) : null;
                    })}
                    <OrbitControls makeDefault />
                  </Suspense>
                </Canvas>
              </div>
              {trackedPoints.length > 0 && (
                <div className="mt-2 flex gap-4 text-xs font-mono text-muted-foreground">
                  {trackedPoints.map((p, i) => (
                    <span key={i}>
                      P{i}: ({(p[0]/1000).toFixed(2)}, {(p[1]/1000).toFixed(2)}, {(p[2]/1000).toFixed(2)})m
                    </span>
                  ))}
                </div>
              )}
            </CardContent>
          </Card>
        </div>

        {/* Controls */}
        <div className="space-y-4">
          <Card>
            <CardHeader><CardTitle>Mode</CardTitle></CardHeader>
            <CardContent className="space-y-4">
              <div>
                <Label>Tracking mode</Label>
                <Select value={mode} onValueChange={(v) => setMode(v as any)} disabled={running}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="synced">
                      <span className="flex items-center gap-2">
                        <Activity className="h-3 w-3" /> Synced — simultaneous capture
                      </span>
                    </SelectItem>
                    <SelectItem value="async">
                      <span className="flex items-center gap-2">
                        <Zap className="h-3 w-3" /> Async — staggered (higher rate)
                      </span>
                    </SelectItem>
                  </SelectContent>
                </Select>
                <p className="mt-1 text-xs text-muted-foreground">
                  {mode === "synced"
                    ? "All cameras grab at the same instant. Simplest, most accurate spatially."
                    : "Cameras grab in round-robin with a stagger. N× the per-camera rate, but frames are temporally offset."}
                </p>
              </div>

              {mode === "async" && (
                <div>
                  <Label>Stagger: {staggerMs}ms between cameras</Label>
                  <input
                    type="range" min={5} max={100} value={staggerMs}
                    onChange={(e) => setStaggerMs(+e.target.value)}
                    className="w-full" disabled={running}
                  />
                </div>
              )}

              <div>
                <Label>Target: {fps} fps</Label>
                <input
                  type="range" min={5} max={60} value={fps}
                  onChange={(e) => setFps(+e.target.value)}
                  className="w-full" disabled={running}
                />
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader><CardTitle>Cameras</CardTitle></CardHeader>
            <CardContent className="space-y-1">
              {onlineCams.map((n) => (
                <div key={n.port} className="flex items-center justify-between text-xs">
                  <span className="font-mono">{n.port} (id {n.node_id})</span>
                  <span className="text-muted-foreground">{n.ip_address}</span>
                </div>
              ))}
              {onlineCams.length < 2 && (
                <p className="text-xs text-amber-500">Need ≥2 cameras for triangulation.</p>
              )}
            </CardContent>
          </Card>

          <Button
            className="w-full"
            size="lg"
            variant={running ? "destructive" : "default"}
            onClick={running ? stop : start}
            disabled={!running && onlineCams.length < 2}
          >
            {running ? (
              <><Square className="mr-2 h-4 w-4" /> Stop tracking</>
            ) : (
              <><Play className="mr-2 h-4 w-4" /> Start {mode} tracking</>
            )}
          </Button>
        </div>
      </div>

      {/* Footage playback + historical recording */}
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <Activity className="h-4 w-4" /> Historical Playback &amp; Recording
          </CardTitle>
        </CardHeader>
        <CardContent>
          <div className="flex flex-wrap items-center gap-4">
            <div className="text-sm text-muted-foreground">
              Process recorded 4-camera footage through the tracking pipeline.
              Results saved to CSV + Rerun .rrd for analysis.
            </div>
            <div className="flex gap-2">
              <Button
                variant="outline"
                disabled={!!playbackRunning}
                onClick={async () => {
                  setPlaybackRunning(true);
                  try {
                    const resp = await fetch("/api/playback/start?stride=10", { method: "POST" });
                    if (!resp.ok) {
                      setError(await resp.text());
                      setPlaybackRunning(false);
                    }
                  } catch (e: any) {
                    setError(e.message || String(e));
                    setPlaybackRunning(false);
                  }
                }}
              >
                <Play className="mr-2 h-4 w-4" /> Process footage (every 10th frame)
              </Button>
              <Button
                variant="outline"
                disabled={!playbackRunning}
                onClick={async () => {
                  try {
                    await fetch("/api/playback/stop", { method: "POST" });
                  } catch (e: any) {
                    setError(e.message || String(e));
                  } finally {
                    setPlaybackRunning(false);
                  }
                }}
              >
                <Square className="mr-2 h-4 w-4" /> Stop
              </Button>
            </div>
          </div>
          {cal?.phase === "playback" && (
            <div className="mt-3">
              <div className="mb-1 text-xs text-muted-foreground">
                Frame {cal.frame}/{cal.total} — {cal.n_points || 0} points
              </div>
              <div className="h-2 rounded-full bg-muted">
                <div
                  className="h-2 rounded-full bg-primary transition-all"
                  style={{ width: `${cal.total ? ((cal.frame ?? 0) / cal.total) * 100 : 0}%` }}
                />
              </div>
            </div>
          )}
          {cal?.phase === "playback_done" && (
            <div className="mt-3 rounded-md border border-green-600/30 bg-green-600/10 p-3 text-sm">
              <strong>Playback complete.</strong> Recordings saved:
              {cal.recording && (
                <div className="mt-1 font-mono text-xs text-muted-foreground">
                  Rerun: {cal.recording}
                </div>
              )}
              {cal.csv && (
                <div className="font-mono text-xs text-muted-foreground">
                  CSV: {cal.csv}
                </div>
              )}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
