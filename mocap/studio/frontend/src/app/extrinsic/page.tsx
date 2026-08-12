"use client";

import { useState, useEffect, Suspense } from "react";
import { Canvas } from "@react-three/fiber";
import { OrbitControls, Line, Html } from "@react-three/drei";
import * as THREE from "three";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Boxes, Plus, Trash2, Play, LoaderCircle, RefreshCw } from "lucide-react";

interface RigPoint { x: number; y: number; z: number; }
interface ExtrinsicEntry { camera_id: number; R: number[][]; t: number[]; reproj_error?: number; }

function RigMarkers({ points }: { points: RigPoint[] }) {
  return (
    <>
      {points.map((p, i) => (
        <group key={i} position={[p.x / 1000, p.y / 1000, p.z / 1000]}>
          <mesh>
            <sphereGeometry args={[0.015, 16, 16]} />
            <meshStandardMaterial color="#fbbf24" emissive="#fbbf24" emissiveIntensity={0.5} />
          </mesh>
          <Html distanceFactor={8} occlude>
            <div className="rounded bg-black/70 px-1 py-0.5 text-xs text-amber-300 font-mono">
              {i}
            </div>
          </Html>
        </group>
      ))}
    </>
  );
}

function CameraFrustum({ ext, color }: { ext: ExtrinsicEntry; color: string }) {
  const scale = 0.001;
  const pos = new THREE.Vector3(ext.t[0]*scale, ext.t[1]*scale, ext.t[2]*scale);
  const R = new THREE.Matrix3().set(
    ext.R[0][0], ext.R[0][1], ext.R[0][2],
    ext.R[1][0], ext.R[1][1], ext.R[1][2],
    ext.R[2][0], ext.R[2][1], ext.R[2][2]
  );
  const fwd = new THREE.Vector3(0,0,-1).applyMatrix3(R.clone().transpose());
  const tip = pos.clone().add(fwd.multiplyScalar(0.2));
  return (
    <group>
      <Line points={[pos, tip]} color={color} lineWidth={2} />
      <mesh position={pos}>
        <boxGeometry args={[0.03,0.03,0.04]} />
        <meshStandardMaterial color={color} />
      </mesh>
      <Html position={pos} distanceFactor={8} occlude>
        <div className="rounded bg-black/70 px-1.5 py-0.5 text-xs text-white font-mono">
          cam {ext.camera_id}
        </div>
      </Html>
    </group>
  );
}

export default function ExtrinsicPage() {
  const nodes = useStore((s) => s.nodes);
  const cal = useStore((s) => s.calibration);
  const [rigPoints, setRigPoints] = useState<RigPoint[]>([
    { x: 0, y: 0, z: 0 },
    { x: 100, y: 0, z: 0 },
    { x: 0, y: 100, z: 0 },
    { x: 100, y: 100, z: 0 },
    { x: 50, y: 50, z: 50 },
  ]);
  const [extrinsics, setExtrinsics] = useState<ExtrinsicEntry[]>([]);
  const [running, setRunning] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  const onlineCams = nodes.filter((n) => n.online && n.ip_address && n.node_id !== null);

  async function loadExtrinsics() {
    setLoading(true);
    try {
      setExtrinsics(await api.getExtrinsics());
    } catch (e: any) {
      setError(e.message || "Failed to load extrinsics");
    } finally {
      setLoading(false);
    }
  }
  useEffect(() => { loadExtrinsics(); }, []);

  function addPoint() {
    setRigPoints([...rigPoints, { x: 0, y: 0, z: 0 }]);
  }
  function removePoint(i: number) {
    setRigPoints(rigPoints.filter((_, idx) => idx !== i));
  }
  function updatePoint(i: number, axis: "x"|"y"|"z", val: number) {
    const pts = [...rigPoints];
    pts[i] = { ...pts[i], [axis]: val };
    setRigPoints(pts);
  }

  async function calibrate() {
    if (rigPoints.length < 4) {
      setError("Need at least 4 non-coplanar rig points.");
      return;
    }
    if (onlineCams.length < 2) {
      setError("Need at least 2 cameras online with IPs.");
      return;
    }
    setRunning(true);
    setError("");
    const rig = rigPoints.map(p => [p.x, p.y, p.z]);
    try {
      const rigStr = encodeURIComponent(JSON.stringify(rig));
      const resp = await fetch(`/api/extrinsic/calibrate?rig_points=${rigStr}&frames_per_cam=5`, {
        method: "POST",
      });
      if (!resp.ok) {
        const errText = await resp.text();
        setError(`Calibration failed: ${errText}`);
      } else {
        await loadExtrinsics();
      }
    } catch (e: any) {
      setError(e.message || String(e));
    } finally {
      setRunning(false);
    }
  }

  const colors = ["#5b9dff", "#4ade80", "#fbbf24", "#f87171", "#a78bfa"];

  return (
    <div className="space-y-6">
      {error && (
        <div className="rounded-md border border-red-600/30 bg-red-600/10 p-3 text-sm text-red-400">
          {error}
        </div>
      )}
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Extrinsic Calibration</h1>
          <p className="text-sm text-muted-foreground">
            Define the calibration rig, capture from {onlineCams.length} cameras, solve poses.
          </p>
        </div>
        <Button variant="outline" onClick={loadExtrinsics} disabled={loading}>
          {loading ? <LoaderCircle className="h-4 w-4 animate-spin" /> : <RefreshCw className="h-4 w-4" />}
          <span className="ml-2">Reload</span>
        </Button>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        {/* 3D scene */}
        <div className="lg:col-span-2">
          <Card>
            <CardHeader>
              <CardTitle className="flex items-center gap-2">
                <Boxes className="h-4 w-4" /> 3D Layout
              </CardTitle>
            </CardHeader>
            <CardContent>
              <div className="h-[450px] rounded-md border border-border bg-black/60">
                <Canvas camera={{ position: [2, 1.5, 2], fov: 50 }}>
                  <Suspense fallback={null}>
                    <ambientLight intensity={0.5} />
                    <pointLight position={[2,2,2]} intensity={0.5} />
                    <gridHelper args={[4, 20, 0x333333, 0x222222]} />
                    <RigMarkers points={rigPoints} />
                    {extrinsics.map((e, i) => (
                      <CameraFrustum key={e.camera_id} ext={e} color={colors[i % colors.length]} />
                    ))}
                    <OrbitControls makeDefault />
                  </Suspense>
                </Canvas>
              </div>
            </CardContent>
          </Card>
        </div>

        {/* Rig editor + cameras */}
        <div className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle className="flex items-center justify-between">
                Calibration Rig
                <Button size="sm" variant="ghost" onClick={addPoint} aria-label="Add rig point" title="Add point">
                  <Plus className="h-3 w-3" />
                </Button>
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
              <p className="text-xs text-muted-foreground mb-2">
                3D marker positions (mm) on the calibration wand/rig.
              </p>
              {rigPoints.map((p, i) => (
                <div key={i} className="flex items-center gap-1">
                  <span className="w-6 text-xs font-mono text-muted-foreground">{i}</span>
                  <Input className="h-7 w-16 font-mono text-xs" type="number" value={p.x}
                    onChange={(e) => updatePoint(i, "x", +e.target.value)} />
                  <Input className="h-7 w-16 font-mono text-xs" type="number" value={p.y}
                    onChange={(e) => updatePoint(i, "y", +e.target.value)} />
                  <Input className="h-7 w-16 font-mono text-xs" type="number" value={p.z}
                    onChange={(e) => updatePoint(i, "z", +e.target.value)} />
                  <Button size="sm" variant="ghost" className="h-7 px-1" onClick={() => removePoint(i)}
                    aria-label={`Remove point ${i}`} title={`Remove point ${i}`}>
                    <Trash2 className="h-3 w-3" />
                  </Button>
                </div>
              ))}
            </CardContent>
          </Card>

          <Card>
            <CardHeader><CardTitle>Cameras ({onlineCams.length} online)</CardTitle></CardHeader>
            <CardContent className="space-y-2">
              {onlineCams.map((n) => {
                const ext = extrinsics.find(e => e.camera_id === n.node_id);
                return (
                  <div key={n.port} className="flex items-center justify-between text-sm">
                    <span className="font-mono">{n.port} (id {n.node_id})</span>
                    {ext ? (
                      <Badge className="bg-green-600">{ext.reproj_error?.toFixed(1) ?? "?"}px</Badge>
                    ) : (
                      <span className="text-xs text-amber-500">uncalibrated</span>
                    )}
                  </div>
                );
              })}
            </CardContent>
          </Card>

          <Button className="w-full" onClick={calibrate} disabled={running || onlineCams.length < 2}>
            {running ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Play className="mr-2 h-4 w-4" />}
            Calibrate Extrinsic ({onlineCams.length} cams)
          </Button>
          {cal?.phase?.startsWith("extrinsic") && (
            <p className="text-center text-xs text-muted-foreground capitalize">
              {cal.phase.replace(/_/g, " ")}…
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
