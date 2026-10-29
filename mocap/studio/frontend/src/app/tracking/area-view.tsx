"use client";

/* Tracking 3D view: pinhole frustums from saved K + [R|t], live centroid rays,
 * and tracks. Three.js works in metres; the calibration is in millimetres. */
import { memo, useEffect, useLayoutEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";
import { Canvas, useFrame, useThree } from "@react-three/fiber";
import { Html, OrbitControls } from "@react-three/drei";
import { Line } from "@/lib/fat-line";
import * as THREE from "three";
import type { SavedCalibration } from "@/lib/api";
import { STUDIO_EVENT, type Detection, type StudioEvent } from "@/lib/store";
import { backproject, cameraCenter, scaleK, throughCamera, type Mat3, type Vec3 } from "@/lib/pinhole";
import { goodBox, RAMP, sigmaRgb, sigmaT, type VolumeSlice, type VolumeVoxel } from "@/lib/volume";
import { effectiveIntrinsic } from "@/components/calibration/records";
import { trackColor, TRACE_MS, type BodyPose, type Track } from "./tracks";

type Extrinsic = NonNullable<SavedCalibration["extrinsics"]>["extrinsics"][number];
export type RigCamera = { id: number; R: Mat3; t: number[]; center: Vec3; K: Mat3 | null; width: number; height: number };

const m = (v: Vec3) => new THREE.Vector3(v[0] / 1000, v[1] / 1000, v[2] / 1000);
const FRUSTUM_MM = 250; // display depth of the image-plane rectangle
const RAY_MM = 1500; // past the board from ~1 m; long enough to show crossings
const RAY_FADE_MS = 1000;

export function rigCameras(extrinsics: Extrinsic[], calibration: SavedCalibration | undefined, resolution: string): RigCamera[] {
  return extrinsics.map((ext) => {
    const intr = effectiveIntrinsic(calibration, ext.camera_id, resolution);
    return { id: ext.camera_id, R: ext.R, t: ext.t, center: cameraCenter(ext.R, ext.t), K: intr?.K ?? null, width: intr?.width ?? 640, height: intr?.height ?? 480 };
  });
}

function CameraFrustum({ cam, self }: { cam: RigCamera; self: boolean }) {
  const c = m(cam.center);
  // Corner pixels back-projected through K⁻¹ at the display depth; no K -> just the centre.
  const corners = cam.K ? ([[0, 0], [cam.width, 0], [cam.width, cam.height], [0, cam.height]] as const).map(([u, v]) => m(backproject(cam.K!, cam.R, cam.t, u, v, FRUSTUM_MM))) : [];
  // Image "up" (v = 0 edge) is marked so a flipped mount is visible at a glance.
  return <group>
    {corners.length > 0 && <>
      <Line points={[...corners, corners[0]]} color="#22d3ee" lineWidth={1.5} />
      <Line points={corners.flatMap((corner) => [c, corner])} segments color="#22d3ee" lineWidth={1} transparent opacity={0.6} />
      <Line points={[corners[0], corners[1]]} color="#f8fafc" lineWidth={2.5} />
    </>}
    <mesh position={c}><sphereGeometry args={[0.008, 10, 10]} /><meshBasicMaterial color="#22d3ee" /></mesh>
    {!self && <Html position={c} style={{ pointerEvents: "none", transform: "translate(-50%, -140%)" }}><span className="whitespace-nowrap rounded bg-black/70 px-1 text-xs text-white">Cam {cam.id}</span></Html>}
  </group>;
}

function Rays({ cams, detections, now }: { cams: RigCamera[]; detections: Detection[]; now: number }) {
  return <>{detections.flatMap((det) => {
    const cam = cams.find((c) => c.id === det.node_id);
    const age = now - det.received_ms;
    if (!cam?.K || age > RAY_FADE_MS || !det.width) return [];
    const K = scaleK(cam.K, det.width / cam.width);
    return det.markers.map(({ x, y }, i) => <Line key={`${det.node_id}:${i}`} points={[m(cam.center), m(backproject(K, cam.R, cam.t, x, y, RAY_MM))]}
      color="#fde047" lineWidth={1} transparent opacity={0.8 * (1 - age / RAY_FADE_MS)} />);
  })}</>;
}

/* Capture volume: a faint full-step hull (shape + depth, never hides tracks) plus
 * one opaque-ish horizontal slice heatmap that carries the accuracy reading.
 * Colour = worst-axis σ on the shared viridis ramp (sigmaRgb); 2-camera cells
 * are drawn at half strength so 3+ coverage stands out. */
function VolumeCloud({ voxels, step }: { voxels: VolumeVoxel[]; step: number }) {
  const ref = useRef<THREE.InstancedMesh>(null);
  useLayoutEffect(() => {
    const mesh = ref.current;
    if (!mesh) return;
    const matrix = new THREE.Matrix4(), color = new THREE.Color();
    voxels.forEach((v, i) => {
      mesh.setMatrixAt(i, matrix.makeTranslation(v.x / 1000, v.y / 1000, v.z / 1000));
      mesh.setColorAt(i, color.setRGB(...sigmaRgb(v.sigma_mm), THREE.SRGBColorSpace).multiplyScalar(v.cams >= 3 ? 1 : 0.5));
    });
    mesh.instanceMatrix.needsUpdate = true;
    if (mesh.instanceColor) mesh.instanceColor.needsUpdate = true;
  }, [voxels]);
  const size = step / 1000; // cells touch: reads as a solid, not stripes of dots
  // key: InstancedMesh capacity is fixed at construction, so a new count needs a new mesh.
  return <instancedMesh key={voxels.length} ref={ref} args={[undefined, undefined, voxels.length]} frustumCulled={false} renderOrder={1}>
    <boxGeometry args={[size, size, size]} />
    <meshBasicMaterial transparent opacity={0.1} depthWrite={false} />
  </instancedMesh>;
}

function VolumeSliceMesh({ slice }: { slice: VolumeSlice }) {
  const texture = useMemo(() => {
    const data = new Uint8Array(slice.nx * slice.ny * 4);
    slice.sigma.forEach((sigma, i) => {
      if (!Number.isFinite(sigma)) return; // alpha 0: outside the ≥2-camera volume
      const rgb = sigmaRgb(sigma);
      for (let k = 0; k < 3; k++) data[i * 4 + k] = Math.round(rgb[k] * 255);
      data[i * 4 + 3] = slice.cams[i] >= 3 ? 230 : 110;
    });
    // Row 0 = lowest y = PlaneGeometry's v = 0 edge, so no flip is needed.
    const tex = new THREE.DataTexture(data, slice.nx, slice.ny);
    tex.magFilter = THREE.NearestFilter;
    tex.colorSpace = THREE.SRGBColorSpace;
    tex.needsUpdate = true;
    return tex;
  }, [slice]);
  // Same cells, flat grey: the slice's footprint on the floor.
  const shadow = useMemo(() => {
    const data = new Uint8Array(slice.nx * slice.ny * 4);
    slice.sigma.forEach((sigma, i) => { if (Number.isFinite(sigma)) data.set([148, 163, 184, slice.cams[i] >= 3 ? 255 : 110], i * 4); });
    const tex = new THREE.DataTexture(data, slice.nx, slice.ny);
    tex.magFilter = THREE.NearestFilter;
    tex.needsUpdate = true;
    return tex;
  }, [slice]);
  useEffect(() => () => { texture.dispose(); shadow.dispose(); }, [texture, shadow]);
  const w = slice.nx * slice.step, h = slice.ny * slice.step;
  const { x0, y0, z } = slice;
  // Outline of the COVERED cells (not the whole grid): the height cue that stops
  // the slice reading as paint on the floor, and the anchor for the z label.
  let [ix0, iy0, ix1, iy1] = [slice.nx, slice.ny, -1, -1];
  slice.sigma.forEach((sigma, i) => {
    if (!Number.isFinite(sigma)) return;
    const ix = i % slice.nx, iy = Math.floor(i / slice.nx);
    ix0 = Math.min(ix0, ix); iy0 = Math.min(iy0, iy); ix1 = Math.max(ix1, ix); iy1 = Math.max(iy1, iy);
  });
  const [ax, ay, bx, by] = ix1 < 0 ? [x0, y0, x0 + w, y0 + h]
    : [x0 + ix0 * slice.step, y0 + iy0 * slice.step, x0 + (ix1 + 1) * slice.step, y0 + (iy1 + 1) * slice.step];
  const rim = [[ax, ay], [bx, ay], [bx, by], [ax, by], [ax, ay]].map(([x, y]) => m([x, y, z]));
  const plane = (height: number, map: THREE.Texture, opacity: number, order: number) =>
    <mesh position={m([x0 + w / 2, y0 + h / 2, height])} renderOrder={order}>
      <planeGeometry args={[w / 1000, h / 1000]} />
      <meshBasicMaterial map={map} transparent opacity={opacity} side={THREE.DoubleSide} depthWrite={false} />
    </mesh>;
  return <group>
    {z > 1 && plane(1, shadow, 0.5, 1) /* floor footprint + drop lines: where the slice is in height */}
    {z > 1 && <Line points={rim.slice(0, 4).flatMap((p) => [p, p.clone().setZ(0.001)])} segments color="#94a3b8" lineWidth={1} transparent opacity={0.5} dashed dashSize={0.02} gapSize={0.015} />}
    {plane(z, texture, 1, 2)}
    <Line points={rim} color="#94a3b8" lineWidth={1} transparent opacity={0.5} />
    <Html position={rim[1]} style={{ pointerEvents: "none", transform: "translate(6px, -50%)" }}>
      <span className="whitespace-nowrap rounded bg-black/70 px-1 font-mono text-[11px] text-slate-200">z {Math.round(z)} mm</span>
    </Html>
  </group>;
}

/* "Tracking is good here": a plain box around the 3+-camera, <=1 mm region,
 * with its size in metres. Simpler to read than the voxel cloud. */
function GoodBox({ voxels, step }: { voxels: VolumeVoxel[]; step: number }) {
  const box = useMemo(() => goodBox(voxels, step), [voxels, step]);
  if (!box) return null;
  const [x0, y0, z0] = box.min, [x1, y1, z1] = box.max;
  const c = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
  const ring = (z: number) => c.map(([x, y]) => m([x, y, z]));
  const size = [x1 - x0, y1 - y0, z1 - z0].map((v) => (v / 1000).toFixed(1)).join(" × ");
  return <group>
    <Line points={ring(z0)} color="#4ade80" lineWidth={2} />
    <Line points={ring(z1)} color="#4ade80" lineWidth={2} />
    <Line points={c.slice(0, 4).flatMap(([x, y]) => [m([x, y, z0]), m([x, y, z1])])} segments color="#4ade80" lineWidth={2} />
    <Html position={m([x1, y0, z1])} style={{ pointerEvents: "none", transform: "translate(6px, -100%)" }}>
      <span className="whitespace-nowrap rounded bg-black/70 px-1 font-mono text-[11px] text-emerald-300">good tracking · {size} m</span>
    </Html>
  </group>;
}

/* σ legend: same ramp, same log mapping as the scene (ticks placed by sigmaT).
 * children = the slice-height control + summary, owned by the page. */
export function VolumeLegend({ children }: { children?: ReactNode }) {
  return <div className="absolute bottom-2 left-2 w-72 space-y-1.5 rounded-lg bg-black/60 px-2.5 py-2 text-[11px] text-white" aria-label="Capture volume legend">
    <p className="text-white/80">Expected 1σ error (worst axis) at 0.3 px, mm</p>
    <div>
      <div className="h-2.5 rounded-sm" style={{ background: `linear-gradient(to right, ${[...RAMP].reverse().join(", ")})` }} />
      <div className="relative mt-0.5 h-3.5 tabular-nums text-white/70">
        {[0.1, 0.3, 1, 3, 5].map((mm) => <span key={mm} className="absolute -translate-x-1/2 first:translate-x-0 last:-translate-x-full" style={{ left: `${sigmaT(mm) * 100}%` }}>{mm}</span>)}
      </div>
    </div>
    <p className="text-white/60">Log scale, clamped · faded = 2 cams, solid = 3+</p>
    {children}
  </div>;
}

/* `minimal`: object focus - a marker is just a small dot (no trail, label or
 * velocity), so the body pose reads without the point cloud in the way. */
/* Poses arrive ~35/s with uneven WiFi spacing and each lands on whichever
 * animation frame comes next, so a glyph moved 0, 1 or 2 steps per frame:
 * choppy. Ease the drawn transform toward the newest pose every frame
 * instead (time constant EASE_S, about one update period of lag); jumps
 * beyond SNAP_M are taken at once so a re-acquired marker never sweeps. */
const EASE_S = 0.025, SNAP_M = 0.15;
/* The canvas draws on demand (frameloop="demand"): a new pose asks for a
 * frame, and each eased step asks for the next until it has landed.
 * `live` (optional) is read every frame and wins over the React prop: React
 * only re-renders at UI_FLUSH_MS (20 Hz), while poses arrive at the camera
 * rate, so easing toward the prop alone made motion look 20 Hz. */
export function useEased(ref: RefObject<THREE.Object3D | null>, position: THREE.Vector3, quaternion?: THREE.Quaternion, live?: () => { position: THREE.Vector3; quaternion?: THREE.Quaternion } | undefined) {
  const target = useRef({ position, quaternion });
  target.current = { position, quaternion };
  const invalidate = useThree((s) => s.invalidate);
  useLayoutEffect(() => { ref.current?.position.copy(position); if (quaternion) ref.current?.quaternion.copy(quaternion); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useLayoutEffect(() => { invalidate(); });
  useFrame((_, dt) => {
    const o = ref.current, t = live?.() ?? target.current;
    if (!o) return;
    const k = o.position.distanceTo(t.position) > SNAP_M ? 1 : 1 - Math.exp(-Math.min(dt, 0.1) / EASE_S);
    o.position.lerp(t.position, k);
    if (t.quaternion) o.quaternion.slerp(t.quaternion, k);
    if (o.position.distanceToSquared(t.position) > 1e-10 || (t.quaternion && o.quaternion.angleTo(t.quaternion) > 1e-4)) invalidate();
  });
}

/* Newest pose per track id / body name, written on EVERY pose3d event (no React),
 * read per drawn frame by the glyphs. Cleared when a full set drops an entry. */
const livePose = { tracks: new Map<number, THREE.Vector3>(), bodies: new Map<string, { position: THREE.Vector3; quaternion: THREE.Quaternion }>() };

function LivePoses() {
  const invalidate = useThree((s) => s.invalidate);
  useEffect(() => {
    const listener = (raw: Event) => {
      const event = (raw as CustomEvent<StudioEvent<unknown>>).detail;
      if (event.event !== "pose3d") return;
      const payload = event.payload as { tracks?: unknown[]; bodies?: unknown[] };
      const items = (payload?.tracks ?? [payload]) as { id?: unknown; track_id?: unknown; position?: unknown }[];
      if (Array.isArray(payload?.tracks)) livePose.tracks.clear();
      for (const t of items) {
        const id = Number(t?.id ?? t?.track_id), p = t?.position;
        if (Number.isInteger(id) && Array.isArray(p) && p.length >= 3 && p.slice(0, 3).every(Number.isFinite)) livePose.tracks.set(id, m(p as Vec3));
      }
      if (Array.isArray(payload?.bodies)) {
        livePose.bodies.clear();
        for (const b of payload.bodies as { name?: unknown; position?: unknown; rotation?: unknown }[]) {
          const p = b?.position, q = b?.rotation;
          if (typeof b?.name === "string" && Array.isArray(p) && p.length >= 3 && Array.isArray(q) && q.length === 4)
            livePose.bodies.set(b.name, { position: m(p as Vec3), quaternion: new THREE.Quaternion(q[0], q[1], q[2], q[3]) });
        }
      }
      invalidate();
    };
    window.addEventListener(STUDIO_EVENT, listener);
    return () => window.removeEventListener(STUDIO_EVENT, listener);
  }, [invalidate]);
  return null;
}

function TrackGlyph({ track, highlighted, showVelocity, minimal }: { track: Track; highlighted: boolean; showVelocity: boolean; minimal: boolean }) {
  const color = new THREE.Color(trackColor(track.id));
  const p = m(track.position);
  const dot = useRef<THREE.Group>(null);
  useEased(dot, p, undefined, () => { const live = livePose.tracks.get(track.id); return live && { position: live }; });
  const dim = track.state === "tentative";
  const tail = color.clone().multiplyScalar(0.2); // oldest trail point: fades toward the dark background
  const trail = track.trail.map(({ p }) => m(p));
  const small = minimal && !highlighted;
  return <group>
    {!small && trail.length > 1 && <Line points={trail} lineWidth={highlighted ? 4 : 3} dashed={track.state === "coasting"} dashSize={0.01} gapSize={0.008}
      vertexColors={trail.map((_, i) => tail.clone().lerp(color, (i + 1) / trail.length).toArray() as [number, number, number])} transparent opacity={dim ? 0.4 : 1} />}
    {!small && showVelocity && track.velocity && <Line points={[p, m(track.position.map((v, i) => v + track.velocity![i] * 0.25) as Vec3)]} color={color} lineWidth={2} />}
    <group ref={dot}>
      {small
        ? <mesh><sphereGeometry args={[0.006, 8, 8]} /><meshBasicMaterial color={color} transparent opacity={dim ? 0.3 : 0.7} /></mesh>
        : <>
          <mesh>
            <sphereGeometry args={[highlighted ? 0.03 : 0.02, 16, 16]} />
            <meshStandardMaterial color={color} wireframe={track.state === "coasting"} transparent opacity={dim ? 0.4 : 1} emissive={highlighted ? color : undefined} emissiveIntensity={0.6} />
          </mesh>
          <Html style={{ pointerEvents: "none", transform: "translate(8px, -50%)" }}>
            <span className={`whitespace-nowrap rounded bg-black/70 px-1 font-mono text-[11px] ${highlighted ? "ring-1 ring-white" : ""}`} style={{ color: trackColor(track.id), opacity: dim ? 0.6 : 1 }}>#{track.id}</span>
          </Html>
        </>}
    </group>
  </group>;
}

/* Rigid body: axis triad (X red, Y green, Z blue) at its pose, marker
 * outline through its points, name label. world = R * body + t. The shape is
 * drawn once in the body frame and only the eased transform moves per frame.
 * `focus`: bigger triad, origin dot and a heading arrow along body +X. */
function BodyGlyph({ body, focus }: { body: BodyPose; focus: boolean }) {
  const [x, y, z, w] = body.rotation;
  const ref = useRef<THREE.Group>(null);
  useEased(ref, m(body.position), new THREE.Quaternion(x, y, z, w), () => livePose.bodies.get(body.name));
  return <group ref={ref}><BodyShape points={body.points_mm} name={body.name} focus={focus} /></group>;
}

/* Where the object has been over the last TRACE_MS: its origin's path, fading with age. */
function BodyTrace({ body, now }: { body: BodyPose; now: number }) {
  const points = (body.trace ?? []).filter((point) => now - point.ms <= TRACE_MS);
  if (points.length < 2) return null;
  const color = new THREE.Color("#facc15"), dark = color.clone().multiplyScalar(0.15);
  return <Line points={points.map(({ p }) => m(p))} lineWidth={2.5} vertexColors={points.map(({ ms }) => dark.clone().lerp(color, 1 - (now - ms) / TRACE_MS).toArray() as [number, number, number])} />;
}

const X_AXIS = new THREE.Vector3(1, 0, 0), ORIGIN = new THREE.Vector3();
// points_mm is the body's fixed model, re-sent with every pose: compare by value.
const BodyShape = memo(function BodyShape({ points, name, focus }: { points: Vec3[]; name: string; focus: boolean }) {
  const local = points.map(m);
  return <>
    <axesHelper args={[focus ? 0.12 : 0.05]} />
    {focus && <>
      <mesh><sphereGeometry args={[0.012, 16, 16]} /><meshBasicMaterial color="#f8fafc" /></mesh>
      <arrowHelper args={[X_AXIS, ORIGIN, 0.2, 0xfacc15, 0.04, 0.025]} />
    </>}
    {local.length > 1 && <Line points={[...local, local[0]]} color="#f8fafc" lineWidth={1.5} transparent opacity={0.8} />}
    <Html style={{ pointerEvents: "none", transform: "translate(8px, -120%)" }}>
      <span className="whitespace-nowrap rounded bg-black/70 px-1 text-[11px] font-semibold text-white">{name}</span>
    </Html>
  </>;
}, (a, b) => a.name === b.name && a.focus === b.focus && JSON.stringify(a.points) === JSON.stringify(b.points));

type View = { position: THREE.Vector3; up: THREE.Vector3; look: THREE.Vector3; fov: number };

// Orbit view by default; "view through camera N" pins the three.js camera to that camera's pose and fov_y.
/* Orbit pose that frames every point (cameras, frustum tips, origin) inside
 * BOTH fovs with a 30% margin for this viewport's aspect, looking at the
 * centre of their projected extent (the 3D box centre leaves an empty band on
 * one side). Keeps the orbit's viewing direction. */
function fitView(orbit: View, points: THREE.Vector3[], aspect: number): View {
  const back = orbit.position.clone().sub(orbit.look).normalize();
  const right = new THREE.Vector3().crossVectors(back.clone().negate(), orbit.up).normalize();
  const up = new THREE.Vector3().crossVectors(right, back.clone().negate());
  const tanV = Math.tan(THREE.MathUtils.degToRad(orbit.fov / 2)) * 0.7, tanH = tanV * aspect; // 30% margin: camera labels sit beside their points
  const fitDistance = (look: THREE.Vector3) => Math.max(0.3, ...points.map((p) => {
    const rel = p.clone().sub(look);
    return rel.dot(back) + Math.max(Math.abs(rel.dot(right)) / tanH, Math.abs(rel.dot(up)) / tanV);
  }));
  const look = orbit.look.clone();
  let distance = fitDistance(look);
  for (let pass = 0; pass < 4; pass++) { // re-centre on the projected extent; settles in a few passes
    const eye = look.clone().addScaledVector(back, distance);
    const ndc = points.map((p) => { const rel = p.clone().sub(eye), z = Math.max(1e-3, -rel.dot(back)); return [rel.dot(right) / z / tanH, rel.dot(up) / z / tanV]; });
    const xs = ndc.map((n) => n[0]), ys = ndc.map((n) => n[1]);
    look.addScaledVector(right, (Math.min(...xs) + Math.max(...xs)) / 2 * tanH * distance).addScaledVector(up, (Math.min(...ys) + Math.max(...ys)) / 2 * tanV * distance);
    distance = fitDistance(look);
  }
  return { ...orbit, look, position: look.clone().addScaledVector(back, distance) };
}

function CameraRig({ view, orbit, points }: { view: View | null; orbit: View; points: THREE.Vector3[] }) {
  const { camera, controls, size } = useThree();
  const aspect = Math.round(size.width / Math.max(1, size.height) * 10) / 10; // stepped: dragging a splitter must not re-snap the orbit
  useEffect(() => {
    const cam = camera as THREE.PerspectiveCamera;
    const pose = view ?? fitView(orbit, points, aspect);
    cam.position.copy(pose.position); cam.up.copy(pose.up); cam.fov = pose.fov; cam.lookAt(pose.look); cam.updateProjectionMatrix();
    const orbitControls = controls as unknown as { enabled: boolean; target: THREE.Vector3; update(): void } | null;
    if (orbitControls) { orbitControls.enabled = !view; if (!view) { orbitControls.target.copy(pose.look); orbitControls.update(); } }
  }, [view, orbit, points, camera, controls, aspect]);
  return null;
}

export function AreaView({ cams, tracks, bodies, detections, showRays, showVelocity, showTrace = false, objectFocus = false, highlight, viewCam, now, volume, slice }: {
  volume?: { step: number; voxels: VolumeVoxel[] }; slice?: VolumeSlice | null; cams: RigCamera[]; tracks: Track[]; bodies: BodyPose[]; detections: Detection[]; showRays: boolean; showVelocity: boolean; showTrace?: boolean; objectFocus?: boolean; highlight: number | null; viewCam: number | null; now: number;
}) {
  /* Frame the rig: orbit around the centre of the camera centres + world
   * origin, backed off so every camera fits in the 50° view. Memoised so a
   * re-render never snaps the orbit back. */
  const layout = useMemo(() => {
    // Cameras, their frustum tips and the origin: everything the view must show.
    const points = [new THREE.Vector3(), ...cams.flatMap((cam) => [m(cam.center), ...(cam.K ? [m(backproject(cam.K, cam.R, cam.t, cam.width / 2, cam.height / 2, FRUSTUM_MM))] : [])])];
    const box = new THREE.Box3().setFromPoints(points);
    const target = box.getCenter(new THREE.Vector3());
    const radius = Math.max(0.3, box.getBoundingSphere(new THREE.Sphere()).radius);
    // Grid centred on the world origin (its centre lines ARE the X/Y axes), large enough to reach every camera.
    const reach = Math.max(Math.abs(box.min.x), Math.abs(box.max.x), Math.abs(box.min.y), Math.abs(box.max.y));
    const gridSize = Math.max(0.5, Math.ceil(reach * 2.2 * 10) / 10);
    const eye = target.clone().add(new THREE.Vector3(0, -1, 0.7).normalize() /* ~35° elevation: height reads as vertical offset */.multiplyScalar(1.15 * radius / Math.sin(THREE.MathUtils.degToRad(22)))); // 15% margin: labels clear the corner overlays
    return { target, gridSize, points, orbit: { position: eye, up: new THREE.Vector3(0, 0, 1), look: target, fov: 50 } };
  }, [cams]);
  const view = useMemo<View | null>(() => {
    const cam = cams.find((c) => c.id === viewCam);
    if (!cam?.K) return null;
    const pose = throughCamera(cam.K, cam.R, cam.t, cam.height);
    return { position: m(pose.position), up: new THREE.Vector3(...pose.up), look: m(pose.position).add(new THREE.Vector3(...pose.forward)), fov: pose.fov };
  }, [cams, viewCam]);
  if (!cams.length) return <p className="grid h-full place-items-center p-8 text-center text-sm text-muted-foreground">No extrinsic solution saved. Solve extrinsics first.</p>;
  // R3F's Canvas measures its parent, so a full-height parent is all the resize wiring needed.
  return <div className="h-full min-h-0" aria-label="Calibrated 3D tracking area">
    <Canvas frameloop="demand" gl={{ powerPreference: "high-performance" /* dGPU on hybrid laptops */ }} camera={{ position: layout.orbit.position.toArray(), fov: 50, up: [0, 0, 1], near: 0.005 }}>
      <ambientLight intensity={0.7} /><directionalLight position={[2, 3, 2]} />
      {/* Board frame: the checkerboard is the XY plane. */}
      {/* Demoted (slate, near background) so the data wins. */}
      <gridHelper args={[layout.gridSize, Math.round(layout.gridSize * 10), "#475569", "#1e293b"]} rotation={[Math.PI / 2, 0, 0]} />
      <axesHelper args={[0.25]} />
      {cams.map((cam) => <CameraFrustum key={cam.id} cam={cam} self={cam.id === viewCam && !!view} />)}
      {volume && volume.voxels.length > 0 && <VolumeCloud voxels={volume.voxels} step={volume.step} />}
      {volume && slice && <VolumeSliceMesh slice={slice} />}
      {volume && <GoodBox voxels={volume.voxels} step={volume.step} />}
      {showRays && <Rays cams={cams} detections={detections} now={now} />}
      {tracks.map((track) => <TrackGlyph key={track.id} track={track} highlighted={highlight === track.id} showVelocity={showVelocity} minimal={objectFocus} />)}
      {bodies.map((body) => <BodyGlyph key={body.name} body={body} focus={objectFocus} />)}
      {showTrace && bodies.map((body) => <BodyTrace key={body.name} body={body} now={now} />)}
      <LivePoses />
      <OrbitControls makeDefault /* target set by CameraRig: a prop would be re-applied every render and undo the fit */ />
      <CameraRig view={view} orbit={layout.orbit} points={layout.points} />
    </Canvas>
  </div>;
}
