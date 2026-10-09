"use client";

/* 3D view for the Arm page: the arm drawn from its reported joints, the tool
 * point by IR (end-effector body) next to the reported one, the dots the arm
 * could follow (click one to pick it), the held distance as a sphere around
 * the target, the move goal, and the base-rim no-go zone. World mm in (robot
 * frame before calibration), Three.js metres out; z up like Tracking. */
import { memo, useLayoutEffect, useMemo, useRef, type ReactNode } from "react";
import { Canvas, useFrame, useThree } from "@react-three/fiber";
import { Html, OrbitControls } from "@react-three/drei";
import * as THREE from "three";
import { Line } from "@/lib/fat-line";
import type { ArmStatus, V3 } from "@/lib/api";

const m = (p: V3) => new THREE.Vector3(p[0] / 1000, p[1] / 1000, p[2] / 1000);
/** Error colour: green < 2 mm, amber < 5 mm, red beyond. */
export const residualColor = (mm: number | null | undefined) => mm == null ? "#64748b" : mm < 2 ? "#34d399" : mm < 5 ? "#fbbf24" : "#f87171";
const TABLE_Z = -138; // robot frame, mm (arm.rs TABLE_Z_MM)

/* Status arrives at 20 Hz; ease what moves toward it (25 ms time constant)
 * so the tool glides instead of stepping. The canvas only draws on demand:
 * each step asks for the next frame until the glide has landed (a 60 fps
 * render loop with nothing moving cost 60% of a core). */
function Eased({ at, children }: { at: THREE.Vector3; children: ReactNode }) {
  const ref = useRef<THREE.Group>(null);
  const target = useRef(at);
  target.current = at;
  const invalidate = useThree((s) => s.invalidate);
  useLayoutEffect(() => { ref.current?.position.copy(at); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useLayoutEffect(() => { invalidate(); }, [at.x, at.y, at.z, invalidate]);
  useFrame((_, dt) => {
    const g = ref.current;
    if (!g) return;
    g.position.lerp(target.current, 1 - Math.exp(-Math.min(dt, 0.1) / 0.025));
    if (g.position.distanceToSquared(target.current) > 1e-10) invalidate();
  });
  return <group ref={ref}>{children}</group>;
}

function Label({ at, text, color, left = false }: { at: THREE.Vector3; text: string; color: string; left?: boolean }) {
  return <Html position={at} style={{ pointerEvents: "none", transform: `translate(${left ? "calc(-100% - 8px)" : "8px"}, -115%)` }}>
    <span className="whitespace-nowrap rounded bg-black/75 px-1 font-mono text-xs font-semibold" style={{ color }}>{text}</span>
  </Html>;
}

/* Camera fit: bounding sphere of the arm's whole reach (not of where it is
 * now), distance from the canvas's NARROWER field of view, 3/4 view from
 * the robot's front-right. Runs only when the robot frame or the canvas
 * size changes: the arm moving, dots coming and going, follow starting
 * never move the camera; orbiting in between is left alone. */
function Fit({ points, up, x, fitKey }: { points: THREE.Vector3[]; up: THREE.Vector3; x: THREE.Vector3; fitKey: string }) {
  const { camera, size, controls } = useThree();
  useLayoutEffect(() => {
    const cam = camera as THREE.PerspectiveCamera;
    const sphere = new THREE.Box3().setFromPoints(points).getBoundingSphere(new THREE.Sphere());
    const y = up.clone().cross(x);
    const dir = x.clone().multiplyScalar(0.75).addScaledVector(y, -0.65).addScaledVector(up, 0.6).normalize();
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

/* Table, axes, J1 swing, base rim: only the robot frame and the workspace
 * move them, so they're memoised off the 20 Hz status (each re-render
 * re-uploaded every Line and re-laid out every label). */
type Frame = { x: THREE.Vector3; y: THREE.Vector3; up: THREE.Vector3; origin: THREE.Vector3 };
const Base = memo(function Base({ frame, ws }: { frame: Frame; ws: ArmStatus["config"]["workspace"]; fkey: string }) {
  const { x, y, up, origin } = frame;
  const table = origin.clone().addScaledVector(up, TABLE_Z / 1000);
  const at = (h: number, fx: number, fy: number) => table.clone().addScaledVector(up, h).addScaledVector(x, fx).addScaledVector(y, fy);
  const rimH = (ws.no_go_z_mm - TABLE_Z) / 1000;
  const ring = Array.from({ length: 65 }, (_, i) => { const a = (i / 64) * Math.PI * 2, rr = ws.no_go_r_mm / 1000; return at(rimH, rr * Math.cos(a), rr * Math.sin(a)); });
  const [j1lo, j1hi] = ws.joint_limits?.[0] ?? [-90, 90];
  const swing = Array.from({ length: 49 }, (_, i) => { const a = THREE.MathUtils.degToRad(j1lo + ((j1hi - j1lo) * i) / 48); return at(0, 0.34 * Math.cos(a), 0.34 * Math.sin(a)); });
  const flat = new THREE.Quaternion().setFromUnitVectors(new THREE.Vector3(0, 1, 0), up);
  return <>
    <gridHelper args={[0.8, 16, "#334155", "#1e293b"]} position={table} quaternion={flat} />
    {/* Base orientation: robot +x (J1 = 0) and +y on the table, the J1 swing, the base. */}
    <Line points={[table, at(0, 0.16, 0)]} color="#fb923c" lineWidth={3} />
    <Line points={[table, at(0, 0, 0.16)]} color="#4ade80" lineWidth={3} />
    <Label at={at(0, 0.16, 0)} text="+x · J1 0°" color="#fdba74" />
    <Label at={at(0, 0, 0.16)} text="+y" color="#86efac" left />
    <Line points={swing} color="#94a3b8" lineWidth={1.5} dashed dashSize={0.012} gapSize={0.008} transparent opacity={0.6} />
    <Label at={swing[0]} text={`J1 ${j1lo}°`} color="#94a3b8" />
    <Label at={swing[48]} text={`J1 ${j1hi}°`} color="#94a3b8" left />
    <mesh position={at(0.01, 0, 0)} quaternion={flat}><cylinderGeometry args={[0.07, 0.07, 0.02, 32]} /><meshBasicMaterial color="#475569" transparent opacity={0.6} /></mesh>
    <Line points={ring} color="#f87171" lineWidth={2} dashed dashSize={0.012} gapSize={0.008} />
    <Line points={[table, at(rimH, 0, 0)]} color="#f87171" lineWidth={1} transparent opacity={0.5} />
  </>;
}, (a, b) => a.fkey === b.fkey && a.frame === b.frame);

export function ArmScene({ s, pick, onPick }: { s: ArmStatus; pick: number | null; onPick: (id: number) => void }) {
  const sk = s.skeleton;
  const cal = s.calibration;
  const ws = s.config.workspace;
  // The robot frame in the drawing frame: calibration's rotation, or the robot frame itself before one.
  const r = cal?.r;
  const key = r ? `${r.flat().map((v) => v.toFixed(3))}|${cal!.t.map((v) => Math.round(v))}` : "robot";
  const frame = useMemo(() => ({
    x: r ? new THREE.Vector3(r[0][0], r[1][0], r[2][0]) : new THREE.Vector3(1, 0, 0),
    y: r ? new THREE.Vector3(r[0][1], r[1][1], r[2][1]) : new THREE.Vector3(0, 1, 0),
    up: r ? new THREE.Vector3(r[0][2], r[1][2], r[2][2]) : new THREE.Vector3(0, 0, 1),
    origin: m(cal ? (cal.t as V3) : [0, 0, 0]), // J2 pivot on the J1 axis
  }), [key]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!sk) return <p className="grid h-full place-items-center p-6 text-center text-sm text-muted-foreground">No arm yet: connect the Dobot or the simulator.</p>;
  const { x, y, up, origin } = frame;
  const table = origin.clone().addScaledVector(up, TABLE_Z / 1000);
  const at = (h: number, fx: number, fy: number) => table.clone().addScaledVector(up, h).addScaledVector(x, fx).addScaledVector(y, fy);
  // J1 swing on the table: front half-circle from -90 to +90 at full reach.
  const [j1lo, j1hi] = ws.joint_limits?.[0] ?? [-90, 90];
  const swing = Array.from({ length: 49 }, (_, i) => { const a = THREE.MathUtils.degToRad(j1lo + ((j1hi - j1lo) * i) / 48); return at(0, 0.34 * Math.cos(a), 0.34 * Math.sin(a)); });
  const tool = m(sk[4]);
  const target = s.target ? m(s.target) : null;
  const shown = cal ? s.candidates : [];
  // Everything the arm can reach (the J1 swing at full reach, up to the envelope's top) plus the base: fixed per frame.
  const fitPoints = [table, ...swing.filter((_, i) => i % 6 === 0), origin.clone().addScaledVector(up, 0.17)];
  return <Canvas frameloop="demand" camera={{ fov: 40, near: 0.005, position: [1, -1, 1] }}>
    <Fit points={fitPoints} up={up} x={x} fitKey={key} />
    <Base frame={frame} ws={ws} fkey={`${key}|${JSON.stringify(ws)}`} />

    <Line points={sk.map(m)} color="#60a5fa" lineWidth={8} transparent opacity={0.55} />
    {sk.slice(1, 4).map((p, i) => <mesh key={i} position={m(p)}><sphereGeometry args={[0.01, 14, 14]} /><meshBasicMaterial color="#60a5fa" /></mesh>)}
    <Eased at={tool}><mesh><sphereGeometry args={[0.008, 14, 14]} /><meshBasicMaterial color="#60a5fa" /></mesh></Eased>
    {s.ee_ir && <Eased at={m(s.ee_ir)}><mesh><octahedronGeometry args={[0.012]} /><meshBasicMaterial color={residualColor(s.ee_error_mm)} wireframe /></mesh></Eased>}
    {s.goal_view && <>
      <mesh position={m(s.goal_view)}><torusGeometry args={[0.012, 0.002, 8, 24]} /><meshBasicMaterial color="#facc15" /></mesh>
      <Line points={[tool, m(s.goal_view)]} color="#facc15" lineWidth={1.5} dashed dashSize={0.008} gapSize={0.006} />
    </>}

    {shown.map((c) => {
      const p = m(c.position), chosen = c.id === (s.target_id ?? pick);
      return <group key={c.id}>
        <mesh position={p} onClick={(e) => { e.stopPropagation(); onPick(c.id); }}
          onPointerOver={() => (document.body.style.cursor = "pointer")} onPointerOut={() => (document.body.style.cursor = "")}>
          <sphereGeometry args={[chosen ? 0.011 : 0.008, 16, 16]} /><meshBasicMaterial color={chosen ? "#f472b6" : "#cbd5e1"} />
        </mesh>
        <Label at={p} text={`#${c.id}`} color={chosen ? "#f9a8d4" : "#cbd5e1"} />
      </group>;
    })}
    {target && s.follow && <>
      {/* The held distance: the tool should sit on this sphere. */}
      <mesh position={target}><sphereGeometry args={[s.config.follow.distance_mm / 1000, 24, 16]} /><meshBasicMaterial color="#f472b6" wireframe transparent opacity={0.12} /></mesh>
      <Line points={[target, m(s.follow.desired_world)]} color="#f472b6" lineWidth={1.5} dashed dashSize={0.01} gapSize={0.01} />
      <mesh position={m(s.follow.desired_world)}><sphereGeometry args={[0.005, 12, 12]} /><meshBasicMaterial color="#f472b6" /></mesh>
    </>}
    <OrbitControls makeDefault />
  </Canvas>;
}
