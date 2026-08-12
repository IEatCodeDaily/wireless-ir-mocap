"use client";

import { useState, useEffect, useRef, Suspense } from "react";
import { Canvas } from "@react-three/fiber";
import { OrbitControls, Html, Line } from "@react-three/drei";
import * as THREE from "three";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Boxes, Camera, LoaderCircle, Usb, Wifi } from "lucide-react";

interface ExtrinsicEntry {
  camera_id: number;
  R: number[][];
  t: number[];
  reproj_error?: number;
}

// Renders a solved camera pose as a frustum + label. Unused until the Rust
// extrinsic solver is ported (extrinsics is always [] today), but kept here so
// the 3D scene lights up automatically once poses become available.
function CameraFrustum({ ext, color }: { ext: ExtrinsicEntry; color: string }) {
  const scale = 0.001;
  const pos = new THREE.Vector3(ext.t[0] * scale, ext.t[1] * scale, ext.t[2] * scale);
  const R = new THREE.Matrix3().set(
    ext.R[0][0], ext.R[0][1], ext.R[0][2],
    ext.R[1][0], ext.R[1][1], ext.R[1][2],
    ext.R[2][0], ext.R[2][1], ext.R[2][2]
  );
  const fwd = new THREE.Vector3(0, 0, -1).applyMatrix3(R.clone().transpose());
  const tip = pos.clone().add(fwd.multiplyScalar(0.2));
  return (
    <group>
      <Line points={[pos, tip]} color={color} lineWidth={2} />
      <mesh position={pos}>
        <boxGeometry args={[0.03, 0.03, 0.04]} />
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

function ConnectionIcon({ connection }: { connection: string }) {
  if (connection === "usb") return <Usb className="h-3 w-3" />;
  if (connection === "both")
    return (
      <span className="flex gap-0.5">
        <Usb className="h-3 w-3" />
        <Wifi className="h-3 w-3" />
      </span>
    );
  return <Wifi className="h-3 w-3" />;
}

export default function ExtrinsicPage() {
  const nodes = useStore((s) => s.nodes);
  const [extrinsics, setExtrinsics] = useState<ExtrinsicEntry[]>([]);
  const [capturing, setCapturing] = useState(false);
  const [frames, setFrames] = useState<Record<string, string>>({}); // port -> object URL
  const [frameErrors, setFrameErrors] = useState<Record<string, string>>({});
  const [cmdStatus, setCmdStatus] = useState<Record<string, string>>({}); // port -> last `mode frame` result
  const [error, setError] = useState("");
  const framesRef = useRef<Record<string, string>>({});

  const initiators = nodes.filter((n) => n.online && n.role === "INITIATOR");
  const netCount = initiators.filter((n) => n.ip_address).length;

  // Keep a ref of current frame URLs so we can revoke them on unmount / re-capture.
  useEffect(() => {
    framesRef.current = frames;
  }, [frames]);
  useEffect(() => {
    return () => {
      Object.values(framesRef.current).forEach((u) => URL.revokeObjectURL(u));
    };
  }, []);

  // Stubbed for now — api.getExtrinsics() resolves to []. Kept so that once the
  // Rust backend exposes an extrinsics command, solved poses render immediately.
  useEffect(() => {
    let mounted = true;
    api
      .getExtrinsics()
      .then((e: unknown) => {
        if (mounted) setExtrinsics((e as ExtrinsicEntry[]) ?? []);
      })
      .catch(() => {});
    return () => {
      mounted = false;
    };
  }, []);

  async function captureFrames() {
    if (initiators.length === 0) {
      setError("No online initiator nodes. Assign INITIATOR roles and bring nodes online first.");
      return;
    }
    setCapturing(true);
    setError("");

    // Revoke any previous frame URLs before refreshing.
    Object.values(framesRef.current).forEach((u) => URL.revokeObjectURL(u));
    setFrames({});
    setFrameErrors({});
    setCmdStatus({});

    // 1. Put every initiator into frame_sync mode (`mode frame 100`) so each
    //    captures ~100 synchronized frames and serves them on TCP:8080.
    const cmdResults = await Promise.allSettled(
      initiators.map((n) => api.rawCommand(n.port, "mode frame 100"))
    );
    const nextStatus: Record<string, string> = {};
    cmdResults.forEach((r, i) => {
      const n = initiators[i];
      nextStatus[n.port] =
        r.status === "fulfilled"
          ? `frame_sync ok${r.value ? `: ${String(r.value).trim().slice(0, 40)}` : ""}`
          : `cmd failed: ${r.reason instanceof Error ? r.reason.message : String(r.reason)}`;
    });
    setCmdStatus(nextStatus);

    // 2. Give the firmware a beat to capture + start serving, then pull one
    //    JPEG per initiator that has a Wi-Fi IP (via the Tauri `frame` command).
    await new Promise((r) => setTimeout(r, 500));

    const netNodes = initiators.filter((n) => n.ip_address);
    const frameResults = await Promise.allSettled(
      netNodes.map((n) => api.frameUrl(n.port, n.ip_address!))
    );
    const nextFrames: Record<string, string> = {};
    const nextErrors: Record<string, string> = {};
    frameResults.forEach((r, i) => {
      const n = netNodes[i];
      if (r.status === "fulfilled") nextFrames[n.port] = r.value;
      else
        nextErrors[n.port] =
          r.reason instanceof Error ? r.reason.message : String(r.reason);
    });
    setFrames(nextFrames);
    setFrameErrors(nextErrors);
    setCapturing(false);
  }

  const colors = ["#5b9dff", "#4ade80", "#fbbf24", "#f87171", "#a78bfa"];

  return (
    <div className="space-y-6">
      {error && (
        <div className="rounded-md border border-red-600/30 bg-red-600/10 p-3 text-sm text-red-400">
          {error}
        </div>
      )}

      <div>
        <h1 className="text-2xl font-bold tracking-tight">Extrinsic Calibration</h1>
        <p className="text-sm text-muted-foreground">
          Put initiator nodes into <code>frame_sync</code>, capture synchronized
          frames, then solve for camera poses. {initiators.length} initiator
          node{initiators.length === 1 ? "" : "s"} online ({netCount} on Wi-Fi).
        </p>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        {/* 3D scene — placeholder until the solver is ported. */}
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
                    <pointLight position={[2, 2, 2]} intensity={0.5} />
                    <gridHelper args={[4, 20, 0x333333, 0x222222]} />
                    {extrinsics.map((e, i) => (
                      <CameraFrustum
                        key={e.camera_id}
                        ext={e}
                        color={colors[i % colors.length]}
                      />
                    ))}
                    {extrinsics.length === 0 && (
                      <Html center>
                        <div className="max-w-xs rounded bg-black/70 px-3 py-2 text-center text-xs text-muted-foreground">
                          Camera poses will appear here once the extrinsic
                          solver is ported to Rust.
                        </div>
                      </Html>
                    )}
                    <OrbitControls makeDefault />
                  </Suspense>
                </Canvas>
              </div>
            </CardContent>
          </Card>
        </div>

        {/* Right column: nodes + capture + result. */}
        <div className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>Initiator Nodes ({initiators.length})</CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
              {initiators.length === 0 ? (
                <p className="text-xs text-muted-foreground">
                  No online initiator nodes. Assign INITIATOR roles and bring
                  nodes online on the Nodes page.
                </p>
              ) : (
                initiators.map((n) => (
                  <div key={n.port} className="space-y-0.5">
                    <div className="flex items-center justify-between text-sm">
                      <span className="font-mono">
                        {n.port}{" "}
                        <span className="text-muted-foreground">
                          (id {n.node_id ?? "?"})
                        </span>
                      </span>
                      <span className="flex items-center gap-2 text-muted-foreground">
                        {n.ip_address ? (
                          <span className="font-mono text-[11px]">{n.ip_address}</span>
                        ) : (
                          <span className="text-[11px] text-amber-500">no IP</span>
                        )}
                        <ConnectionIcon connection={n.connection} />
                      </span>
                    </div>
                    {cmdStatus[n.port] && (
                      <div className="font-mono text-[10px] text-muted-foreground">
                        {cmdStatus[n.port]}
                      </div>
                    )}
                  </div>
                ))
              )}
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Synchronized Capture</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              <p className="text-xs text-muted-foreground">
                Sends <code className="font-mono">mode frame 100</code> to every
                initiator via <code className="font-mono">send_command</code>,
                then pulls one JPEG from each node&apos;s TCP:8080 stream.
              </p>
              <Button
                className="w-full"
                onClick={captureFrames}
                disabled={capturing || initiators.length === 0}
              >
                {capturing ? (
                  <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />
                ) : (
                  <Camera className="mr-2 h-4 w-4" />
                )}
                Capture Synchronized Frames
              </Button>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Extrinsic Result</CardTitle>
            </CardHeader>
            <CardContent>
              <div className="rounded-md border border-amber-600/30 bg-amber-600/10 p-3 text-sm text-amber-300">
                Extrinsic calibration solver: pending Rust port
              </div>
              <p className="mt-2 text-xs text-muted-foreground">
                Once ported, this will show each camera&apos;s rotation{" "}
                <span className="font-mono">R</span>, translation{" "}
                <span className="font-mono">t</span>, and per-camera reprojection
                error.
              </p>
            </CardContent>
          </Card>
        </div>
      </div>

      {/* Captured frames */}
      <Card>
        <CardHeader>
          <CardTitle>Captured Frames</CardTitle>
        </CardHeader>
        <CardContent>
          {Object.keys(frames).length === 0 &&
          Object.keys(frameErrors).length === 0 ? (
            <p className="text-sm text-muted-foreground">
              No frames captured yet. Press{" "}
              <strong>Capture Synchronized Frames</strong> to put the initiators
              into frame_sync and pull a still from each.
            </p>
          ) : (
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
              {initiators.map((n) => {
                const url = frames[n.port];
                const err = frameErrors[n.port];
                return (
                  <div key={n.port} className="space-y-1">
                    <div className="flex items-center justify-between text-xs">
                      <span className="font-mono">
                        {n.port} (id {n.node_id ?? "?"})
                      </span>
                      {n.ip_address ? (
                        <Badge variant="secondary" className="text-[10px]">
                          cam {n.node_id ?? "?"}
                        </Badge>
                      ) : (
                        <Badge variant="outline" className="text-[10px] text-amber-500">
                          no Wi-Fi IP
                        </Badge>
                      )}
                    </div>
                    <div className="aspect-[4/3] bg-black flex items-center justify-center rounded-md border border-border overflow-hidden">
                      {url ? (
                        // eslint-disable-next-line @next/next/no-img-element
                        <img
                          src={url}
                          alt={`frame ${n.port}`}
                          className="w-full h-full object-contain"
                        />
                      ) : err ? (
                        <span className="px-3 text-center text-xs text-red-400">
                          {err}
                        </span>
                      ) : (
                        <span className="text-xs text-muted-foreground">
                          waiting…
                        </span>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
