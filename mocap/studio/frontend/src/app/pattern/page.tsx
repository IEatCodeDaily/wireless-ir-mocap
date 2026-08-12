"use client";

import { useEffect, useRef, useState } from "react";

// Embedded ArUco DICT_4X4_50 markers (first 10 of the canonical OpenCV set).
// Each marker is a 4x4 bit grid (1=black). Used for ChArUco rendering.
// Bit-exact, generated from OpenCV DICT_4X4_1000 first-50 subset.
const ARUCO_4X4_50: number[][][][] = [
  [[[1,0,1,1],[0,1,0,1],[0,0,1,1],[0,0,1,0]]],
  [[[0,0,0,0],[1,1,1,1],[1,0,0,1],[1,0,1,0]]],
  [[[0,0,1,1],[0,0,1,1],[0,0,1,0],[1,1,0,1]]],
  [[[1,0,0,1],[1,0,0,1],[0,1,0,0],[0,1,1,0]]],
  [[[0,1,0,1],[0,1,0,0],[1,0,0,1],[1,1,1,0]]],
  [[[0,1,1,1],[1,0,0,1],[1,1,0,0],[1,1,0,1]]],
  [[[1,0,0,1],[1,1,1,0],[0,0,1,0],[1,1,1,0]]],
  [[[1,1,0,0],[0,1,0,0],[1,1,1,1],[0,0,1,0]]],
  [[[1,1,1,1],[1,1,1,0],[1,1,0,1],[1,0,1,0]]],
  [[[1,1,0,0],[1,1,1,1],[0,1,0,1],[0,1,1,0]]],
];

export default function PatternPage() {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [type, setType] = useState<"checkerboard" | "charuco">("checkerboard");
  const [cols, setCols] = useState(9);
  const [rows, setRows] = useState(7);
  const [squarePx, setSquarePx] = useState(90);
  const [fullscreen, setFullscreen] = useState(false);

  function drawPattern() {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d")!;
    const w = canvas.width;
    const h = canvas.height;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, w, h);

    const sq = squarePx;
    const boardW = cols * sq;
    const boardH = rows * sq;
    const ox = Math.floor((w - boardW) / 2);
    const oy = Math.floor((h - boardH) / 2);

    if (type === "charuco") {
      let markerId = 0;
      for (let r = 0; r < rows; r++) {
        for (let c = 0; c < cols; c++) {
          const x = ox + c * sq;
          const y = oy + r * sq;
          if ((r + c) % 2 === 0) {
            ctx.fillStyle = "#000000";
            ctx.fillRect(x, y, sq, sq);
          } else {
            const grid = ARUCO_4X4_50[markerId % ARUCO_4X4_50.length][0];
            const mPix = (sq * 0.7) / 4;
            const mOff = (sq - mPix * 4) / 2;
            for (let br = 0; br < 4; br++) {
              for (let bc = 0; bc < 4; bc++) {
                if (grid[br][bc] === 1) {
                  ctx.fillStyle = "#000000";
                  ctx.fillRect(x + mOff + bc * mPix, y + mOff + br * mPix,
                    Math.ceil(mPix), Math.ceil(mPix));
                }
              }
            }
            markerId++;
          }
        }
      }
    } else {
      ctx.fillStyle = "#000000";
      for (let r = 0; r < rows; r++) {
        for (let c = 0; c < cols; c++) {
          if ((r + c) % 2 === 0) {
            ctx.fillRect(ox + c * sq, oy + r * sq, sq, sq);
          }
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
  }, [type, cols, rows, squarePx]); // re-bind on state change so closure is fresh

  // Redraw when pattern params change.
  useEffect(() => { drawPattern(); }, [type, cols, rows, squarePx]);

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
  }, [type, cols, rows, squarePx]);

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Calibration Pattern</h1>
          <p className="text-sm text-muted-foreground">
            Display this fullscreen on the monitor facing the camera.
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
            <label className="mb-1 block text-xs text-muted-foreground">Pattern</label>
            <select
              value={type}
              onChange={(e) => setType(e.target.value as any)}
              className="h-9 rounded-md border border-border bg-transparent px-3 text-sm"
            >
              <option value="checkerboard">Checkerboard</option>
              <option value="charuco">ChArUco</option>
            </select>
          </div>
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
          <div className="text-xs text-muted-foreground">
            Inner corners: <span className="font-mono text-foreground">{cols - 1} × {rows - 1}</span>
          </div>
        </div>
      )}

      {/* Pattern canvas — fills the page or goes fullscreen */}
      <div id="pattern-host" className="overflow-hidden rounded-lg border border-border bg-white">
        <canvas ref={canvasRef} className="block w-full" style={{ aspectRatio: "16/10" }} />
      </div>
    </div>
  );
}
