"use client";

import { useState, useEffect, useRef, Suspense } from "react";
import { Canvas } from "@react-three/fiber";
import { OrbitControls, Html, Line } from "@react-three/drei";
import * as THREE from "three";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Boxes, Camera, FlaskConical, LoaderCircle, Usb, Wifi } from "lucide-react";

interface ExtrinsicEntry {
  camera_id: number;
  R: number[][];
  t: number[];
  reproj_error: number;
}

// Renders a solved camera pose as a frustum + label.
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
  const [solving, setSolving] = useState(false);
  const [cols, setCols] = useState(9);
  const [rows, setRows] = useState(7);
  const [squareMm, setSquareMm] = useState(30);
  const [target, setTarget] = useState<"checkerboard_magenta" | "checkerboard_ambiguous" | "ir_constellation">("checkerboard_magenta");
  const [constellation, setConstellation] = useState("0,0,0\n100,0,0\n0,100,0\n0,0,100");
  const [solveError, setSolveError] = useState("");
  const [simulated, setSimulated] = useState(false);
  const [frames, setFrames] = useState<Record<string, string>>({}); // port -> object URL
  const [frameErrors, setFrameErrors] = useState<Record<string, string>>({});
  const [cmdStatus, setCmdStatus] = useState<Record<string, string>>({}); // port -> last `mode frame` result
  const [error, setError] = useState("");
  const framesRef = useRef<Record<string, string>>({});
  // Raw JPEG bytes of the latest captured frame per node id, for the solver.
  const jpegRef = useRef<Record<number, Uint8Array>>({});

  // Current firmware emits role NODE fleet-wide (every node is a plain STA +
  // FTM initiator since e46027f); INITIATOR is the legacy string older
  // images reported. Accept both so the page works across fleet builds.
  const initiators = nodes.filter(
    (n) => n.online && (n.role === "NODE" || n.role === "INITIATOR"),
  );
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

  // Solved poses render in the 3D scene above as soon as solve succeeds.
  useEffect(() => {
    if (extrinsics.length === 0) return;
  }, [extrinsics]);

  async function captureFrames() {
    if (initiators.length === 0) {
      setError("No online initiator nodes. Assign INITIATOR roles and bring nodes online first.");
      return;
    }
    setCapturing(true);
    setError("");
    try {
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
      const { session } = await api.startCameraSession();
      const frameResults = await Promise.allSettled(
        netNodes.map((n) => api.frame(n.port, n.ip_address!, session, true))
      );
      const nextFrames: Record<string, string> = {};
      const nextErrors: Record<string, string> = {};
      const nextJpeg: Record<number, Uint8Array> = {};
      frameResults.forEach((r, i) => {
        const n = netNodes[i];
        if (r.status === "fulfilled") {
          const f = r.value;
          if (f.format === "jpeg") {
            nextJpeg[n.node_id ?? 0] = f.data;
            nextFrames[n.port] = URL.createObjectURL(
              new Blob([f.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" })
            );
          } else {
            nextErrors[n.port] = "frame is grayscale; solve needs JPEG (prefer_jpeg)";
          }
        } else {
          nextErrors[n.port] =
            r.reason instanceof Error ? r.reason.message : String(r.reason);
        }
      });
      jpegRef.current = nextJpeg;
      setFrames(nextFrames);
      setFrameErrors(nextErrors);
    } finally {
      // A rejected session (e.g. server 400 on invalid settings) used to
      // leave capturing=true forever, disabling the button until reload.
      setCapturing(false);
    }
  }

  async function loadSimulation() {
    // Load the Blender-rendered calibration scene so the solver and this view
    // can be exercised without the physical rig. The renders live in
    // test-output/blender-sim and are served from /sim by the dev server;
    // they feed the exact same solve path as real captures.
    setCapturing(true);
    setError("");
    setSolveError("");
    Object.values(framesRef.current).forEach((u) => URL.revokeObjectURL(u));
    setFrames({});
    setFrameErrors({});
    jpegRef.current = {};

    try {
      const nextFrames: Record<string, string> = {};
      let loaded = 0;
      for (let id = 0; id < 4; id += 1) {
        const response = await fetch(`/sim/cam${id}.jpg`);
        if (!response.ok) {
          throw new Error(
            `cam${id}.jpg not found. Render the scene first: ` +
              `blender -b -P tools/blender_sim.py -- --out test-output/blender-sim`,
          );
        }
        const blob = await response.blob();
        const bytes = new Uint8Array(await blob.arrayBuffer());
        jpegRef.current[id] = bytes;
        nextFrames[String(id)] = URL.createObjectURL(blob);
        loaded += 1;
      }
      framesRef.current = nextFrames;
      setFrames(nextFrames);
      setSimulated(true);
      // The simulated board is 8x6 inner corners at 30 mm; without this the
      // solve fails against the 9x7 default with a misleading "no checkerboard
      // found" error.
      setCols(8);
      setRows(6);
      setSquareMm(30);
      setCmdStatus(
        Object.fromEntries(
          Array.from({ length: loaded }, (_, i) => [
            String(i),
            "simulated view",
          ]),
        ),
      );
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setCapturing(false);
    }
  }

  async function solveExtrinsics() {
    const entries = Object.entries(jpegRef.current);
    if (entries.length < 2) {
      setSolveError("Capture synchronized frames from at least 2 cameras first.");
      return;
    }
    setSolving(true);
    setSolveError("");
    try {
      const frames = entries.map(([id, data]) => ({
        camera_id: Number(id),
        jpeg_base64: btoa(String.fromCharCode(...data)),
      }));
      const constellationPoints = target === "ir_constellation"
        ? constellation.trim().split(/\n+/).map((line) => {
            const values = line.split(",").map(Number);
            if (values.length !== 3 || values.some((value) => !Number.isFinite(value))) {
              throw new Error(`Invalid constellation point: ${line}`);
            }
            return values as [number, number, number];
          })
        : [];
      const result = await api.solveExtrinsics({
        target,
        cols,
        rows,
        square_size_mm: squareMm,
        constellation_points_mm: constellationPoints,
        frames,
      });
      setExtrinsics(
        result.extrinsics.map((e) => ({
          camera_id: e.camera_id,
          R: e.R,
          t: e.t,
          reproj_error: e.reproj_error,
        })),
      );
    } catch (error: unknown) {
      setSolveError(error instanceof Error ? error.message : String(error));
    } finally {
      setSolving(false);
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
                          Capture synchronized frames of a shared checkerboard
                          and press <strong>Solve Extrinsics</strong> to place
                          the cameras here.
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
              <Button
                className="mt-2 w-full"
                variant="outline"
                onClick={loadSimulation}
                disabled={capturing}
              >
                <FlaskConical className="mr-2 h-4 w-4" />
                Load Simulated Scene
              </Button>
              <p className="text-muted-foreground mt-2 text-xs">
                The simulated scene is four Blender-rendered views of a
                checkerboard with known camera poses. It runs the same solver as
                a real capture, so the calibration can be exercised and verified
                without the rig.
              </p>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Extrinsic Result</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              <label className="block text-xs text-muted-foreground">
                Calibration target
                <select value={target} onChange={(event) => setTarget(event.target.value as typeof target)} className="mt-1 w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground">
                  <option value="checkerboard_magenta">Checkerboard + magenta origin</option>
                  <option value="ir_constellation">Custom IR constellation</option>
                  <option value="checkerboard_ambiguous">Plain checkerboard (ambiguous)</option>
                </select>
              </label>
              {target === "ir_constellation" ? (
                <label className="block text-xs text-muted-foreground">
                  LED coordinates (X,Y,Z millimetres; one per line, 4–8 points)
                  <textarea value={constellation} onChange={(event) => setConstellation(event.target.value)} rows={6} className="mt-1 w-full rounded-md border border-border bg-background px-3 py-2 font-mono text-sm text-foreground" />
                </label>
              ) : <div className="grid grid-cols-3 gap-2">
                <label className="text-xs text-muted-foreground">
                  Cols
                  <Input
                    type="number"
                    min={3}
                    max={20}
                    value={cols}
                    onChange={(e) => setCols(Number(e.target.value))}
                    className="mt-1"
                  />
                </label>
                <label className="text-xs text-muted-foreground">
                  Rows
                  <Input
                    type="number"
                    min={3}
                    max={16}
                    value={rows}
                    onChange={(e) => setRows(Number(e.target.value))}
                    className="mt-1"
                  />
                </label>
                <label className="text-xs text-muted-foreground">
                  Square (mm)
                  <Input
                    type="number"
                    min={1}
                    max={500}
                    value={squareMm}
                    onChange={(e) => setSquareMm(Number(e.target.value))}
                    className="mt-1"
                  />
                </label>
              </div>}
              <Button
                className="w-full"
                onClick={solveExtrinsics}
                disabled={solving || capturing}
              >
                {solving ? (
                  <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />
                ) : (
                  <Boxes className="mr-2 h-4 w-4" />
                )}
                Solve Extrinsics
              </Button>
              {solveError && (
                <div className="rounded-md border border-red-600/30 bg-red-600/10 p-2 text-xs text-red-400">
                  {solveError}
                </div>
              )}
              {extrinsics.length > 0 && (
                <div className="space-y-1">
                  {extrinsics.map((e) => (
                    <div
                      key={e.camera_id}
                      className="flex items-center justify-between rounded-md border border-border px-2 py-1 text-xs"
                    >
                      <span className="font-mono">cam {e.camera_id}</span>
                      <span className="font-mono text-muted-foreground">
                        t=[{e.t.map((v) => v.toFixed(0)).join(", ")}] mm
                      </span>
                      <Badge
                        variant={e.reproj_error < 1 ? "secondary" : "outline"}
                        className="text-[10px]"
                      >
                        {e.reproj_error.toFixed(2)} px
                      </Badge>
                    </div>
                  ))}
                  <p className="text-[10px] text-muted-foreground">
                    Poses are in the board frame (world origin = checkerboard).
                  </p>
                </div>
              )}
              {extrinsics.length === 0 && !solveError && (
                <p className="text-xs text-muted-foreground">
                  Point every camera at the <strong>same static
                  checkerboard</strong>, capture synchronized frames, then solve.
                  Each camera needs the board fully in view. Poses are computed
                  in the board&apos;s frame.
                </p>
              )}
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
