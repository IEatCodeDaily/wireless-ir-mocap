"use client";

import { useEffect, useRef, useState } from "react";
import { LoaderCircle } from "lucide-react";
import { useStore } from "@/lib/store";

/* Tracking-detection view: what each node's on-board detector reports, drawn
 * as blobs at their detected size on a black frame. Fed by the pushed
 * `centroids` stream (no polling), so it runs at the tracking rate. */
function DotCanvas({ nodeId }: { nodeId: number }) {
  const latest = useStore((state) => state.detections[nodeId]);
  // Same 1.5 s freshness rule as the Tracking page: a silent node falls back to "waiting".
  const [now, setNow] = useState(Date.now);
  useEffect(() => { const id = setInterval(() => setNow(Date.now()), 500); return () => clearInterval(id); }, []);
  const cam = latest && now - latest.received_ms <= 1500 ? latest : undefined;
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx || !cam) return;
    canvas.width = cam.width;
    canvas.height = cam.height;
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, cam.width, cam.height);
    ctx.strokeStyle = "#22d3ee";
    ctx.fillStyle = "#fff";
    ctx.lineWidth = Math.max(1, cam.width / 320);
    ctx.font = `${12 * ctx.lineWidth}px ui-monospace, monospace`;
    for (const m of cam.markers) {
      const r = Math.max(1.5, Math.sqrt(m.area / Math.PI));
      ctx.beginPath();
      ctx.arc(m.x, m.y, r, 0, Math.PI * 2);
      ctx.fill();
      ctx.beginPath();
      ctx.arc(m.x, m.y, r + 6 * ctx.lineWidth, 0, Math.PI * 2);
      ctx.stroke();
      // Area label: the detector's pixel count, the number Min blob compares against.
      ctx.fillStyle = "#22d3ee";
      ctx.fillText(`${m.area}px`, m.x + r + 8 * ctx.lineWidth, m.y + 4 * ctx.lineWidth);
      ctx.fillStyle = "#fff";
    }
  }, [cam]);
  /* Same box + caption as a live tile, so the grid never shifts when data arrives. */
  if (!cam) return <figure className="space-y-1">
    <div className="flex aspect-[4/3] items-center justify-center gap-2 rounded-md border bg-black text-xs text-muted-foreground">
      <LoaderCircle className="size-3.5 animate-spin" aria-hidden /> waiting for detections
    </div>
    <figcaption className="flex justify-between text-xs text-muted-foreground"><span>Node {nodeId}</span><span>– fps</span></figcaption>
  </figure>;
  return <figure className="space-y-1">
    <canvas ref={ref} className="aspect-[4/3] w-full rounded-md border bg-black" aria-label={`Node ${nodeId} detected markers`} />
    <figcaption className="flex justify-between text-xs text-muted-foreground">
      <span>Node {nodeId} · {cam.marker_count} blob{cam.marker_count === 1 ? "" : "s"}{cam.markers[0] ? ` · ${cam.markers.map((m) => m.area).sort((a, b) => a - b)[0]}–${Math.max(...cam.markers.map((m) => m.area))} px` : ""}</span>
      <span>{cam.fps.toFixed(1)} fps</span>
    </figcaption>
    {cam.markers.length > 0 && <ul className="flex flex-wrap gap-x-3 font-mono text-[11px] text-muted-foreground" aria-label={`Node ${nodeId} blob sizes`}>
      {cam.markers.slice(0, 8).map((m, i) => <li key={i}>{m.area}px · peak {m.peak}</li>)}
      {cam.markers.length > 8 && <li>+{cam.markers.length - 8} more</li>}
    </ul>}
  </figure>;
}

export function DetectionView({ nodeIds }: { nodeIds: number[] }) {
  return <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">{nodeIds.map((id) => <DotCanvas key={id} nodeId={id} />)}</div>;
}
