"use client";

/* 3D overlay for the Arm page: the arm drawn from its reported joints (wide,
 * translucent blue) with the arm from the IR LEDs alone on top (thin green),
 * the LEDs where they were seen (colored by residual; a missing LED is a red
 * ring where the model expects it), the pen, the follow target and the
 * base-rim no-go zone. World mm in, Three.js metres out; z up like Tracking. */
import { useLayoutEffect, useMemo } from "react";
import { Canvas, useThree } from "@react-three/fiber";
import { Html, OrbitControls } from "@react-three/drei";
import * as THREE from "three";
import { Line } from "@/lib/fat-line";
import type { ArmStatus } from "@/lib/api";

type P = [number, number, number];
const m = (p: P) => new THREE.Vector3(p[0] / 1000, p[1] / 1000, p[2] / 1000);
/** Residual colour: green < 2 mm, amber < 5 mm, red beyond. */
export const residualColor = (mm: number | null | undefined) => mm == null ? "#64748b" : mm < 2 ? "#34d399" : mm < 5 ? "#fbbf24" : "#f87171";
const TABLE_Z = -138; // robot frame, mm (arm.rs TABLE_Z_MM)

function Label({ at, text, color, left = false, below = false }: { at: THREE.Vector3; text: string; color: string; left?: boolean; below?: boolean }) {
  return <Html position={at} style={{ pointerEvents: "none", transform: `translate(${left ? "calc(-100% - 8px)" : "8px"}, ${below ? "15%" : "-115%"})` }}>
    <span className="whitespace-nowrap rounded bg-black/75 px-1 font-mono text-xs font-semibold" style={{ color }}>{text}</span>
  </Html>;
}

/* Camera fit: bounding sphere of what matters (both skeletons, the no-go
 * ring, the target), distance from the canvas's NARROWER field of view, so a
 * portrait canvas frames as well as a landscape one. 3/4 view from the side
 * opposite the arm's reach, ~35 deg up. Runs when `fitKey` or the canvas size
 * changes; manual orbiting in between is left alone. */
function Fit({ points, up, reachDir, fitKey }: { points: THREE.Vector3[]; up: THREE.Vector3; reachDir: THREE.Vector3; fitKey: string }) {
  const { camera, size, controls } = useThree();
  useLayoutEffect(() => {
    const cam = camera as THREE.PerspectiveCamera;
    const sphere = new THREE.Box3().setFromPoints(points).getBoundingSphere(new THREE.Sphere());
    const across = up.clone().cross(reachDir).normalize();
    const dir = across.multiplyScalar(-0.85).addScaledVector(reachDir, 0.2).addScaledVector(up, 0.6).normalize();
    const vHalf = THREE.MathUtils.degToRad(cam.fov / 2);
    const hHalf = Math.atan(Math.tan(vHalf) * (size.width / size.height));
    const dist = (0.98 * sphere.radius) / Math.sin(Math.min(vHalf, hHalf));
    cam.up.copy(up);
    cam.position.copy(sphere.center).addScaledVector(dir, dist);
    cam.lookAt(sphere.center);
    cam.updateProjectionMatrix();
    const c = controls as unknown as { target: THREE.Vector3; update: () => void } | null;
    if (c) { c.target.copy(sphere.center); c.update(); }
  }, [fitKey, size.width, size.height, controls]); // eslint-disable-line react-hooks/exhaustive-deps
  return null;
}

export function ArmScene({ s }: { s: ArmStatus }) {
  const rep = s.skeleton_reported, ir = s.ir?.skeleton;
  // Re-aim only when the base moves or J1 swings > 40 deg, so the view
  // doesn't chase ordinary motion (and orbiting by hand isn't undone).
  const ws = s.config.workspace;
  const yawBucket = Math.round((s.pose?.joints[0] ?? 0) / 40);
  // Also re-fit when the arm's reach changes a lot (radial or height), so the pen never leaves the frame.
  const reachBucket = rep ? `${Math.round(Math.hypot(rep[4][0] - rep[0][0], rep[4][1] - rep[0][1]) / 60)},${Math.round((rep[4][2] - rep[0][2]) / 60)}` : "";
  const key = `${rep?.[0]?.map((v) => Math.round(v / 20)).join(",")}|${yawBucket}|${reachBucket}|${s.calibration?.rms_mm ?? 0}`;
  const frame = useMemo(() => {
    if (!rep) return null;
    const table = m(rep[0]), shoulder = m(rep[1]);
    return { table, up: shoulder.clone().sub(table).normalize() };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!rep || !frame) return <p className="grid h-full place-items-center p-6 text-center text-sm text-muted-foreground">No arm pose yet: connect an arm, and for IR the base LEDs B1-B3 must be in view.</p>;
  // No-go zone: rim radius at rim height around the J1 axis (table point -> shoulder = axis).
  const table = m(rep[0]);
  const side = new THREE.Vector3(1, 0, 0).cross(frame.up).lengthSq() > 0.1 ? new THREE.Vector3(1, 0, 0).cross(frame.up).normalize() : new THREE.Vector3(0, 1, 0);
  const side2 = frame.up.clone().cross(side);
  const rim = table.clone().addScaledVector(frame.up, (ws.no_go_z_mm - TABLE_Z) / 1000);
  const ring = Array.from({ length: 65 }, (_, i) => {
    const a = (i / 64) * Math.PI * 2, r = ws.no_go_r_mm / 1000;
    return rim.clone().addScaledVector(side, r * Math.cos(a)).addScaledVector(side2, r * Math.sin(a));
  });
  const spokes = [0, 1, 2, 3].flatMap((k) => [rim, ring[k * 16]]);
  const reach = m(rep[4]).sub(table).projectOnPlane(frame.up);
  const reachDir = reach.lengthSq() > 1e-4 ? reach.normalize() : side.clone();
  // LEDs too: the pen marker sticks out ~35 mm past the pen and its labels must stay in frame.
  const fitPoints = [...rep.map(m), ...(ir ?? []).map(m), ...s.leds.flatMap((l) => { const p = l.world ?? l.expected; return p ? [m(p)] : []; }), ...ring.filter((_, i) => i % 8 === 0), ...(s.target ? [m(s.target)] : [])];
  return <Canvas camera={{ fov: 40, near: 0.005, position: [1, -1, 1] }}>
    <Fit points={fitPoints} up={frame.up} reachDir={reachDir} fitKey={key} />
    <gridHelper args={[0.8, 16, "#334155", "#1e293b"]} position={table} rotation={[Math.PI / 2, 0, 0]} />
    <Line points={ring} color="#f87171" lineWidth={2} dashed dashSize={0.012} gapSize={0.008} />
    <Line points={spokes} segments color="#f87171" lineWidth={1} transparent opacity={0.35} />
    <Line points={[table, rim]} color="#f87171" lineWidth={1} transparent opacity={0.5} />

    {/* Reported: wide and translucent, so the thin IR arm on top reads even when they coincide. */}
    <Line points={rep.map(m)} color="#60a5fa" lineWidth={14} transparent opacity={0.4} />
    {rep.slice(1, 4).map((p, i) => <mesh key={i} position={m(p)}><sphereGeometry args={[0.012, 14, 14]} /><meshBasicMaterial color="#60a5fa" transparent opacity={0.4} /></mesh>)}
    {ir && <Line points={ir.map(m)} color="#86efac" lineWidth={3.5} />}
    {ir && ir.slice(1, 4).map((p, i) => <mesh key={i} position={m(p)}><sphereGeometry args={[0.0045, 12, 12]} /><meshBasicMaterial color="#4ade80" /></mesh>)}
    {s.leds.map((l) => l.world
      ? <group key={l.name}>
          <mesh position={m(l.world)}><boxGeometry args={[0.009, 0.009, 0.009]} /><meshBasicMaterial color={residualColor(l.err_mm)} /></mesh>
          <Label at={m(l.world)} text={l.name} color={residualColor(l.err_mm)} left={l.link === "tool" || l.name === "U1" || l.name === "F1"} below={l.name === "T2" || l.name === "T4"} />
        </group>
      : l.expected && <group key={l.name}>
          <mesh position={m(l.expected)}><torusGeometry args={[0.009, 0.0018, 8, 24]} /><meshBasicMaterial color="#ef4444" /></mesh>
          <Label at={m(l.expected)} text={`${l.name} missing`} color="#f87171" left={l.link === "tool" || l.name === "U1" || l.name === "F1"} below={l.name === "T2" || l.name === "T4"} />
        </group>)}
    {s.pen_ir && <mesh position={m(s.pen_ir)}><octahedronGeometry args={[0.011]} /><meshBasicMaterial color="#e879f9" wireframe /></mesh>}
    {s.target && <>
      <mesh position={m(s.target)}><sphereGeometry args={[0.01, 16, 16]} /><meshBasicMaterial color="#f472b6" /></mesh>
      {s.follow && <Line points={[m(s.target), m(s.follow.desired_world as P)]} color="#f472b6" lineWidth={1.5} dashed dashSize={0.01} gapSize={0.01} />}
    </>}
    <OrbitControls makeDefault />
  </Canvas>;
}
