"use client";

/* Drop-in for drei's <Line>. drei disposes its LineMaterial whenever `points`
 * changes identity, so a live scene re-rendering at 10+ Hz recompiled every
 * line shader on every render (the Tracking page spent ~90% of the main thread
 * in program links). Here the material and object live as long as the
 * component; only the geometry buffers are replaced. */
import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import { useThree } from "@react-three/fiber";
import * as THREE from "three";
import { Line2 } from "three/addons/lines/Line2.js";
import { LineSegments2 } from "three/addons/lines/LineSegments2.js";
import { LineGeometry } from "three/addons/lines/LineGeometry.js";
import { LineSegmentsGeometry } from "three/addons/lines/LineSegmentsGeometry.js";
import { LineMaterial } from "three/addons/lines/LineMaterial.js";

type Point = THREE.Vector3 | readonly [number, number, number];

export function Line({ points, color = "#ffffff", lineWidth = 1, segments = false, dashed = false, dashSize = 1, gapSize = 1, transparent = false, opacity = 1, vertexColors }: {
  points: readonly Point[]; color?: THREE.ColorRepresentation; lineWidth?: number; segments?: boolean; dashed?: boolean;
  dashSize?: number; gapSize?: number; transparent?: boolean; opacity?: number; vertexColors?: readonly (readonly [number, number, number])[];
}) {
  const size = useThree((state) => state.size);
  const material = useMemo(() => new LineMaterial(), []);
  const object = useMemo(() => segments ? new LineSegments2(new LineSegmentsGeometry(), material) : new Line2(new LineGeometry(), material), [segments, material]);
  useEffect(() => () => object.geometry.dispose(), [object]);
  useEffect(() => () => material.dispose(), [material]);
  const uploaded = useRef("");
  useLayoutEffect(() => {
    // Rebuild GPU buffers only when the line actually changed: most lines (frustums, outlines) are static between renders.
    const flat = points.flatMap((p) => p instanceof THREE.Vector3 ? [p.x, p.y, p.z] : [p[0], p[1], p[2]]);
    const key = `${segments}|${dashed}|${flat.join(",")}|${vertexColors?.flat().join(",") ?? ""}`;
    if (key !== uploaded.current) {
      uploaded.current = key;
      const geometry = segments ? new LineSegmentsGeometry() : new LineGeometry();
      geometry.setPositions(flat);
      if (vertexColors) geometry.setColors(vertexColors.flat());
      object.geometry.dispose();
      object.geometry = geometry;
      if (dashed) object.computeLineDistances();
    }
    // Only define-changing props need a recompile, and only when they flip.
    if (material.vertexColors !== !!vertexColors) { material.vertexColors = !!vertexColors; material.needsUpdate = true; }
    material.dashed = dashed; // LineMaterial toggles USE_DASH + needsUpdate itself, only on change
    material.color.set(vertexColors ? "#ffffff" : color);
    material.linewidth = lineWidth;
    material.dashSize = dashSize;
    material.gapSize = gapSize;
    material.transparent = transparent;
    material.opacity = opacity;
    material.resolution.set(size.width, size.height);
  });
  return <primitive object={object} />;
}
