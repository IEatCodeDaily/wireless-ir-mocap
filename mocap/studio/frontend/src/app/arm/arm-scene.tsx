"use client";

/* 3D view for the Arm page: the arm drawn from its reported joints, the tool
 * point by IR (end-effector body) next to the reported one, the dots the arm
 * could follow (click one to pick it), the held distance as a sphere around
 * the target, the move goal, and the base-rim no-go zone. World mm in (robot
 * frame before calibration), Three.js metres out; z up like Tracking. */
import { useLayoutEffect, useMemo, useRef, type ReactNode } from "react";
import { Canvas, useFrame, useThree } from "@react-three/fiber";
import { Html, OrbitControls } from "@react-three/drei";
import * as THREE from "three";
import { Line } from "@/lib/fat-line";
import type { ArmStatus, V3 } from "@/lib/api";

const m = (p: V3) => new THREE.Vector3(p[0] / 1000, p[1] / 1000, p[2] / 1000);
/** Error colour: green < 2 mm, amber < 5 mm, red beyond. */
export const residualColor = (mm: number | null | undefined) => mm == null ? "#64748b" : mm < 2 ? "#34d399" : mm < 5 ? "#fbbf24" : "#f87171";
const TABLE_Z = -138; // robot frame, mm (arm.rs TABLE_Z_MM)

/* Status arrives at 20 Hz; ease what moves toward it every drawn frame
 * (25 ms time constant) so the tool glides instead of stepping. */
function Eased({ at, children }: { at: THREE.Vector3; children: ReactNode }) {
  const ref = useRef<THREE.Group>(null);
  const target = useRef(at);
  target.current = at;
  useLayoutEffect(() => { ref.current?.position.copy(at); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useFrame((_, dt) => { ref.current?.position.lerp(target.current, 1 - Math.exp(-dt / 0.025)); });
  return <group ref={ref}>{children}</group>;
}

function Label({ at, text, color, left = false }: { at: THREE.Vector3; text: string; color: string; left?: boolean }) {
  return <Html position={at} style={{ pointerEvents: "none", transform: `translate(${left ? "calc(-100% - 8px)" : "8px"}, -115%)` }}>
    <span className="whitespace-nowrap rounded bg-black/75 px-1 font-mono text-xs font-semibold" style={{ color }}>{text}</span>
  </Html>;
}

/* Camera fit: bounding sphere of what matters, distance from the canvas's
 * NARROWER field of view. 3/4 view from the side opposite the arm's reach.
 * Runs when `fitKey` or the canvas size changes; manual orbiting in between
 * is left alone. */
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

export function ArmScene({ s, pick, onPick }: { s: ArmStatus; pick: number | null; onPick: (id: number) => void }) {
  const sk = s.skeleton;
  const cal = s.calibration;
  const ws = s.config.workspace;
  const yawBucket = Math.round((s.pose?.joints[0] ?? 0) / 40);
  const key = `${sk?.[0]?.map((v) => Math.round(v / 20)).join(",")}|${yawBucket}|${cal?.rms_mm ?? 0}|${s.candidates.length > 0}|${!!s.follow}`;
  const frame = useMemo(() => {
    if (!sk) return null;
    const table = m(sk[0]), shoulder = m(sk[1]);
    return { table, up: shoulder.clone().sub(table).normalize() };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!sk || !frame) return <p className="grid h-full place-items-center p-6 text-center text-sm text-muted-foreground">No arm yet: connect the Dobot or the simulator.</p>;
  const table = m(sk[0]);
  // Robot "x" direction in the drawing frame: J1 = 0 points along it.
  const side = new THREE.Vector3(1, 0, 0).cross(frame.up).lengthSq() > 0.1 ? new THREE.Vector3(1, 0, 0).cross(frame.up).normalize() : new THREE.Vector3(0, 1, 0);
  const side2 = frame.up.clone().cross(side);
  const rim = table.clone().addScaledVector(frame.up, (ws.no_go_z_mm - TABLE_Z) / 1000);
  const ring = Array.from({ length: 65 }, (_, i) => {
    const a = (i / 64) * Math.PI * 2, r = ws.no_go_r_mm / 1000;
    return rim.clone().addScaledVector(side, r * Math.cos(a)).addScaledVector(side2, r * Math.sin(a));
  });
  const reach = m(sk[4]).sub(table).projectOnPlane(frame.up);
  const reachDir = reach.lengthSq() > 1e-4 ? reach.normalize() : side.clone();
  const tool = m(sk[4]);
  const target = s.target ? m(s.target) : null;
  const shown = cal ? s.candidates : [];
  // Fit includes the held-distance shell, so the whole sphere stays in frame while following.
  const shell = target && s.follow ? [-1, 1].flatMap((k) => [0, 1, 2].map((a) => { const v = target.clone(); v.setComponent(a, v.getComponent(a) + k * s.config.follow.distance_mm / 1000); return v; })) : [];
  const fitPoints = [...sk.map(m), ...ring.filter((_, i) => i % 8 === 0), ...shown.map((c) => m(c.position)), ...shell];
  return <Canvas camera={{ fov: 40, near: 0.005, position: [1, -1, 1] }}>
    <Fit points={fitPoints} up={frame.up} reachDir={reachDir} fitKey={key} />
    <gridHelper args={[0.8, 16, "#334155", "#1e293b"]} position={table} rotation={[Math.PI / 2, 0, 0]} />
    <Line points={ring} color="#f87171" lineWidth={2} dashed dashSize={0.012} gapSize={0.008} />
    <Line points={[table, rim]} color="#f87171" lineWidth={1} transparent opacity={0.5} />

    <Line points={sk.map(m)} color="#60a5fa" lineWidth={8} transparent opacity={0.55} />
    {sk.slice(1, 4).map((p, i) => <mesh key={i} position={m(p)}><sphereGeometry args={[0.01, 14, 14]} /><meshBasicMaterial color="#60a5fa" /></mesh>)}
    <Eased at={tool}><mesh><sphereGeometry args={[0.008, 14, 14]} /><meshBasicMaterial color="#60a5fa" /></mesh>
      <Label at={new THREE.Vector3()} text="tool" color="#93c5fd" left /></Eased>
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
