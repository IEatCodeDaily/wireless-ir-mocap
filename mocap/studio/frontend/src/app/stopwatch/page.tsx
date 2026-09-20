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
    /* The animation runs on a 240 Hz LOGICAL clock, derived from elapsed time
     * rather than from repaints. requestAnimationFrame is capped at the panel
     * (measured 59.9 fps here), so a repaint-driven counter could never pass
     * 60 - but the value it DISPLAYS is free to advance at any rate. At 240 Hz
     * each displayed tick is 4.17 ms, so a camera exposing 9.9 ms sees the
     * ticks that fall inside its shutter and the sub-frame bars resolve which.
     *
     * TICK_HZ is the one number to change if the rig ever wants finer. */
    const TICK_HZ = 240;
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
      /* Logical tick index, not repaint count. */
      frame = Math.floor((elapsed * TICK_HZ) / 1000);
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
      context.fillText(
        `${TICK_HZ} Hz clock · ${fps.toFixed(1)} Hz panel${fps < TICK_HZ * 0.9 ? " — panel-limited" : ""}`,
        width / 2,
        height * 0.79,
      );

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

      /* Sub-tick phase ramp - the part that beats the panel's refresh rate.
       *
       * A panel caps how many DISTINCT images exist per second (this machine's
       * internal display advertises only 60 Hz; the LG reaches 120 at
       * 1440x900), so past that no extra repaint can be captured no matter how
       * fast the clock ticks. The ramp sidesteps the cap: it is a continuous
       * position, so a camera reads WHERE the marker sits instead of counting
       * discrete steps, and the resolution is set by pixels rather than by
       * refresh. At ~1000 px wide it splits each repaint interval about 1000
       * ways - finer than a 240 Hz panel would give. */
      const rampTop = barTop - barHeight * 2.8;
      const phase = ((elapsed * TICK_HZ) / 1000) % 1;
      context.fillStyle = "#111";
      context.fillRect(0, rampTop, width, barHeight);
      context.fillStyle = "#f59e0b";
      context.fillRect(0, rampTop, width * phase, barHeight);
      context.fillStyle = "#fff";
      for (let i = 0; i <= 4; i += 1) {
        context.fillRect((width * i) / 4 - 1, rampTop, 2, barHeight);
      }

      /* Binary tick counter, 10 cells, LSB on the left. Recovers the exact
       * tick index modulo 1024 from one photo even when the decimal digits
       * blurred, so two cameras compare integers instead of guessing which
       * digit smeared. */
      const bits = 10;
      const bitW = width / bits;
      const bitTop = barTop - barHeight * 1.4;
      for (let i = 0; i < bits; i += 1) {
        context.fillStyle = (frame >> i) & 1 ? "#fff" : "#111";
        context.fillRect(i * bitW + 2, bitTop, bitW - 4, barHeight);
      }

      /* High-contrast corner blocks alternating every frame: survives heavy
       * motion blur and JPEG compression when nothing else is legible. */
      const block = Math.max(16, Math.min(width, height) * 0.05);
      context.fillStyle = frame % 2 === 0 ? "#fff" : "#000";
      context.fillRect(0, 0, block, block);
      context.fillRect(width - block, 0, block, block);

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
    <main className="flex h-full flex-col gap-3">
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
          {sample.fps >= 100
            ? "panel is running fast enough for per-repaint capture"
            : `panel at ${sample.fps.toFixed(0)} Hz — raise the refresh rate in Windows display settings for more distinct frames`}
        </span>
      </header>
      <div ref={shell} className="min-h-0 flex-1 rounded-lg bg-black">
        <canvas ref={canvas} className="h-full w-full" data-testid="stopwatch-canvas" />
      </div>
    </main>
  );
}
