"use client";

import { useEffect, useRef, useState } from "react";

export default function PatternPage() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [cols, setCols] = useState(9);
  const [rows, setRows] = useState(7);
  const [squarePx, setSquarePx] = useState(90);
  const [squareMm, setSquareMm] = useState(30);
  const [fullscreen, setFullscreen] = useState(false);

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const requestedCols = Number(params.get("cols"));
    const requestedRows = Number(params.get("rows"));
    const requestedSquareMm = Number(params.get("square_mm"));
    if (Number.isInteger(requestedCols) && requestedCols >= 4 && requestedCols <= 20) {
      setCols(requestedCols);
    }
    if (Number.isInteger(requestedRows) && requestedRows >= 4 && requestedRows <= 16) {
      setRows(requestedRows);
    }
    if (Number.isFinite(requestedSquareMm) && requestedSquareMm >= 1 && requestedSquareMm <= 500) {
      setSquareMm(requestedSquareMm);
    }
  }, []);

  function drawPattern() {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d")!;
    const bounds = canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, bounds.width);
    const h = Math.max(1, bounds.height);
    const backingWidth = Math.round(w * dpr);
    const backingHeight = Math.round(h * dpr);
    if (canvas.width !== backingWidth || canvas.height !== backingHeight) {
      canvas.width = backingWidth;
      canvas.height = backingHeight;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, w, h);

    const sq = Math.max(4, Math.min(squarePx, (w - 32) / cols, (h - 32) / rows));
    const boardW = cols * sq;
    const boardH = rows * sq;
    const ox = Math.floor((w - boardW) / 2);
    const oy = Math.floor((h - boardH) / 2);

    ctx.fillStyle = "#000000";
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        if ((r + c) % 2 === 0) {
          ctx.fillRect(ox + c * sq, oy + r * sq, sq, sq);
        }
      }
    }
  }

  // Resize handler — re-runs drawPattern with current state (no stale closure).
  useEffect(() => {
    function resize() {
      const canvas = canvasRef.current;
      if (!canvas) return;
      canvas.width = canvas.clientWidth;
      canvas.height = canvas.clientHeight;
      drawPattern();
    }
    resize();
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, [cols, rows, squarePx]); // re-bind on state change so closure is fresh

  // Redraw when pattern params change.
  useEffect(() => { drawPattern(); }, [cols, rows, squarePx]);

  async function goFullscreen() {
    const el = document.getElementById("pattern-host");
    if (!el) return;
    if (document.fullscreenElement) {
      await document.exitFullscreen();
      setFullscreen(false);
    } else {
      await el.requestFullscreen();
      setFullscreen(true);
    }
  }

  // Handle fullscreenchange to resize canvas properly.
  useEffect(() => {
    function onFsChange() {
      const canvas = canvasRef.current;
      if (!canvas) return;
      setFullscreen(!!document.fullscreenElement);
      // Defer to next frame so layout settles.
      requestAnimationFrame(() => {
        canvas.width = canvas.clientWidth;
        canvas.height = canvas.clientHeight;
        drawPattern();
      });
    }
    document.addEventListener("fullscreenchange", onFsChange);
    return () => document.removeEventListener("fullscreenchange", onFsChange);
  }, [cols, rows, squarePx]);

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Calibration Pattern</h1>
          <p className="text-sm text-muted-foreground">
            Display this fullscreen on the monitor facing the camera, then verify one square with a ruler.
          </p>
        </div>
        <button
          onClick={goFullscreen}
          className="rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground"
        >
          {fullscreen ? "Exit fullscreen" : "⤢ Fullscreen"}
        </button>
      </div>

      {/* Controls — hidden in fullscreen */}
      {!fullscreen && (
        <div className="flex flex-wrap items-end gap-4 rounded-lg border border-border p-4">
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">Columns: {cols}</label>
            <input type="range" min={4} max={20} value={cols}
              onChange={(e) => setCols(+e.target.value)} className="w-28" />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">Rows: {rows}</label>
            <input type="range" min={4} max={16} value={rows}
              onChange={(e) => setRows(+e.target.value)} className="w-28" />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">Square: {squarePx}px</label>
            <input type="range" min={40} max={200} value={squarePx}
              onChange={(e) => setSquarePx(+e.target.value)} className="w-28" />
          </div>
          <div>
            <label className="mb-1 block text-xs text-muted-foreground">Measured square edge</label>
            <div className="font-mono text-sm text-foreground">{squareMm} mm</div>
          </div>
          <div className="text-xs text-muted-foreground">
            Inner corners: <span className="font-mono text-foreground">{cols - 1} × {rows - 1}</span>
          </div>
          <div className="text-xs text-muted-foreground">
            Board area: <span className="font-mono text-foreground">{(cols * squareMm).toFixed(1)} × {(rows * squareMm).toFixed(1)} mm</span>
          </div>
        </div>
      )}

      {!fullscreen && <p className="rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">The pixel slider changes display size only. Measure a displayed square with a ruler and adjust until it is exactly {squareMm} mm.</p>}

      {/* Pattern canvas — fills the page or goes fullscreen */}
      <div id="pattern-host" className="overflow-hidden rounded-lg border border-border bg-white">
        <canvas ref={canvasRef} className="block w-full" style={{ aspectRatio: "16/10" }} />
      </div>
    </div>
  );
}
