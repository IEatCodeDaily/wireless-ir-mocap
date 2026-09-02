"use client";

import { memo, useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "@/lib/store";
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
import { Usb, Wifi, Lightbulb, Play, Square, Info } from "lucide-react";

type ColorMode = "gray" | "color";
type CaptureTiming = "unsynchronized" | "synchronized";
type PreviewResolution = "qvga" | "vga" | "hd" | "fhd";
type WhiteBalanceMode = "auto" | "sunny" | "cloudy" | "office" | "home" | "off";

interface PreviewConfig {
  transport: CameraTransport;
  timing: CaptureTiming;
  color: ColorMode;
  resolution: PreviewResolution;
  fpsCap: number;
  jpegQuality: number;
  exposureLines: number;
  gain: number;
  whiteBalance: WhiteBalanceMode;
  brightness: number;
  contrast: number;
  saturation: number;
  sharpness: number;
}

interface AppliedPreviewConfig extends PreviewConfig {
  session: number;
}

const CAMERA_SETTINGS_KEY = "ftmcs.camera.settings.v6";
const DEFAULT_CAMERA_SETTINGS: PreviewConfig = {
  // Try native OTG/UVC first, but remain usable when only UART control is
  // connected by falling back immediately to TCP raw grayscale.
  transport: "auto",
  timing: "unsynchronized",
  color: "gray",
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

const MJPEG_CAPTURE_FPS: Record<PreviewResolution, readonly number[]> = {
  qvga: [120, 100, 90, 60, 50, 30, 25, 20, 15, 10, 5],
  vga: [90, 60, 50, 30, 25, 20, 15, 10, 5],
  hd: [60, 50, 30, 25, 20, 15, 10, 5],
  fhd: [30, 25, 20, 15, 10, 5],
};

function previewMaxFps(settings: PreviewConfig) {
  const descriptorMax = ({ qvga: 120, vga: 90, hd: 60, fhd: 30 } as const)[settings.resolution];
  const transportMax = settings.transport === "udp"
    ? 120
    : settings.color === "color"
    ? descriptorMax
    : settings.transport === "usb" || (settings.transport === "auto" && settings.resolution === "qvga")
      ? 6
      : 30;
  const synchronizedMax = settings.resolution === "qvga" ? 120 : 60;
  return settings.timing === "synchronized"
    ? Math.min(synchronizedMax, transportMax)
    : transportMax;
}

function normalizePreviewConfig(settings: PreviewConfig): PreviewConfig {
  const next = { ...settings };
  if (next.transport === "udp") {
    next.timing = "synchronized";
    next.color = "color";
    next.resolution = "qvga";
  }
  if (next.transport === "wifi" && next.color === "color") next.color = "gray";
  if (next.transport === "usb" && next.color === "gray") next.resolution = "qvga";
  if (next.timing === "synchronized") {
    /* FREX controls the physical shutter. Leaving exposure, gain, or white
     * balance automatic makes those loops fight the externally triggered
     * cadence and visibly pump brightness/color. These are deterministic
     * starting values and remain fully editable in Sensor tuning. */
    if (next.exposureLines < 0) next.exposureLines = 256;
    if (next.gain < 0) next.gain = 16;
    if (next.whiteBalance === "auto") next.whiteBalance = "office";
  }
  const maximum = previewMaxFps(next);
  if (next.fpsCap > maximum) next.fpsCap = maximum;
  if (next.transport !== "udp" && next.timing === "synchronized" && next.color === "color" && next.fpsCap > 0) {
    next.fpsCap = MJPEG_CAPTURE_FPS[next.resolution].find((fps) => fps <= next.fpsCap) ?? 5;
  }
  return next;
}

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
        <span className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1 tabular-nums">
          <span>Synced QVGA qualified cadence</span><span>60 Hz</span>
          <span>Synced QVGA lab ceiling</span><span>120 Hz*</span>
          <span>3-node UDP valid display</span><span>~40–60 FPS</span>
          <span>VGA valid USB source</span><span>~4–5 FPS</span>
          <span>HD on installed OV5640</span><span>unavailable</span>
          <span>FHD valid USB source</span><span>~0.5 FPS</span>
          <span>Exact Y8 tracking</span><span>63–68 Hz</span>
          <span>Y8 centroid scan</span><span>~6 ms</span>
        </span>
        <span className="mt-2 block text-muted-foreground">
          Camera values are measured decoded-frame rates, not merely UVC negotiation values.
          QVGA Max now selects the integrity-qualified 60 Hz profile on every installed module.
          *90/100/120 remain explicit lab sweeps: capture timing can reach 120 Hz, but one
          installed module produced invalid JPEG entropy at 120 Hz, so those rates are not an
          automatic reliability claim.
          HD is disabled because the installed OV5640 currently times out after configuration.
          Tracking consumes native 320×240 Y8 and scans every pixel; it does not encode,
          decode, transmit, or downsample JPEG. UDP sends without ACK/retry and drops busy or
          incomplete frames, so displayed FPS can be lower than the synchronized sensor cadence.
        </span>
      </span>
    </span>
  );
}

function validCameraSettings(value: unknown): PreviewConfig | null {
  if (!value || typeof value !== "object") return null;
  const candidate = { ...DEFAULT_CAMERA_SETTINGS, ...(value as Partial<PreviewConfig>) };
  if (!(["auto", "usb", "wifi", "udp"] as unknown[]).includes(candidate.transport)) return null;
  if (!(["unsynchronized", "synchronized"] as unknown[]).includes(candidate.timing)) {
    candidate.timing = "unsynchronized";
  }
  if (!(["gray", "color"] as unknown[]).includes(candidate.color)) return null;
  if (!(["qvga", "vga", "hd", "fhd"] as unknown[]).includes(candidate.resolution)) return null;
  if (![0, 5, 6, 10, 15, 20, 25, 30, 50, 60, 90, 100, 120].includes(candidate.fpsCap ?? -1)) return null;
  if (!Number.isInteger(candidate.jpegQuality) || candidate.jpegQuality < 0 || candidate.jpegQuality > 63) return null;
  if (!Number.isInteger(candidate.exposureLines) || (candidate.exposureLines !== -1 && (candidate.exposureLines < 1 || candidate.exposureLines > 1200))) return null;
  if (!Number.isInteger(candidate.gain) || (candidate.gain !== -1 && (candidate.gain < 0 || candidate.gain > 64))) return null;
  if (!( ["auto", "sunny", "cloudy", "office", "home", "off"] as unknown[]).includes(candidate.whiteBalance)) return null;
  if (candidate.brightness < -3 || candidate.brightness > 3 ||
      candidate.contrast < -3 || candidate.contrast > 3 ||
      candidate.saturation < -4 || candidate.saturation > 4 ||
      candidate.sharpness < -3 || candidate.sharpness > 3) return null;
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
  const [format, setFormat] = useState<"jpeg" | "gray" | null>(null);
  const [transport, setTransport] = useState<"usb" | "tcp" | "udp" | null>(null);
  const [fps, setFps] = useState(0);
  const [sourceFps, setSourceFps] = useState(0);
  const [sourceReplaced, setSourceReplaced] = useState(0);
  const [dimensions, setDimensions] = useState("");
  const [captureOffset, setCaptureOffset] = useState<number | null>(null);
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
      setFormat(frame.format);
      setTransport(frame.transport);
      setDimensions(`${frame.width}×${frame.height}`);
      setCaptureOffset(frame.tickUs > 0 ? frame.captureUs - frame.tickUs : null);
      if (!sourceStartedArrivalUs || frame.sourceSequence <= sourceStartedSequence) {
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
      setSourceReplaced(frame.sourceReplaced - sourceStartedReplaced);
      lastSuccessAt = performance.now();
      setErr("");
      recordFrame();
    }

    async function loop() {
      /* Windows Frame Server can deadlock when several DirectShow graphs are
       * constructed in the same scheduler tick. Stagger only the cold opens;
       * once acquired, all camera pipes continue producing concurrently. */
      if (startupOrder > 0) {
        await new Promise<void>((resolve) => {
          retryTimer = setTimeout(resolve, startupOrder * 750);
        });
        if (!mounted) return;
      }
      while (mounted) {
        try {
          const frameStarted = performance.now();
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
          );
          if (!mounted) return;
          await drawFrame(frame);
          if (!mounted) return;
          if (fpsCap > 0) {
            const remaining = 1000 / fpsCap - (performance.now() - frameStarted);
            if (remaining > 0) {
              await new Promise<void>((resolve) => {
                retryTimer = setTimeout(resolve, remaining);
              });
            }
          }
        } catch (error: unknown) {
          if (!mounted) return;
          setErr(errorMessage(error));
          if (lastSuccessAt && performance.now() - lastSuccessAt > 1500) {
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
            <Badge variant="outline" className="text-[10px] tabular-nums">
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
              ? "no stream (connect native USB, or enable TCP grayscale)"
              : err}
          </span>
        ) : !format ? (
          <span className="text-xs text-muted-foreground">
            {transportPreference === "udp"
              ? "waiting for synchronized UDP MJPEG…"
              : transportPreference === "wifi"
              ? "connecting to Wi-Fi grayscale…"
              : transportPreference === "auto"
                ? "trying USB UVC first…"
                : "opening USB UVC…"}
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

function TuningRange({
  label,
  value,
  min,
  max,
  onChange,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  onChange: (value: number) => void;
}) {
  return (
    <label className="min-w-36 space-y-1.5">
      <span className="flex justify-between gap-3 text-xs font-medium text-muted-foreground">
        <span>{label}</span><span className="tabular-nums text-foreground">{value}</span>
      </span>
      <input
        className="h-2 w-full cursor-pointer accent-primary"
        type="range"
        min={min}
        max={max}
        step={1}
        value={value}
        onChange={(event) => onChange(Number(event.target.value))}
      />
    </label>
  );
}

export default function CameraPage() {
  const nodes = useStore((s) => s.nodes);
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
  const [applied, setApplied] = useState<AppliedPreviewConfig | null>(null);
  const [applying, setApplying] = useState(false);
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

  function setTransport(transport: CameraTransport) {
    setDraft((current) => {
      const next = { ...current, transport };
      if (transport === "udp") {
        next.timing = "synchronized";
        next.color = "color";
        next.resolution = "qvga";
        next.fpsCap = 0;
      }
      if (transport === "wifi" && next.color === "color") next.color = "gray";
      if (transport === "usb" && next.color === "gray") next.resolution = "qvga";
      return normalizePreviewConfig(next);
    });
  }

  function setColor(color: ColorMode) {
    setDraft((current) => {
      const next = { ...current, color };
      if (color === "gray" && next.transport === "udp") next.transport = "wifi";
      if (color === "color" && next.transport === "wifi") next.transport = "usb";
      if (color === "gray" && next.transport === "usb") next.resolution = "qvga";
      return normalizePreviewConfig(next);
    });
  }

  function setTiming(timing: CaptureTiming) {
    setDraft((current) => normalizePreviewConfig(timing === "synchronized"
      ? {
          ...current,
          timing,
          transport: "usb",
          color: "color",
          resolution: "qvga",
          fpsCap: 0,
        }
      : {
          ...current,
          timing,
          transport: current.transport === "udp" ? "usb" : current.transport,
        }));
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
        capture_fps: next.fpsCap,
        jpeg_quality: next.jpegQuality,
        exposure_lines: next.exposureLines,
        gain: next.gain,
        white_balance: WHITE_BALANCE_CODE[next.whiteBalance],
        brightness: next.brightness,
        contrast: next.contrast,
        saturation: next.saturation,
        sharpness: next.sharpness,
      });
      if (operation !== operationRef.current) return;
      setApplied({ ...next, session });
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
  const dirty = applied !== null && JSON.stringify(draft) !== JSON.stringify(
    Object.fromEntries(Object.entries(applied).filter(([key]) => key !== "session")),
  );
  const synchronized = selected.timing === "synchronized";
  const preferJpeg = selected.color === "color";
  const usbGray = draft.transport === "usb" && draft.color === "gray";
  const selectableMaxFps = previewMaxFps(draft);
  const routeDescription = `${selected.timing === "synchronized" ? "Experimental globally aligned FREX exposure ticks. " : "Free-running capture. "}${
    selected.transport === "udp"
      ? "Lossy UDP MJPEG publishes only fully reassembled synchronized frames; missing fragments drop the whole frame."
      : selected.transport === "wifi"
      ? "Wi-Fi streams raw grayscale only."
      : selected.color === "color"
        ? "USB MJPEG is the high-FPS preview path."
        : selected.transport === "usb"
          ? "USB grayscale is QVGA at the Full-Speed USB limit."
          : selected.resolution === "qvga"
            ? "Auto tries USB grayscale first, then Wi-Fi grayscale."
            : "Auto uses Wi-Fi grayscale at this resolution."
  }`;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Camera</h1>
          <p className="text-sm text-muted-foreground">
            Configure the capture path here, then start all previews together. Opening this
            page no longer changes firmware modes. Each camera badge shows the actual delivered FPS.
          </p>
        </div>
      </div>
      <Card className="p-4">
        <div className="flex flex-wrap items-end gap-3">
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Capture timing</span>
            <Select value={draft.timing} onValueChange={(value) => value && setTiming(value as CaptureTiming)}>
              <SelectTrigger className="w-[180px]" title="Capture timing">
                <SelectValue>
                  {draft.timing === "synchronized" ? "Synchronized" : "Free-running"}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="unsynchronized">Unsynchronized</SelectItem>
                <SelectItem value="synchronized">Synchronized</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Transport</span>
            <Select value={draft.transport} onValueChange={(value) => value && setTransport(value as CameraTransport)}>
              <SelectTrigger className="w-[170px]" title="Camera transport">
                <SelectValue>
                  {draft.transport === "auto"
                    ? "Auto (USB first)"
                    : draft.transport === "usb"
                      ? "USB"
                      : draft.transport === "udp"
                        ? "Wi-Fi UDP (lossy)"
                        : "Wi-Fi TCP"}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="auto">Auto (USB first)</SelectItem>
                <SelectItem value="usb">USB</SelectItem>
                <SelectItem value="udp">Wi-Fi UDP (sync, lossy)</SelectItem>
                <SelectItem value="wifi">Wi-Fi TCP (gray)</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <label className="space-y-1.5">
            <span className="block text-xs font-medium text-muted-foreground">Color</span>
            <Select value={draft.color} onValueChange={(value) => value && setColor(value as ColorMode)}>
              <SelectTrigger className="w-[160px]" title="Pixel format">
                <SelectValue>{draft.color === "color" ? "MJPEG" : "Grayscale"}</SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="gray" disabled={draft.transport === "udp"}>Grayscale (diagnostic)</SelectItem>
                <SelectItem value="color" disabled={draft.transport === "wifi"}>MJPEG (high FPS)</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <label className="space-y-1.5">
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
                        : "1920×1080 (FHD)"}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="qvga">320×240 (QVGA)</SelectItem>
                <SelectItem value="vga" disabled={usbGray}>640×480 (VGA)</SelectItem>
                <SelectItem value="hd" disabled>1280×720 (HD · unavailable)</SelectItem>
                <SelectItem value="fhd" disabled={usbGray}>1920×1080 (FHD)</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <label className="space-y-1.5">
            <span className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
              Capture FPS
              <TrackingLimitTooltip />
            </span>
            <Select
              value={String(draft.fpsCap)}
              onValueChange={(value) => value && setDraft((current) => normalizePreviewConfig({ ...current, fpsCap: Number(value) }))}
            >
              <SelectTrigger className="w-[190px]" title="Capture or preview FPS ceiling">
                <SelectValue>
                  {draft.fpsCap === 0
                    ? draft.timing === "synchronized"
                      ? draft.resolution === "qvga" ? "60 FPS (validated max)" : "60 Hz cadence (drop late)"
                      : "Max (adaptive)"
                    : `${draft.fpsCap} FPS`}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="0">
                  {draft.timing === "synchronized"
                    ? draft.resolution === "qvga" ? "60 FPS (validated max)" : "60 Hz cadence (drop late)"
                    : "Max (adaptive)"}
                </SelectItem>
                <SelectItem value="120" disabled={selectableMaxFps < 120}>120 FPS (experimental · may corrupt)</SelectItem>
                <SelectItem value="100" disabled={selectableMaxFps < 100}>100 FPS (experimental)</SelectItem>
                <SelectItem value="90" disabled={selectableMaxFps < 90}>90 FPS (experimental)</SelectItem>
                <SelectItem value="60" disabled={selectableMaxFps < 60}>60 FPS (qualified turbo ROI)</SelectItem>
                <SelectItem value="50" disabled={selectableMaxFps < 50}>50 FPS</SelectItem>
                <SelectItem value="30" disabled={selectableMaxFps < 30}>30 FPS</SelectItem>
                <SelectItem value="25" disabled={selectableMaxFps < 25}>25 FPS</SelectItem>
                <SelectItem value="20" disabled={selectableMaxFps < 20}>20 FPS</SelectItem>
                <SelectItem value="15" disabled={selectableMaxFps < 15}>15 FPS</SelectItem>
                <SelectItem value="10" disabled={selectableMaxFps < 10}>10 FPS</SelectItem>
                <SelectItem value="6" disabled={selectableMaxFps < 6 || (draft.timing === "synchronized" && draft.color === "color")}>6 FPS</SelectItem>
                <SelectItem value="5" disabled={selectableMaxFps < 5}>5 FPS</SelectItem>
              </SelectContent>
            </Select>
          </label>
          <Button size="lg" disabled={applying || (running && !dirty)} onClick={() => void applyPreview()}>
            <Play />
            {applying ? "Applying…" : running ? "Apply settings" : "Start previews"}
          </Button>
          <Button size="lg" variant="outline" disabled={!running} onClick={() => void stopPreview()}>
            <Square />
            Stop
          </Button>
        </div>
        <details className="mt-4 rounded-lg border border-border/70 bg-muted/20 p-3" open>
          <summary className="cursor-pointer select-none text-sm font-medium">
            Sensor tuning
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              shared by preview and tracking; persisted on every node
            </span>
          </summary>
          <div className="mt-3 grid gap-4 sm:grid-cols-2 lg:grid-cols-4 xl:grid-cols-6">
            <TuningRange
              label="JPEG quality (lower is better)"
              value={draft.jpegQuality}
              min={0}
              max={63}
              onChange={(jpegQuality) => setDraft((current) => ({ ...current, jpegQuality }))}
            />
            <label className="space-y-1.5">
              <span className="block text-xs font-medium text-muted-foreground">Exposure</span>
              <div className="flex gap-2">
                <Select
                  value={draft.exposureLines < 0 ? "auto" : "manual"}
                  onValueChange={(value) => value && setDraft((current) => ({
                    ...current,
                    exposureLines: value === "auto" ? -1 : (current.exposureLines > 0 ? current.exposureLines : 120),
                  }))}
                >
                  <SelectTrigger className="w-24"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">Auto</SelectItem>
                    <SelectItem value="manual">Manual</SelectItem>
                  </SelectContent>
                </Select>
                {draft.exposureLines >= 0 && (
                  <input
                    aria-label="Manual exposure lines"
                    className="w-20 rounded-md border border-input bg-background px-2 text-sm"
                    type="number" min={1} max={1200} value={draft.exposureLines}
                    onChange={(event) => setDraft((current) => ({
                      ...current,
                      exposureLines: Math.min(1200, Math.max(1, Number(event.target.value))),
                    }))}
                  />
                )}
              </div>
            </label>
            <label className="space-y-1.5">
              <span className="block text-xs font-medium text-muted-foreground">Gain</span>
              <div className="flex gap-2">
                <Select
                  value={draft.gain < 0 ? "auto" : "manual"}
                  onValueChange={(value) => value && setDraft((current) => ({
                    ...current,
                    gain: value === "auto" ? -1 : (current.gain >= 0 ? current.gain : 8),
                  }))}
                >
                  <SelectTrigger className="w-24"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">Auto</SelectItem>
                    <SelectItem value="manual">Manual</SelectItem>
                  </SelectContent>
                </Select>
                {draft.gain >= 0 && (
                  <input
                    aria-label="Manual sensor gain"
                    className="w-20 rounded-md border border-input bg-background px-2 text-sm"
                    type="number" min={0} max={64} value={draft.gain}
                    onChange={(event) => setDraft((current) => ({
                      ...current,
                      gain: Math.min(64, Math.max(0, Number(event.target.value))),
                    }))}
                  />
                )}
              </div>
            </label>
            <label className="space-y-1.5">
              <span className="block text-xs font-medium text-muted-foreground">White balance</span>
              <Select
                value={draft.whiteBalance}
                onValueChange={(value) => value && setDraft((current) => ({
                  ...current,
                  whiteBalance: value as WhiteBalanceMode,
                }))}
              >
                <SelectTrigger className="w-32"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="auto">Auto</SelectItem>
                  <SelectItem value="sunny">Sunny</SelectItem>
                  <SelectItem value="cloudy">Cloudy</SelectItem>
                  <SelectItem value="office">Office</SelectItem>
                  <SelectItem value="home">Home</SelectItem>
                  <SelectItem value="off">Disabled</SelectItem>
                </SelectContent>
              </Select>
            </label>
            <TuningRange label="Brightness" value={draft.brightness} min={-3} max={3}
              onChange={(brightness) => setDraft((current) => ({ ...current, brightness }))} />
            <TuningRange label="Contrast" value={draft.contrast} min={-3} max={3}
              onChange={(contrast) => setDraft((current) => ({ ...current, contrast }))} />
            <TuningRange label="Saturation" value={draft.saturation} min={-4} max={4}
              onChange={(saturation) => setDraft((current) => ({ ...current, saturation }))} />
            <TuningRange label="Sharpness" value={draft.sharpness} min={-3} max={3}
              onChange={(sharpness) => setDraft((current) => ({ ...current, sharpness }))} />
          </div>
          <p className="mt-3 text-xs text-muted-foreground">
            Manual exposure is in sensor row periods; gain is the OV5640 1×–64× control.
            Tracking ignores JPEG quality and color balance but uses the same exposure, gain,
            brightness, contrast, and sharpness profile. For three-node UDP preview, JPEG quality
            35–50 is the practical throughput range; lower numbers create larger frames and can
            reduce displayed FPS without changing the synchronized capture cadence.
          </p>
        </details>
        <div className="mt-3 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <Badge variant={running ? "default" : "secondary"}>
            {running ? "Running" : "Stopped"}
          </Badge>
          {dirty && <Badge variant="outline">Pending changes</Badge>}
          {applyError && <span className="text-red-400">Could not apply: {applyError}</span>}
          <span>{routeDescription}</span>
          {draft.resolution === "qvga" && (draft.fpsCap === 0 || draft.fpsCap > 50) && (
            <span className="text-amber-300">
              Turbo preview uses a centered sensor ROI for real cadence; use 50 FPS or below for full-field calibration geometry.
            </span>
          )}
          <span>
            {draft.timing === "synchronized"
              ? draft.transport === "udp"
                ? "UDP Max uses the integrity-qualified 60 Hz QVGA cadence. Explicit 90–120 FPS choices are lab sweeps and may produce invalid JPEGs on individual modules. UDP uses MTU-safe fragments without ACK/retry and discards incomplete frames. Every commanded exposure emits a GPIO pulse."
                : "Synchronized QVGA Max uses the integrity-qualified 60 Hz cadence; explicit 90–120 FPS choices are lab sweeps. A busy camera drops that opportunity and takes the next absolute grid timestamp—late work is never queued. USB full-speed bandwidth may cap delivered MJPEG below the sensor cadence; every commanded exposure emits a GPIO pulse."
              : "“Max” entropy-qualifies the fastest sensor clock per node, then backs off automatically. USB bulk uses ACK/retry; full-frame UDP would not remove the sensor/encoder ceiling. Tracking telemetry already uses drop-tolerant UDP."}
          </span>
        </div>
      </Card>
      {cams.length === 0 ? (
        <div className="rounded-lg border border-border p-8 text-center text-muted-foreground">
          No camera nodes yet — waiting for discovery…
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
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
