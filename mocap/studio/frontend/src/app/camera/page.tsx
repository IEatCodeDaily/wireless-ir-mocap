"use client";

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useStore } from "@/lib/store";
import {
  MJPEG_CAPTURE_FPS,
  normalizePreviewConfig,
  previewMaxFps,
  type CaptureTiming,
  type ShutterMode,
  type ColorMode,
  type PreviewConfig,
  type PreviewResolution,
  type WhiteBalanceMode,
} from "./preview-config";
import {
  api,
  type CameraFrame,
  type CameraTransport,
  type NodeState,
} from "@/lib/api";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Usb, Wifi, Lightbulb, Play, Square, Info, LoaderCircle } from "lucide-react";
import { RecordToggle } from "@/components/record-toggle";
import { CadenceSelect, cadenceShortfall, latestProfileFor } from "@/components/cadence-select";
import { shouldReportOutage } from "./preview-outage";
import { PerCameraTuning, type NodeTuning } from "@/components/per-camera-tuning";
import { SliderField } from "@/components/slider-field";
import { Segmented } from "@/components/segmented";
import { NativeSelect } from "@/components/ui/native-select";
import { DetectionView } from "@/components/detection-view";
import { PageHeader } from "@/components/page-header";


interface AppliedPreviewConfig extends PreviewConfig {
  session: number;
}

const CAMERA_SETTINGS_KEY = "ftmcs.camera.settings.v8";
const DEFAULT_CAMERA_SETTINGS: PreviewConfig = {
  /* Prefer USB when a node is cabled: no Wi-Fi contention or packet loss, and
   * a higher sustained bitrate, so the picture is better. UDP remains a
   * first-class choice - it is the transport the deployed rig actually uses
   * for tracking across untethered nodes - and is selectable in the UI.
   *
   * The settings key is bumped because saved preferences from before this
   * change all carry the old forced "udp" and would mask the new default. */
  transport: "udp",
  timing: "unsynchronized",
  shutterMode: "rolling",
  color: "color",
  resolution: "qvga",
  fpsCap: 0,
  jpegQuality: 20,
  exposureLines: -1,
  gain: -1,
  whiteBalance: "auto",
  brightness: 0,
  contrast: 0,
  saturation: 0,
  sharpness: 0,
};

const WHITE_BALANCE_CODE: Record<WhiteBalanceMode, number> = {
  auto: 0,
  sunny: 1,
  cloudy: 2,
  office: 3,
  home: 4,
  off: 5,
};


function TrackingLimitTooltip() {
  return (
    <span className="group relative inline-flex">
      <button
        type="button"
        aria-label="Show camera and tracking performance limits"
        aria-describedby="tracking-limit-tooltip"
        className="rounded-sm text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <Info className="h-3.5 w-3.5" />
      </button>
      <span
        id="tracking-limit-tooltip"
        role="tooltip"
        className="pointer-events-none absolute bottom-full right-0 z-50 mb-2 hidden w-72 rounded-md border border-border bg-popover p-3 text-left text-xs font-normal text-popover-foreground shadow-md group-hover:block group-focus-within:block"
      >
        <span className="mb-2 block font-medium">Two independent performance paths</span>
        <span className="mt-2 block text-muted-foreground">
          Tracking processes exact grayscale pixels and sends centroids. Preview uses
          sensor JPEG over UDP, or exact QVGA grayscale at up to 5 FPS for calibration.
          The displayed rate counts received frames; selected FPS is a cap, not a guarantee.
          Incomplete or late UDP frames are discarded. Experimental synchronized capture
          requires separate timing validation; a GPIO pulse does not establish exposure time.
        </span>
      </span>
    </span>
  );
}

function validCameraSettings(value: unknown): PreviewConfig | null {
  if (!value || typeof value !== "object") return null;
  const candidate = { ...DEFAULT_CAMERA_SETTINGS, ...(value as Partial<PreviewConfig>) };

  /* Each field falls back to its default INDEPENDENTLY. This used to return
   * null the moment any single field failed validation, and the caller then
   * skipped loading entirely - while the save effect immediately wrote the
   * defaults back over the stored value. So one stale field (a resolution or
   * FPS that is no longer offered, say) silently wiped every other setting,
   * which is why settings appeared to reset at random. */
  const d = DEFAULT_CAMERA_SETTINGS;
  if (!(["auto", "usb", "wifi", "udp"] as unknown[]).includes(candidate.transport)) {
    candidate.transport = d.transport;
  }
  if (!(["unsynchronized", "synchronized"] as unknown[]).includes(candidate.timing)) {
    candidate.timing = d.timing;
  }
  if (!(["gray", "color"] as unknown[]).includes(candidate.color)) candidate.color = d.color;
  if (!(["qvga", "vga", "hd", "sxga", "fhd"] as unknown[]).includes(candidate.resolution)) {
    candidate.resolution = d.resolution;
  }
  /* Cadence is an operator-chosen integer, not a menu pick: a value that only
   * a sweep proved good must survive a reload. Range-check instead of
   * whitelisting, which silently reset every custom rate to the default. */
  const cadence = candidate.fpsCap;
  if (!Number.isInteger(cadence) || (cadence as number) < 0 || (cadence as number) > 120) {
    candidate.fpsCap = d.fpsCap;
  }
  if (!Number.isInteger(candidate.jpegQuality) || candidate.jpegQuality < 0 || candidate.jpegQuality > 63) {
    candidate.jpegQuality = d.jpegQuality;
  }
  if (!Number.isInteger(candidate.exposureLines) ||
      (candidate.exposureLines !== -1 && (candidate.exposureLines < 1 || candidate.exposureLines > 1200))) {
    candidate.exposureLines = d.exposureLines;
  }
  if (!Number.isInteger(candidate.gain) || (candidate.gain !== -1 && (candidate.gain < 0 || candidate.gain > 64))) {
    candidate.gain = d.gain;
  }
  if (!(["auto", "sunny", "cloudy", "office", "home", "off"] as unknown[]).includes(candidate.whiteBalance)) {
    candidate.whiteBalance = d.whiteBalance;
  }
  if (candidate.brightness < -3 || candidate.brightness > 3) candidate.brightness = d.brightness;
  if (candidate.contrast < -3 || candidate.contrast > 3) candidate.contrast = d.contrast;
  if (candidate.saturation < -4 || candidate.saturation > 4) candidate.saturation = d.saturation;
  if (candidate.sharpness < -3 || candidate.sharpness > 3) candidate.sharpness = d.sharpness;
  return normalizePreviewConfig(candidate as PreviewConfig);
}

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

interface GrayRenderer {
  draw(data: Uint8Array, width: number, height: number): void;
  dispose(): void;
}

function compileShader(gl: WebGL2RenderingContext, type: number, source: string) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("could not allocate camera shader");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const message = gl.getShaderInfoLog(shader) || "camera shader compilation failed";
    gl.deleteShader(shader);
    throw new Error(message);
  }
  return shader;
}

function createWebGlRenderer(canvas: HTMLCanvasElement): GrayRenderer | null {
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    preserveDrawingBuffer: false,
  });
  if (!gl) return null;

  const vertex = compileShader(
    gl,
    gl.VERTEX_SHADER,
    `#version 300 es
      layout(location = 0) in vec2 position;
      layout(location = 1) in vec2 textureCoordinate;
      out vec2 uv;
      void main() {
        uv = textureCoordinate;
        gl_Position = vec4(position, 0.0, 1.0);
      }`,
  );
  const fragment = compileShader(
    gl,
    gl.FRAGMENT_SHADER,
    `#version 300 es
      precision mediump float;
      uniform sampler2D frameTexture;
      in vec2 uv;
      out vec4 color;
      void main() {
        float luminance = texture(frameTexture, uv).r;
        color = vec4(luminance, luminance, luminance, 1.0);
      }`,
  );
  const program = gl.createProgram();
  const texture = gl.createTexture();
  const buffer = gl.createBuffer();
  if (!program || !texture || !buffer) {
    gl.deleteShader(vertex);
    gl.deleteShader(fragment);
    return null;
  }

  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    const message = gl.getProgramInfoLog(program) || "camera shader link failed";
    gl.deleteProgram(program);
    gl.deleteTexture(texture);
    gl.deleteBuffer(buffer);
    throw new Error(message);
  }

  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
  // Position + UV coordinates preserve the sensor's firmware-level orientation.
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([
      -1, -1, 0, 1,
       1, -1, 1, 1,
      -1,  1, 0, 0,
       1,  1, 1, 0,
    ]),
    gl.STATIC_DRAW,
  );
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 16, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 16, 8);
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);

  let textureWidth = 0;
  let textureHeight = 0;
  return {
    draw(data, width, height) {
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
        gl.viewport(0, 0, width, height);
      }
      gl.bindTexture(gl.TEXTURE_2D, texture);
      if (textureWidth !== width || textureHeight !== height) {
        gl.texImage2D(
          gl.TEXTURE_2D,
          0,
          gl.R8,
          width,
          height,
          0,
          gl.RED,
          gl.UNSIGNED_BYTE,
          data,
        );
        textureWidth = width;
        textureHeight = height;
      } else {
        gl.texSubImage2D(
          gl.TEXTURE_2D,
          0,
          0,
          0,
          width,
          height,
          gl.RED,
          gl.UNSIGNED_BYTE,
          data,
        );
      }
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    },
    dispose() {
      gl.deleteTexture(texture);
      gl.deleteBuffer(buffer);
      gl.deleteProgram(program);
    },
  };
}

function createCanvasRenderer(canvas: HTMLCanvasElement): GrayRenderer {
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) throw new Error("grayscale canvas unavailable");
  let image: ImageData | null = null;
  let pixels: Uint32Array | null = null;
  return {
    draw(data, width, height) {
      if (!image || image.width !== width || image.height !== height) {
        canvas.width = width;
        canvas.height = height;
        image = ctx.createImageData(width, height);
        pixels = new Uint32Array(image.data.buffer);
      }
      const target = pixels!;
      for (let source = 0; source < data.length; source++) {
        const y = data[source];
        target[source] = 0xff000000 | (y << 16) | (y << 8) | y;
      }
      ctx.putImageData(image, 0, 0);
    },
    dispose() {},
  };
}

function createGrayRenderer(canvas: HTMLCanvasElement) {
  return createWebGlRenderer(canvas) ?? createCanvasRenderer(canvas);
}

function stableNodeIdentity(node: NodeState) {
  if (node.node_id !== null) return `node:${node.node_id}`;
  if (node.usb_serial) return `serial:${node.usb_serial}`;
  if (node.ip_address) return `ip:${node.ip_address}`;
  return `port:${node.port}`;
}

function compareCameraNodes(left: NodeState, right: NodeState) {
  if (left.node_id !== null && right.node_id !== null) return left.node_id - right.node_id;
  if (left.node_id !== null) return -1;
  if (right.node_id !== null) return 1;
  return stableNodeIdentity(left).localeCompare(stableNodeIdentity(right), undefined, {
    numeric: true,
  });
}

const CameraTile = memo(function CameraTile({
  nodeKey,
  port,
  ip,
  role,
  nodeId,
  startupOrder,
  connection,
  active,
  session,
  transportPreference,
  synchronized,
  syncValid,
  preferJpeg,
  resolution,
  fpsCap,
}: {
  nodeKey: string;
  port: string;
  ip: string | null;
  role: string;
  nodeId: number | null;
  startupOrder: number;
  connection: string;
  active: boolean;
  session: number;
  transportPreference: CameraTransport;
  synchronized: boolean;
  syncValid: boolean;
  preferJpeg: boolean;
  resolution: string;
  fpsCap: number;
}) {
  const sweepHistory = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory, staleTime: 15_000 }).data;
  const [format, setFormat] = useState<"jpeg" | "gray" | null>(null);
  const [transport, setTransport] = useState<"usb" | "tcp" | "udp" | null>(null);
  const [fps, setFps] = useState(0);
  const [sourceFps, setSourceFps] = useState(0);
  const [sourceReplaced, setSourceReplaced] = useState(0);
  const [dimensions, setDimensions] = useState("");
  const [captureOffset, setCaptureOffset] = useState<number | null>(null);
  /* Written on every frame, flushed to state on a timer - see the draw path. */
  const pending = useRef<{
    format: "jpeg" | "gray" | null;
    transport: "usb" | "tcp" | "udp" | null;
    dimensions: string;
    captureOffset: number | null;
  } | null>(null);
  const pendingReplaced = useRef(0);
  const hadErrorRef = useRef(false);

  useEffect(() => {
    const id = window.setInterval(() => {
      const next = pending.current;
      if (next) {
        setFormat(next.format);
        setTransport(next.transport);
        setDimensions(next.dimensions);
        setCaptureOffset(next.captureOffset);
      }
      setSourceReplaced(pendingReplaced.current);
    }, 250);
    return () => window.clearInterval(id);
  }, []);

  const [err, setErr] = useState("");
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const jpegCanvasRef = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    if (!active) {
      setFormat(null);
      setTransport(null);
      setFps(0);
      setSourceFps(0);
      setSourceReplaced(0);
      setDimensions("");
      setCaptureOffset(null);
      setErr("");
      return;
    }
    let mounted = true;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let renderer: GrayRenderer | null = null;
    const controller = new AbortController();
    let frames = 0;
    let sampleStarted = performance.now();
    let sourceStartedSequence = 0;
    let sourceGeneration = -1;
    let after: Pick<CameraFrame, "sourceGeneration" | "sourceSequence"> | undefined;
    let sourceStartedArrivalUs = 0;
    let sourceStartedReplaced: number | null = null;
    let lastSuccessAt = 0;

    function recordFrame() {
      frames++;
      const now = performance.now();
      const elapsed = now - sampleStarted;
      if (elapsed >= 1000) {
        setFps((frames * 1000) / elapsed);
        frames = 0;
        sampleStarted = now;
      }
    }

    async function drawFrame(frame: CameraFrame) {
      if (frame.format === "gray") {
        const canvas = canvasRef.current;
        if (!canvas) throw new Error("grayscale canvas unavailable");
        renderer ??= createGrayRenderer(canvas);
        renderer.draw(frame.data, frame.width, frame.height);
      } else {
        const canvas = jpegCanvasRef.current;
        if (!canvas) throw new Error("JPEG preview unavailable");
        /* Decode explicitly and draw only complete images. Replacing <img>
         * object URLs at camera rate allowed WebView2 to cancel a decode when
         * the previous URL was revoked, producing intermittent black tiles. */
        const bitmap = await createImageBitmap(
          new Blob([frame.data.slice().buffer as ArrayBuffer], { type: "image/jpeg" }),
        );
        if (!mounted) {
          bitmap.close();
          return;
        }
        /* Assigning width/height CLEARS the canvas to transparent, which with
         * alpha:false paints black. Guarding the assignment keeps a steady
         * stream from blanking between frames; the drawImage below repaints
         * immediately on a genuine resolution change. */
        if (canvas.width !== frame.width || canvas.height !== frame.height) {
          canvas.width = frame.width;
          canvas.height = frame.height;
        }
        const context = canvas.getContext("2d", { alpha: false });
        if (!context) {
          bitmap.close();
          throw new Error("JPEG canvas unavailable");
        }
        context.drawImage(bitmap, 0, 0, frame.width, frame.height);
        bitmap.close();
      }
      /* Telemetry is accumulated into a ref and flushed on a timer instead of
       * calling setState per frame. Six state updates per frame per tile meant
       * ~18 React renders a second with three cameras, all competing with
       * createImageBitmap and the canvas draw - that showed up as a laggy,
       * flickering preview while the source itself was healthy. The numbers
       * are read by a human, so 4 Hz is plenty. */
      pending.current = {
        format: frame.format,
        transport: frame.transport,
        dimensions: `${frame.width}×${frame.height}`,
        captureOffset: frame.tickUs > 0 ? frame.captureUs - frame.tickUs : null,
      };
      if (!sourceStartedArrivalUs || frame.sourceGeneration !== sourceGeneration || frame.sourceSequence <= sourceStartedSequence) {
        sourceGeneration = frame.sourceGeneration;
        sourceStartedSequence = frame.sourceSequence;
        sourceStartedArrivalUs = frame.sourceArrivalUs;
      } else {
        const elapsedUs = frame.sourceArrivalUs - sourceStartedArrivalUs;
        if (elapsedUs >= 1_000_000) {
          setSourceFps(
            ((frame.sourceSequence - sourceStartedSequence) * 1_000_000) / elapsedUs,
          );
          sourceStartedSequence = frame.sourceSequence;
          sourceStartedArrivalUs = frame.sourceArrivalUs;
        }
      }
      if (sourceStartedReplaced === null || frame.sourceReplaced < sourceStartedReplaced) {
        sourceStartedReplaced = frame.sourceReplaced;
      }
      pendingReplaced.current = frame.sourceReplaced - sourceStartedReplaced;
      lastSuccessAt = performance.now();
      /* setErr("") every frame re-rendered the tile even though the value was
       * already "". Only clear a real error. */
      if (hadErrorRef.current) {
        hadErrorRef.current = false;
        setErr("");
      }
      recordFrame();
    }

    async function loop() {
      /* Windows Frame Server can deadlock when several DirectShow graphs are
       * constructed in the same scheduler tick, so USB cold opens are
       * staggered. UDP nodes share nothing on the host - the server serves
       * them fully in parallel, measured at 2 ms per frame with four tiles
       * pulling at once - so staggering them only delayed the last tile by
       * 750 ms per position, up to 2.25 s with four nodes, which read as the
       * preview being slow to come up and never catching up. */
      if (startupOrder > 0 && transportPreference !== "udp") {
        await new Promise<void>((resolve) => {
          retryTimer = setTimeout(resolve, startupOrder * 750);
        });
        if (!mounted) return;
      }
      while (mounted) {
        try {
          const frame = await api.frame(
            nodeKey,
            ip ?? "",
            session,
            preferJpeg,
            resolution,
            transportPreference,
            synchronized,
            fpsCap,
            controller.signal,
            after,
          );
          if (!mounted) return;
          after = frame;
          await drawFrame(frame);
          if (!mounted) return;
          /* No client-side pacing. `api.frame` already blocks server-side
           * until a frame newer than `after` arrives, so the node's cadence
           * sets the rhythm. Sleeping the remainder of 1000/fpsCap on top of
           * that added a second delay per iteration: any hiccup pushed the
           * cursor further behind live and the view never caught up, which is
           * the preview lag seen while the source itself was healthy. */
        } catch (error: unknown) {
          if (!mounted) return;
          /* A single missed fetch is normal: delivery gaps of 68-178 ms were
           * measured against a 100 ms cadence, so surfacing every miss made
           * the "reconnecting" banner flash on and off continuously over a
           * canvas that still held a good frame. That flashing was the
           * reported preview flicker. Only report a SUSTAINED outage. */
          if (shouldReportOutage(lastSuccessAt, performance.now())) {
            hadErrorRef.current = true;
            setErr(errorMessage(error));
            setFps(0);
            setSourceFps(0);
          }
          await new Promise<void>((resolve) => {
            retryTimer = setTimeout(resolve, 500);
          });
        }
      }
    }

    void loop();
    return () => {
      mounted = false;
      controller.abort();
      if (retryTimer) clearTimeout(retryTimer);
      renderer?.dispose();
    };
  }, [nodeKey, ip, active, session, startupOrder, transportPreference, synchronized, preferJpeg, resolution, fpsCap]);

  /* Flag a stream that under-delivers at a cadence the sweep already proved,
   * which means the saved evidence no longer matches the rig. */
  const verifiedFps = latestProfileFor(sweepHistory, resolution)?.profile.fps ?? null;
  const cadenceWarning = active ? cadenceShortfall(fpsCap > 0 ? fpsCap : verifiedFps ?? 0, sourceFps, verifiedFps) : null;

  return (
    <Card className="overflow-hidden">
      <div className="flex items-center justify-between px-3 py-2 border-b border-border">
        <div className="flex items-center gap-2">
          <span className="font-mono text-xs font-medium">{port}</span>
          <Badge variant={role === "MASTER" ? "default" : "secondary"} className="text-[10px]">
            {role}
          </Badge>
          {nodeId !== null && (
            <span className="text-[10px] text-muted-foreground">id={nodeId}</span>
          )}
        </div>
        <div className="flex items-center gap-2 text-muted-foreground">
          {format && transport && (
            <Badge
              variant="outline"
              className={`text-[10px] tabular-nums ${cadenceWarning ? "border-amber-500/60 text-amber-300" : ""}`}
              title={cadenceWarning ?? undefined}
            >
              {transport.toUpperCase()} · {format === "gray" ? "GRAY" : "JPEG"} · {dimensions || resolution.toUpperCase()} · view {fps.toFixed(1)} · source {sourceFps.toFixed(1)} FPS
              {sourceReplaced ? ` · host skipped ${sourceReplaced}` : ""}
              {captureOffset !== null ? ` · Δ ${captureOffset >= 0 ? "+" : ""}${captureOffset} µs` : ""}
            </Badge>
          )}
          {synchronized && (
            <Badge variant={syncValid ? "default" : "destructive"} className="text-[10px]">
              {syncValid ? "SYNC" : "CLOCK INVALID"}
            </Badge>
          )}
          {connection === "both" ? (
            <span className="flex gap-0.5">
              <Usb className="h-3 w-3" />
              <Wifi className="h-3 w-3" />
            </span>
          ) : connection === "usb" ? (
            <Usb className="h-3 w-3" />
          ) : (
            <Wifi className="h-3 w-3" />
          )}
          <Button
            variant="ghost"
            size="icon-xs"
            title="Identify (blink LED)"
            onClick={() => api.identify(port).catch(() => {})}
          >
            <Lightbulb className="h-3 w-3" />
          </Button>
        </div>
      </div>
      <div className={`relative ${resolution === "hd" || resolution === "fhd" ? "aspect-video" : "aspect-[4/3]"} bg-black flex items-center justify-center`}>
        <canvas
          ref={canvasRef}
          aria-label={`${port} grayscale preview`}
          className={format === "gray" ? "w-full h-full object-contain" : "hidden"}
        />
        <canvas
          ref={jpegCanvasRef}
          aria-label={`${port} JPEG preview`}
          className={format === "jpeg" ? "w-full h-full object-contain" : "hidden"}
        />
        {!active ? (
          <span className="text-xs text-muted-foreground">preview stopped</span>
        ) : !format && err ? (
          <span className="text-xs text-red-400 px-4 text-center">
            {err.includes("os error 10061") || err.toLowerCase().includes("connection")
              ? "no UDP stream (check node connectivity and capture settings)"
              : err}
          </span>
        ) : !format ? (
          <span className="text-xs text-muted-foreground">
            waiting for UDP frames
          </span>
        ) : null}
        {format && err && (
          <span className="absolute bottom-2 left-2 right-2 truncate rounded bg-black/70 px-2 py-1 text-[10px] text-red-300">
            reconnecting: {err}
          </span>
        )}
      </div>
    </Card>
  );
});

export default function CameraPage() {
  const nodes = useStore((s) => s.nodes);
  /* Per-camera overrides, keyed by node id as a string to match the server's
   * node_tuning map. Absent nodes and absent fields fall back to the shared
   * values above, so this only carries genuine per-camera intent. */
  const [nodeTuning, setNodeTuning] = useState<Record<string, NodeTuning>>({});
  const cams = useMemo(
    () =>
      nodes
        .filter((node) => node.online && (node.node_id !== null || node.ip_address !== null))
        .slice()
        .sort(compareCameraNodes),
    [nodes],
  );
  const [draft, setDraft] = useState<PreviewConfig>(DEFAULT_CAMERA_SETTINGS);
  const [settingsLoaded, setSettingsLoaded] = useState(false);
  const [localApplied, setApplied] = useState<AppliedPreviewConfig | null>(null);
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const serverPreview = system.data?.preview;
  /* Reuse the existing system-status poll rather than adding a second one;
   * it already carries tracking state at 1s, fast enough to gate a panel. */
  const trackingRunning = system.data?.tracking?.running ?? false;
  const queryClient = useQueryClient();
  // Explicit mode for Start/Stop: Video = JPEG previews, Detect = on-node detector (dots only).
  const [view, setView] = useState<"video" | "detect">("video");
  const [minArea, setMinArea] = useState(2);
  const [threshold, setThreshold] = useState(180);
  useEffect(() => { if (trackingRunning) setView("detect"); }, [trackingRunning]);
  const detectToggle = useMutation({
    mutationFn: async (on: boolean) => {
      if (!on) return api.stopTracking();
      // Detection and video share the sensor: stop previews first, like the busy guard requires.
      await stopPreview();
      return api.startTracking({ resolution: draft.resolution, min_area: minArea, threshold });
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["system-status"] }),
  });
  const serverApplied: AppliedPreviewConfig | null = serverPreview ? {
    session: serverPreview.session,
    transport: serverPreview.config.transport as CameraTransport,
    timing: serverPreview.config.synchronized ? "synchronized" : "unsynchronized",
    /* The server may report null (mode left untouched); fall back to the
     * default rather than inventing a mode the node may not be in. */
    shutterMode: serverPreview.config.shutter_mode ?? "rolling",
    color: serverPreview.config.prefer_jpeg ? "color" : "gray",
    resolution: serverPreview.config.resolution as PreviewResolution,
    fpsCap: serverPreview.config.capture_fps,
    jpegQuality: serverPreview.config.jpeg_quality,
    exposureLines: serverPreview.config.exposure_lines,
    gain: serverPreview.config.gain,
    whiteBalance: (Object.keys(WHITE_BALANCE_CODE) as WhiteBalanceMode[]).find((key) => WHITE_BALANCE_CODE[key] === serverPreview.config.white_balance) ?? "auto",
    brightness: serverPreview.config.brightness,
    contrast: serverPreview.config.contrast,
    saturation: serverPreview.config.saturation,
    sharpness: serverPreview.config.sharpness,
  } : null;
  const applied = serverApplied ?? localApplied;
  const [applying, setApplying] = useState(false);
  const [settlingSession, setSettlingSession] = useState<number | null>(null);

  const [applyError, setApplyError] = useState("");
  const operationRef = useRef(0);

  useEffect(() => {
    try {
      const stored = localStorage.getItem(CAMERA_SETTINGS_KEY);
      if (stored) {
        const settings = validCameraSettings(JSON.parse(stored));
        if (settings) setDraft(settings);
      }
    } catch {
      // A corrupt preference should never prevent the camera page opening.
    }
    setSettingsLoaded(true);
  }, []);

  useEffect(() => {
    if (settingsLoaded) {
      localStorage.setItem(CAMERA_SETTINGS_KEY, JSON.stringify(draft));
    }
  }, [draft, settingsLoaded]);

  useEffect(() => () => {
    operationRef.current++;
    // CameraTile aborts its HTTP pulls on unmount, but the backend deliberately
    // keeps the already-open DirectShow graphs warm. Windows can strand the
    // ESP32-S3 bulk endpoint when a graph is closed and immediately reopened;
    // navigation must not turn into a physical camera restart. The explicit
    // Stop button still tears every graph down through stopCameraPreviews().
  }, []);

  /* Live sensor tuning: while a preview is running, push exposure/gain/white
   * balance straight to the sensor instead of waiting for Apply. Going through
   * the full reconfigure restarts the preview session, which is what made
   * slider changes feel slow. Resolution and transport still need Apply. */
  const tuningKey = [
    draft.jpegQuality,
    draft.exposureLines,
    draft.gain,
    draft.whiteBalance,
    draft.brightness,
    draft.contrast,
    draft.saturation,
    draft.sharpness,
  ].join(":");
  const appliedRef = useRef<unknown>(applied);
  appliedRef.current = applied ?? (trackingRunning || null);
  /* One scope serializes the tunes in send order, so an older slider value
   * can never land after a newer one; failures stay visible until the next
   * success. The server pushes the sensor readback (camera_tuning_state). */
  const liveTune = useMutation({ mutationFn: api.tuneCameras, scope: { id: "camera-live-tune" } });
  /* Only a slider change tunes: opening the page must not push this browser's
   * stored draft over what the cameras already run (autotune, tracking page). */
  const sentKey = useRef<string | null>(null);
  const touched = useRef(false); // operator moved a tuning slider this visit
  const tuningState = useQuery({ queryKey: ["camera-tuning-state"], queryFn: api.cameraTuningState, staleTime: Infinity });
  // The firmware clamps exposure to VTS-4; slider travel past it does nothing.
  const maxExposure = Math.min(1200, ...(tuningState.data ?? []).map((n) => n.max_exposure_rows ?? 1200));
  useEffect(() => {
    if (!settingsLoaded) return;
    if (sentKey.current === null) { sentKey.current = tuningKey; return; }
    if (sentKey.current === tuningKey) return;
    touched.current = true;
    if (!appliedRef.current) return;
    sentKey.current = tuningKey;
    const timer = setTimeout(() => {
      // Re-check at dispatch: the preview may have stopped during the debounce.
      if (!appliedRef.current) return;
      liveTune.mutate({
          jpeg_quality: draft.jpegQuality,
          exposure_lines: draft.exposureLines,
          gain: draft.gain,
          white_balance: WHITE_BALANCE_CODE[draft.whiteBalance],
          brightness: draft.brightness,
          contrast: draft.contrast,
          saturation: draft.saturation,
          sharpness: draft.sharpness,
          node_tuning: nodeTuning, // per-camera overrides win over the shared sliders
        });
      /* Debounce so dragging a slider sends one command, not one per pixel. */
    }, 180);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tuningKey, settingsLoaded]);

  function setTransport(transport: CameraTransport) {
    setDraft((current) => normalizePreviewConfig({ ...current, transport }));
  }
  function setColor(color: ColorMode) {
    setDraft((current) => normalizePreviewConfig({ ...current, color }));
  }
  function setTiming(timing: CaptureTiming) {
    setDraft((current) => normalizePreviewConfig({ ...current, timing }));
  }

  async function applyPreview() {
    if (running && !dirty) return;
    const operation = ++operationRef.current;
    setApplying(true);
    setApplyError("");
    const next = normalizePreviewConfig(draft);
    setDraft(next);
    try {
      const { session } = await api.startCameraSession({
        prefer_jpeg: next.color === "color",
        resolution: next.resolution,
        transport: next.transport,
        synchronized: next.timing === "synchronized",
        shutter_mode: next.shutterMode,
        capture_fps: next.fpsCap,
        jpeg_quality: next.jpegQuality,
        // -1 = keep what each camera holds: Start must not flatten per-camera tuning
        // with this browser's saved sliders. Only values the operator moved are sent.
        exposure_lines: touched.current ? next.exposureLines : -1,
        gain: touched.current ? next.gain : -1,
        node_tuning: touched.current ? nodeTuning : undefined,
        white_balance: WHITE_BALANCE_CODE[next.whiteBalance],
        brightness: next.brightness,
        contrast: next.contrast,
        saturation: next.saturation,
        sharpness: next.sharpness,
      });
      if (operation !== operationRef.current) return;
      setApplied({ ...next, session });
      /* configure returns once the nodes accept the profile - 117-725 ms
       * measured - but the sensor reinitialises behind that and the first
       * frame does not land for another 3-4 s, occasionally much longer. The
       * page used to look idle and correct during that window, which reads as
       * stale or broken. Mark the session as settling; the tiles clear it by
       * reporting their first frame. */
      setSettlingSession(session);
      /* ponytail: cleared on a timer rather than by the tiles reporting their
       * first frame. Threading a callback into a memo()'d tile would churn its
       * props on every render and cost more than the banner is worth; the
       * tiles already show their own per-node state underneath. 6 s covers the
       * 3-4 s reinit measured, with headroom. */
      window.setTimeout(() => {
        setSettlingSession((current) => (current === session ? null : current));
      }, 6000);
    } catch (error: unknown) {
      if (operation === operationRef.current) setApplyError(errorMessage(error));
    } finally {
      if (operation === operationRef.current) setApplying(false);
    }
  }

  async function stopPreview() {
    operationRef.current++;
    setApplying(false);
    setApplied(null);
    await api.stopCameraPreviews().catch(() => undefined);
  }

  const running = applied !== null;
  const selected = applied ?? draft;
  /* Only stream-shape changes need Apply. Sensor tuning is pushed live, so
   * excluding those fields keeps the button from lighting up for a slider
   * that has already taken effect. */
  const TUNING_FIELDS = new Set([
    "jpegQuality",
    "exposureLines",
    "gain",
    "whiteBalance",
    "brightness",
    "contrast",
    "saturation",
    "sharpness",
  ]);
  const structural = (value: PreviewConfig | AppliedPreviewConfig) =>
    JSON.stringify(
      Object.fromEntries(
        Object.entries(value as unknown as Record<string, unknown>).filter(
          ([key]) => key !== "session" && !TUNING_FIELDS.has(key),
        ),
      ),
    );
  const dirty = applied !== null && structural(draft) !== structural(applied);
  const synchronized = selected.timing === "synchronized";
  const preferJpeg = selected.color === "color";
  const usbGray = draft.color === "gray";
  const selectableMaxFps = previewMaxFps(draft);
  const routeDescription = `${
    selected.timing === "synchronized"
      ? `Synchronized capture, ${selected.shutterMode === "frex" ? "FREX global shutter" : "rolling shutter"}. `
      : "Free-running capture. "
  }UDP preview displays complete recent frames; missing or late fragments discard a frame.`;

  return (
    <div className="space-y-4">
      <PageHeader title="Camera" description="Configure the capture path, then start all previews together. Each camera badge shows the delivered FPS." />
      <Card className="p-4">
        <div className="mb-3 flex items-end gap-3">
          {/* View first: Video streams JPEG previews, Detect runs the on-node detector (dots only). */}
          <div className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">View</span>
            {/* Locked while something runs, but the chosen mode must still read as selected:
                lock the other option only, not the whole group. */}
            <Segmented label="Camera view" value={view}
              options={[{ value: "video", label: "Video", disabled: view !== "video" && (detectToggle.isPending || trackingRunning), title: trackingRunning ? "Stop detection first" : undefined },
                { value: "detect", label: "Detect", disabled: view !== "detect" && (applying || running), title: running ? "Stop previews first" : undefined }]}
              onChange={(v) => setView(v as "video" | "detect")} />
          </div>
          {/* Pinned top-right: options appearing in the settings row (Shutter) must not move or wrap it. */}
          <div className="ml-auto flex shrink-0 gap-2">
            {view === "detect" ? <Button disabled={detectToggle.isPending || trackingRunning} onClick={() => detectToggle.mutate(true)}>
              {detectToggle.isPending ? <LoaderCircle className="animate-spin" /> : <Play />}
              {detectToggle.isPending ? "Starting…" : trackingRunning ? "Detecting" : "Start detection"}
            </Button> : <Button disabled={applying || (running && !dirty)} onClick={() => void applyPreview()}>
              {applying ? <LoaderCircle className="animate-spin" /> : <Play />}
              {applying ? "Applying…" : running ? "Apply settings" : "Start previews"}
            </Button>}
            <Button variant="destructive" disabled={view === "detect" ? !trackingRunning || detectToggle.isPending : !running}
              onClick={() => view === "detect" ? detectToggle.mutate(false) : void stopPreview()}>
              <Square />
              Stop
            </Button>
          </div>
        </div>
        <div className="flex flex-wrap items-end gap-3">
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Capture timing</span>
            <Segmented label="Capture timing" value={draft.timing} onChange={(value) => setTiming(value as CaptureTiming)}
              options={[{ value: "unsynchronized", label: "Free-running" }, { value: "synchronized", label: "Synchronized" }]} />
          </label>
          {draft.timing === "synchronized" && (
            <label className="space-y-1.5">
              <span className="block text-xs font-medium text-muted-foreground">Shutter</span>
              <Segmented label="Synchronized-capture shutter" value={draft.shutterMode} onChange={(value) => setDraft({ ...draft, shutterMode: value as ShutterMode })}
                options={[{ value: "rolling", label: "Rolling", title: "Recommended" }, { value: "frex", label: "FREX (global)" }]} />
            </label>
          )}
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Transport</span>
            <Segmented label="Camera transport" value={draft.transport} onChange={(value) => setTransport(value as CameraTransport)}
              options={[{ value: "udp", label: "Wi-Fi UDP" }]} />
          </label>
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Color</span>
            <Segmented label="Pixel format" value={draft.color} onChange={(value) => setColor(value as ColorMode)}
              options={[{ value: "color", label: "MJPEG", disabled: draft.transport === "wifi" }, { value: "gray", label: "Grayscale", disabled: draft.timing === "synchronized", title: "Diagnostic" }]} />
          </label>
          <label className="flex flex-col gap-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Resolution</span>
            <Select
              value={draft.resolution}
              onValueChange={(value) => value && setDraft((current) => normalizePreviewConfig({ ...current, resolution: value as PreviewResolution }))}
            >
              <SelectTrigger className="w-[170px]" title="Capture resolution">
                <SelectValue>
                  {draft.resolution === "qvga"
                    ? "320×240 (QVGA)"
                    : draft.resolution === "vga"
                      ? "640×480 (VGA)"
                      : draft.resolution === "hd"
                        ? "1280×720 (HD)"
                        : draft.resolution === "sxga" ? "1280x1024 (SXGA)" : "1920×1080 (FHD)"}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="qvga">320×240 (QVGA)</SelectItem>
                <SelectItem value="vga" disabled={usbGray}>640×480 (VGA)</SelectItem>
                <SelectItem value="hd" disabled={usbGray}>1280×720 (HD)</SelectItem>
                <SelectItem value="sxga" disabled={usbGray}>1280x1024 (SXGA)</SelectItem>
                <SelectItem value="fhd" disabled={usbGray}>1920×1080 (FHD)</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <div>
            <CadenceSelect
              labelExtra={<TrackingLimitTooltip />}
              value={draft.fpsCap}
              resolution={draft.resolution}
              maximum={selectableMaxFps}
              autoLabel={draft.timing === "synchronized"
                ? draft.resolution === "qvga" ? "Auto · 60 FPS (validated max)" : "Auto · 60 Hz cadence (drop late)"
                : "Auto · max (120 FPS ceiling)"}
              onChange={(fps) => setDraft((current) => normalizePreviewConfig({ ...current, fpsCap: fps }))}
            />
          </div>
        </div>
        {/* Start failures come back as tracking.last_error with running=false; show them outside the running-only block. */}
        {view === "detect" && !trackingRunning && !detectToggle.isPending && (detectToggle.error || system.data?.tracking?.last_error) && (
          <p role="alert" className="mt-3 line-clamp-3 text-xs text-destructive">Detection did not start: {detectToggle.error instanceof Error ? detectToggle.error.message : system.data?.tracking?.last_error}</p>
        )}
        {view === "detect" && <div className="mt-3 flex flex-wrap items-end gap-4">
          <SliderField className="w-44" label="Min blob" unit="px" min={1} max={64} value={minArea} onChange={setMinArea} />
          <SliderField className="w-40" label="Threshold" min={60} max={250} value={threshold} onChange={setThreshold} />
          <span className="text-xs text-muted-foreground">Lower Min blob catches far markers. {trackingRunning ? "Restart detection to apply." : "Applied when detection starts."} Exposure/gain below apply live.</span>
        </div>}
        {trackingRunning && <div className="mt-3 space-y-2">
          <p className="text-xs text-muted-foreground">Each camera's on-board detector output, labelled with blob area. Counted: blobs of at least the Min blob size at brightness at or above Threshold, at least 4 px from the frame edge.</p>
          <DetectionView nodeIds={cams.map((c) => c.node_id!).filter((id) => id != null)} />
        </div>}
        <div className="mt-3">
          <RecordToggle source="preview" />
        </div>

        <details className="mt-4 rounded-lg border border-border/70 bg-muted/20 p-3" open>
          <summary className="cursor-pointer select-none text-sm font-medium">
            Sensor tuning
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              shared by preview and tracking; persisted on every node
            </span>
          </summary>
          {/* Exposure/Gain carry a pill + value box: a half-width row of their own,
              then the six plain controls as one even row. */}
          <div className="mt-3 grid gap-x-6 gap-y-4 sm:grid-cols-2 xl:grid-cols-6 xl:[&>*:nth-child(-n+2)]:col-span-3">
            <SliderField label="Exposure" unit="rows" value={draft.exposureLines} min={1} max={maxExposure}
              auto={draft.exposureLines < 0}
              onAutoChange={(auto) => setDraft((current) => ({ ...current, exposureLines: auto ? -1 : (current.exposureLines > 0 ? current.exposureLines : 120) }))}
              onChange={(exposureLines) => setDraft((current) => ({ ...current, exposureLines }))} />
            <SliderField label="Gain" hint="1×–64×" value={draft.gain} min={0} max={64}
              auto={draft.gain < 0}
              onAutoChange={(auto) => setDraft((current) => ({ ...current, gain: auto ? -1 : (current.gain >= 0 ? current.gain : 8) }))}
              onChange={(gain) => setDraft((current) => ({ ...current, gain }))} />
            <label className="min-w-36 space-y-1">
              <span className="flex h-6 items-center text-xs font-medium text-muted-foreground">White balance</span>
              <NativeSelect className="h-7 w-full text-xs" value={draft.whiteBalance}
                onChange={(event) => setDraft((current) => ({ ...current, whiteBalance: event.target.value as WhiteBalanceMode }))}>
                <option value="auto">Auto</option>
                <option value="sunny">Sunny</option>
                <option value="cloudy">Cloudy</option>
                <option value="office">Office</option>
                <option value="home">Home</option>
                <option value="off">Disabled</option>
              </NativeSelect>
            </label>
            <SliderField label="JPEG quality" hint="0 best" value={draft.jpegQuality} min={0} max={63}
              onChange={(jpegQuality) => setDraft((current) => ({ ...current, jpegQuality }))} />
            <SliderField label="Brightness" value={draft.brightness} min={-3} max={3}
              onChange={(brightness) => setDraft((current) => ({ ...current, brightness }))} />
            <SliderField label="Contrast" value={draft.contrast} min={-3} max={3}
              onChange={(contrast) => setDraft((current) => ({ ...current, contrast }))} />
            <SliderField label="Saturation" value={draft.saturation} min={-4} max={4}
              onChange={(saturation) => setDraft((current) => ({ ...current, saturation }))} />
            <SliderField label="Sharpness" value={draft.sharpness} min={-3} max={3}
              onChange={(sharpness) => setDraft((current) => ({ ...current, sharpness }))} />
          </div>
          <p className="mt-3 text-xs text-muted-foreground">
            Manual exposure is in sensor row periods; gain is the OV5640 1×–64× control.
            Tracking ignores JPEG quality and color balance but uses the same exposure, gain,
            brightness, contrast, and sharpness profile. Lower JPEG quality numbers
            produce larger, higher-quality frames. Larger frames can reduce delivered
            FPS when network bandwidth is limited.
          </p>
          <div className="mt-4 border-t border-border/60 pt-3">
            <PerCameraTuning
              nodeIds={nodes
                .map((n) => n.node_id)
                .filter((id): id is number => id != null)
                .sort((a, b) => a - b)}
              value={nodeTuning}
              onChange={setNodeTuning}
            />
          </div>
        </details>
        <div className="mt-3 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <Badge variant={running || trackingRunning ? "default" : "secondary"}>
            {running ? "Previews running" : trackingRunning ? "Detecting" : "Stopped"}
          </Badge>
          {dirty && <Badge variant="outline">Pending changes</Badge>}
          {liveTune.isPending && <Badge variant="outline">Tuning…</Badge>}
          {liveTune.isError && <Badge variant="destructive" title={String(liveTune.error)}>Tuning not applied</Badge>}
          {applyError && <span role="alert" className="text-destructive">Could not apply: {applyError}</span>}
          {settlingSession !== null && !applyError && (
            <span className="text-amber-400">
              Sensors reinitialising — first frames take a few seconds
            </span>
          )}
          <span>{routeDescription}</span>
          {draft.timing === "synchronized" && draft.resolution === "qvga" && (draft.fpsCap === 0 || draft.fpsCap > 50) && (
            <span className="text-amber-300">
              Turbo preview uses a centered sensor ROI for real cadence; use 50 FPS or below for full-field calibration geometry.
            </span>
          )}
          <span>
            {draft.timing === "synchronized"
              ? "Experimental synchronized QVGA capture uses UDP. Higher cadence can increase loss or invalid frames; measure exposure timing independently."
              : "Free-running preview uses full-field geometry over UDP. Max requests up to 120 FPS for JPEG or 5 FPS for exact QVGA grayscale; sensor speed and network load determine delivered FPS."}
          </span>
        </div>
      </Card>
            {cams.length === 0 ? (
        <div className="rounded-lg border border-border p-8 text-center text-muted-foreground">
          No camera nodes yet — waiting for discovery…
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {cams.map((node, index) => (
            <CameraTile
              key={`${stableNodeIdentity(node)}:${applied?.session ?? 0}`}
              nodeKey={node.ip_address ?? node.port}
              port={node.port}
              ip={node.ip_address}
              role={node.role}
              nodeId={node.node_id}
              startupOrder={index}
              connection={node.connection}
              active={running}
              session={applied?.session ?? 0}
              transportPreference={selected.transport}
              synchronized={synchronized}
              syncValid={selected.transport === "udp" || node.sync_valid || node.role === "MASTER"}
              preferJpeg={preferJpeg}
              resolution={selected.resolution}
              fpsCap={selected.fpsCap}
            />
          ))}
        </div>
      )}
    </div>
  );
}
