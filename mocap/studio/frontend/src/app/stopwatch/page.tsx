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

type Sample = { fps: number; drawMs: number };

export default function StopwatchPage() {
  const canvas = useRef<HTMLCanvasElement | null>(null);
  const shell = useRef<HTMLDivElement | null>(null);
  const [sample, setSample] = useState<Sample>({ fps: 0, drawMs: 0 });
  const [tickHz, setTickHz] = useState(480);
  /* The draw loop reads the rate through a ref, so neither the 4 Hz status
   * flush nor a rate change tears down and restarts requestAnimationFrame.
   * Restarting the loop drops whichever vsync it lands on. */
  const tickHzRef = useRef(tickHz);
  tickHzRef.current = tickHz;

  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const context = element.getContext("2d", { alpha: false });
    if (!context) return;

    let raf = 0;
    let frame = 0;
    let fps = 0;
    const start = performance.now();
    /* Logical tick rate. Independent of how often the panel repaints: the
     * counter advances on elapsed time, so it keeps its nominal rate whatever
     * the display does, and the phase ramp carries timing between repaints.
     *
     * Not clamped to any measured refresh rate - the panel reports what it
     * achieves and the clock runs at whatever is asked. */

    /* Ring of recent frame times: FPS over a window is steady enough to read
     * off a photo, where an instantaneous 1/dt jitters too much to be useful. */
    const recent: number[] = [];
    let lastReport = start;
    /* Font shorthand is re-parsed on every assignment, and these only change
     * when the canvas resizes. Cache them so a frame costs four cheap string
     * assignments instead of four layout-engine parses. */
    let cachedW = -1;
    let cachedH = -1;
    let fontClock = "";
    let fontFrame = "";
    let fontRate = "";
    let fontLabel = "";

    let drawMs = 0;
    const draw = () => {
      const drawStart = performance.now();
      const now = drawStart;
      recent.push(now);
      if (recent.length > 60) recent.shift();
      if (recent.length > 1) {
        const span = recent[recent.length - 1] - recent[0];
        if (span > 0) fps = ((recent.length - 1) * 1000) / span;
      }

      const dpr = window.devicePixelRatio || 1;
      const width = element.clientWidth;
      const height = element.clientHeight;
      /* Writing canvas.width/height reallocates the backing store and resets
       * the context, so only touch it on a real size change. setTransform is
       * cheap but pointless every frame for the same reason. */
      if (element.width !== width * dpr || element.height !== height * dpr) {
        element.width = width * dpr;
        element.height = height * dpr;
        context.setTransform(dpr, 0, 0, dpr, 0, 0);
      }

      context.fillStyle = "#000";
      context.fillRect(0, 0, width, height);

      const elapsed = now - start;
      /* Logical tick index, not repaint count. */
      const TICK_HZ = tickHzRef.current;
      frame = Math.floor((elapsed * TICK_HZ) / 1000);
      const minutes = Math.floor(elapsed / 60000);
      const seconds = Math.floor((elapsed % 60000) / 1000);
      const millis = Math.floor(elapsed % 1000);
      const clock =
        `${String(minutes).padStart(2, "0")}:` +
        `${String(seconds).padStart(2, "0")}.` +
        `${String(millis).padStart(3, "0")}`;

      context.textAlign = "center";
      context.textBaseline = "middle";

      /* Layout is a single top-to-bottom cursor, never fixed fractions of the
       * height. The previous version placed text at 0.72/0.79 and bars from
       * 0.85 upward, so on a wide short window the bars climbed into the
       * caption and clipped it. Here each band consumes the cursor, so nothing
       * can overlap regardless of aspect ratio. */
      const pad = Math.max(8, height * 0.02);
      const barH = Math.max(10, height * 0.045);
      /* Reserve the bands first, then give the rest to the digits. */
      const bandsH = barH * 3 + pad * 3;
      const textArea = height - bandsH - pad * 2;

      const clockSize = Math.min(width / 7.5, textArea / 2.6);
      const frameSize = clockSize * 0.9;
      const labelSize = Math.max(11, clockSize * 0.15);
      if (width !== cachedW || height !== cachedH) {
        cachedW = width;
        cachedH = height;
        const mono = 'ui-monospace, "Cascadia Mono", Consolas, monospace';
        fontClock = `700 ${clockSize}px ${mono}`;
        fontFrame = `700 ${frameSize}px ${mono}`;
        fontRate = `700 ${labelSize * 1.5}px ${mono}`;
        fontLabel = `500 ${labelSize}px system-ui, sans-serif`;
      }

      let y = pad + clockSize / 2;
      context.fillStyle = "#fff";
      context.font = fontClock;
      context.fillText(clock, width / 2, y);

      y += clockSize / 2 + pad * 0.6 + frameSize / 2;
      context.font = fontFrame;
      context.fillText(String(frame).padStart(6, "0"), width / 2, y);

      y += frameSize / 2 + pad * 0.8 + labelSize / 2;
      context.font = fontRate;
      context.fillStyle = "#fff";
      context.fillText(
        `${fps.toFixed(1)} Hz panel · ${TICK_HZ} Hz clock`,
        width / 2,
        y,
      );

      y += labelSize * 1.5 + pad * 0.5;
      context.font = fontLabel;
      context.fillStyle = "#9ca3af";
      context.fillText(
        "all cameras must read the same counter",
        width / 2,
        y,
      );

      /* Bands, bottom-up from the canvas floor so they always clear the text. */
      let bandTop = height - pad - barH;

      /* Sweep: one cell per tick, wraps every 60. */
      const cells = 60;
      const cellWidth = width / cells;
      context.fillStyle = "#4b5563";
      context.fillRect(0, bandTop, width, barH);
      context.fillStyle = "#e5e7eb";
      for (let i = 0; i <= cells; i += 10) {
        context.fillRect(i * cellWidth - 1, bandTop, 2, barH);
      }
      context.fillStyle = "#22d3ee";
      context.fillRect((frame % cells) * cellWidth, bandTop, cellWidth, barH);

      /* Binary tick counter, 10 cells, LSB left. Recovers the exact tick index
       * modulo 1024 from one photo when the decimal digits blurred, so cameras
       * compare integers instead of guessing which digit smeared. */
      bandTop -= barH + pad * 0.5;
      const bits = 10;
      const bitW = width / bits;
      for (let i = 0; i < bits; i += 1) {
        context.fillStyle = (frame >> i) & 1 ? "#fff" : "#111";
        context.fillRect(i * bitW + 2, bandTop, bitW - 4, barH);
      }

      /* Sub-tick phase ramp: a continuous position, so a camera reads WHERE
       * the marker sits rather than counting discrete steps. Resolution is set
       * by pixels, not by refresh rate, so it stays useful when the panel
       * cannot emit a distinct image per tick. */
      bandTop -= barH + pad * 0.5;
      const phase = ((elapsed * TICK_HZ) / 1000) % 1;
      context.fillStyle = "#111";
      context.fillRect(0, bandTop, width, barH);
      context.fillStyle = "#f59e0b";
      context.fillRect(0, bandTop, width * phase, barH);
      context.fillStyle = "#fff";
      for (let i = 0; i <= 4; i += 1) {
        context.fillRect((width * i) / 4 - 1, bandTop, 2, barH);
      }

      /* Corner blocks alternate per tick: survive heavy blur and compression
       * when nothing else is legible. Kept in the top corners, clear of text. */
      const block = Math.max(16, Math.min(width, height) * 0.04);
      context.fillStyle = frame % 2 === 0 ? "#fff" : "#000";
      context.fillRect(0, 0, block, block);
      context.fillRect(width - block, 0, block, block);

      drawMs = drawMs * 0.9 + (performance.now() - drawStart) * 0.1;
      if (now - lastReport > 250) {
        lastReport = now;
        setSample({ fps, drawMs });
      }
      raf = requestAnimationFrame(draw);
    };

    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, []);

  return (
    <div className="flex h-full flex-col gap-3 -m-6 p-4">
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
        <label className="flex items-center gap-2 text-sm text-muted-foreground">
          clock
          <select
            value={tickHz}
            onChange={(event) => setTickHz(Number(event.target.value))}
            className="rounded border border-border/70 bg-background px-2 py-1"
          >
            {[120, 240, 480, 960, 1920].map((hz) => (
              <option key={hz} value={hz}>
                {hz} Hz
              </option>
            ))}
          </select>
        </label>
        <span className="text-sm text-muted-foreground">
          panel {sample.fps.toFixed(1)} Hz · draw {sample.drawMs.toFixed(2)} ms
          {sample.fps > 0 && sample.drawMs > 1000 / sample.fps / 2
            ? " — draw is the limit"
            : ""}
        </span>
      </header>
      <div ref={shell} className="min-h-0 flex-1 rounded-lg bg-black">
        <canvas ref={canvas} className="h-full w-full" data-testid="stopwatch-canvas" />
      </div>
    </div>
  );
}
