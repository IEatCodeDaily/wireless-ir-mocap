import { useEffect, useRef, useState } from "react";
import { api, type CameraFrame } from "@/lib/api";
import { Badge } from "@/components/ui/badge";

/* Live calibration preview at the camera's own cadence. Each request blocks
 * server-side until a frame newer than `after` exists (same long-poll the
 * Camera page uses), so there is no client timer to make it choppy. Frames
 * are decoded off the <img> path and drawn to a canvas: swapping object URLs
 * at camera rate made WebView2 cancel decodes (black flashes). */
export function LivePreview({ routeKey, session, label }: { routeKey: string; session: number; label: string }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [status, setStatus] = useState("Waiting for camera frame…");
  const [stale, setStale] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    let after: Pick<CameraFrame, "sourceGeneration" | "sourceSequence"> | undefined;
    let shown = false;
    let failing = false;
    void (async () => {
      while (!controller.signal.aborted) {
        try {
          const frame = await api.frame(routeKey, "", session, true, "vga", "auto", false, 0, controller.signal, after);
          if (controller.signal.aborted) return;
          after = frame;
          const canvas = canvasRef.current;
          const context = canvas?.getContext("2d", { alpha: false });
          if (!canvas || !context) continue;
          if (canvas.width !== frame.width || canvas.height !== frame.height) { canvas.width = frame.width; canvas.height = frame.height; }
          if (frame.format === "jpeg") {
            const bitmap = await createImageBitmap(new Blob([frame.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" }));
            try { if (!controller.signal.aborted) context.drawImage(bitmap, 0, 0); } finally { bitmap.close(); }
            if (controller.signal.aborted) return;
          } else {
            const rgba = context.createImageData(frame.width, frame.height);
            for (let i = 0; i < frame.data.length; i += 1) { rgba.data[i * 4] = rgba.data[i * 4 + 1] = rgba.data[i * 4 + 2] = frame.data[i]; rgba.data[i * 4 + 3] = 255; }
            context.putImageData(rgba, 0, 0);
          }
          if (!shown || failing) { shown = true; failing = false; setStatus(""); setStale(false); }
        } catch (reason) {
          if (controller.signal.aborted) return;
          failing = true;
          // Keep the last frame but mark it: a dead stream must not pass for a live one.
          if (shown) setStale(true); else setStatus(reason instanceof Error ? reason.message : String(reason));
          await new Promise((resolve) => setTimeout(resolve, 300));
        }
      }
    })();
    return () => { controller.abort(); setStale(false); };
  }, [routeKey, session]);
  return <div className="relative overflow-hidden rounded-md border bg-black">
    <canvas ref={canvasRef} role="img" aria-label={label} className="aspect-video w-full object-contain" />
    {status && <div className="absolute inset-0 flex items-center justify-center text-sm text-muted-foreground">{status}</div>}
    {stale && <Badge variant="destructive" className="absolute left-2 top-2">Stream lost · last frame</Badge>}
  </div>;
}
