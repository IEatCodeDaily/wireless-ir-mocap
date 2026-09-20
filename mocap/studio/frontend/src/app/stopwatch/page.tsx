import { useEffect, useRef, useState } from "react";

/* Framesync test target.
 *
 * Point the cameras at this screen. The frame COUNTER is the actual proof: it
 * is a unique integer per rendered display frame, so two cameras that captured
 * the same instant must read the same number. Digits of a clock can be
 * misread when they blur across a boundary; an integer either matches or it
 * does not.
 *
 * Everything is drawn straight to canvas inside requestAnimationFrame. No
 * React state in the loop - a setState per frame at display rate is exactly
 * the re-render churn that makes a preview lag, and it would cap the thing
 * being measured.
 */

type Sample = { fps: number };

export default function StopwatchPage() {
  const canvas = useRef<HTMLCanvasElement | null>(null);
  const shell = useRef<HTMLDivElement | null>(null);
  const [sample, setSample] = useState<Sample>({ fps: 0 });

  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const context = element.getContext("2d", { alpha: false });
    if (!context) return;

    let raf = 0;
    let frame = 0;
    let fps = 0;
    const start = performance.now();
    /* Ring of recent frame times: FPS over a window is steady enough to read
     * off a photo, where an instantaneous 1/dt jitters too much to be useful. */
    const recent: number[] = [];
    let lastReport = start;

    const draw = () => {
      const now = performance.now();
      recent.push(now);
      if (recent.length > 60) recent.shift();
      if (recent.length > 1) {
        const span = recent[recent.length - 1] - recent[0];
        if (span > 0) fps = ((recent.length - 1) * 1000) / span;
      }

      const dpr = window.devicePixelRatio || 1;
      const width = element.clientWidth;
      const height = element.clientHeight;
      if (element.width !== width * dpr || element.height !== height * dpr) {
        element.width = width * dpr;
        element.height = height * dpr;
      }
      context.setTransform(dpr, 0, 0, dpr, 0, 0);

      context.fillStyle = "#000";
      context.fillRect(0, 0, width, height);

      const elapsed = now - start;
      const minutes = Math.floor(elapsed / 60000);
      const seconds = Math.floor((elapsed % 60000) / 1000);
      const millis = Math.floor(elapsed % 1000);
      const clock =
        `${String(minutes).padStart(2, "0")}:` +
        `${String(seconds).padStart(2, "0")}.` +
        `${String(millis).padStart(3, "0")}`;

      context.fillStyle = "#fff";
      context.textAlign = "center";
      context.textBaseline = "middle";

      /* Sized off the canvas so it stays readable when thrown fullscreen on a
       * second display. */
      const clockSize = Math.min(width / 7, height / 3.5);
      context.font = `700 ${clockSize}px ui-monospace, "Cascadia Mono", Consolas, monospace`;
      context.fillText(clock, width / 2, height * 0.3);

      const frameSize = clockSize * 0.9;
      context.font = `700 ${frameSize}px ui-monospace, "Cascadia Mono", Consolas, monospace`;
      context.fillText(String(frame).padStart(6, "0"), width / 2, height * 0.58);

      const labelSize = Math.max(12, clockSize * 0.16);
      context.font = `500 ${labelSize}px system-ui, sans-serif`;
      context.fillStyle = "#9ca3af";
      context.fillText("frame counter — both cameras must read the same value", width / 2, height * 0.72);
      /* White and larger: this needs to be verifiable from the captured video,
       * not just from the operator's seat. */
      context.fillStyle = "#fff";
      context.font = `700 ${labelSize * 1.8}px ui-monospace, Consolas, monospace`;
      context.fillText(`${fps.toFixed(1)} fps`, width / 2, height * 0.79);

      /* Sweep bar: advances one cell per rendered frame and wraps every 60, so
       * a photo resolves timing finer than the millisecond digits when the
       * shutter catches a digit mid-change. */
      const cells = 60;
      const barTop = height * 0.85;
      const barHeight = Math.max(8, height * 0.05);
      const cellWidth = width / cells;
      /* Light track, not dark slate: a dark-on-black track vanishes in a
       * camera image and leaves the marker floating with no scale. */
      context.fillStyle = "#4b5563";
      context.fillRect(0, barTop, width, barHeight);
      context.fillStyle = "#e5e7eb";
      for (let i = 0; i <= cells; i += 10) {
        context.fillRect(i * cellWidth - 1, barTop, 2, barHeight);
      }
      context.fillStyle = "#22d3ee";
      context.fillRect((frame % cells) * cellWidth, barTop, cellWidth, barHeight);

      /* High-contrast corner blocks alternating every frame: survives heavy
       * motion blur and JPEG compression when nothing else is legible. */
      const block = Math.max(16, Math.min(width, height) * 0.05);
      context.fillStyle = frame % 2 === 0 ? "#fff" : "#000";
      context.fillRect(0, 0, block, block);
      context.fillRect(width - block, 0, block, block);

      frame += 1;
      if (now - lastReport > 250) {
        lastReport = now;
        setSample({ fps });
      }
      raf = requestAnimationFrame(draw);
    };

    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, []);

  return (
    <main className="flex h-[calc(100vh-3rem)] flex-col gap-3">
      <header className="flex flex-wrap items-center gap-3">
        <h1 className="text-xl font-semibold">Framesync target</h1>
        <button
          type="button"
          onClick={() => void shell.current?.requestFullscreen?.()}
          className="rounded border border-border/70 px-2 py-1 text-sm"
        >
          Fullscreen
        </button>
        <span className="text-sm text-muted-foreground">
          rendering {sample.fps.toFixed(1)} fps · counter on screen is authoritative
        </span>
        <span className="text-sm text-muted-foreground">
          capture above this rate to resolve every frame
        </span>
      </header>
      <div ref={shell} className="min-h-0 flex-1 rounded-lg bg-black">
        <canvas ref={canvas} className="h-full w-full" data-testid="stopwatch-canvas" />
      </div>
    </main>
  );
}
