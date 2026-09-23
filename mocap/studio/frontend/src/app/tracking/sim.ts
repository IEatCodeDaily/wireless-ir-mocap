/* DEV-ONLY simulated tracking source, loaded ONLY by `/tracking?sim=1` via a
 * dynamic import, so it lives in its own chunk and never runs by default.
 *
 * Moves three synthetic markers over the board and emits exactly what the
 * server would: `pose3d` events in today's `{ id, position, hits }` shape, and
 * per-camera `centroids` projected through the saved rig with the same
 * pinhole helper the 3D view uses. Marker 3 blinks so tentative/coasting show. */
import { STUDIO_EVENT, useStore, type Detection } from "@/lib/store";
import { project, type Vec3 } from "@/lib/pinhole";
import type { RigCamera } from "./area-view";

export function startSim(cams: RigCamera[]): () => void {
  // Orbit a spot a third of the way from the board origin toward the rig, so markers sit in view.
  const mid = cams.reduce((sum, cam) => sum.map((v, i) => v + cam.center[i] / cams.length), [0, 0, 0]).map((v) => v * 0.3) as Vec3;
  const t0 = performance.now();
  const hits: Record<number, number> = {};
  const id = window.setInterval(() => {
    const s = (performance.now() - t0) / 1000;
    const markers: [number, Vec3][] = [
      [1, [mid[0] + 220 * Math.cos(0.8 * s), mid[1] + 220 * Math.sin(0.8 * s), mid[2]]],
      [2, [mid[0] + 90 * Math.cos(-1.3 * s), mid[1] + 90 * Math.sin(-1.3 * s), mid[2] + 60 * Math.sin(s)]],
    ];
    if (s % 6 < 3.5) markers.push([3, [mid[0] - 200 + (60 * s) % 400, mid[1] - 250, mid[2] + 40]]);
    for (const [marker, position] of markers) {
      hits[marker] = (hits[marker] ?? 0) + 1;
      window.dispatchEvent(new CustomEvent(STUDIO_EVENT, { detail: { event: "pose3d", payload: { id: marker, position, hits: hits[marker], time_basis: "simulated" } } }));
    }
    const now = Date.now();
    const detections: Record<number, Detection> = {};
    for (const cam of cams) {
      if (!cam.K) continue;
      const pixels = markers.map(([, p]) => project(cam.K!, cam.R, cam.t, p)).filter((px): px is [number, number] => !!px && px[0] >= 0 && px[1] >= 0 && px[0] < cam.width && px[1] < cam.height);
      detections[cam.id] = { node_id: cam.id, sequence: Math.round(s * 30), width: cam.width, height: cam.height, fps: 30, marker_count: pixels.length, received_ms: now,
        markers: pixels.map(([x, y]) => ({ x, y, area: 40, peak: 230 })) };
    }
    useStore.setState((state) => ({ detections: { ...state.detections, ...detections } }));
  }, 33);
  return () => window.clearInterval(id);
}
