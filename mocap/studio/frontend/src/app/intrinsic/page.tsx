"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Camera, Check, ExternalLink, LoaderCircle, Maximize2, Minus, Play, Plus, RotateCcw, Ruler, Save, Usb, Wifi, X } from "lucide-react";
import { cn } from "@/lib/utils";

type IntrinsicResult = Awaited<ReturnType<typeof api.solveIntrinsicCalibration>>;
type BusyAction = "start" | "record" | "solve" | "save" | null;
const MAX_RECORDED_VIEWS = 200;

function CheckerboardPattern({ cols, rows, className }: { cols: number; rows: number; className?: string }) {
  const squares = [];
  for (let row = 0; row < rows; row += 1) {
    for (let col = 0; col < cols; col += 1) {
      if ((row + col) % 2 === 0) {
        squares.push(<rect key={`${row}-${col}`} x={col} y={row} width={1} height={1} fill="#000" />);
      }
    }
  }

  return (
    <svg
      viewBox={`0 0 ${cols} ${rows}`}
      preserveAspectRatio="xMidYMid meet"
      shapeRendering="crispEdges"
      role="img"
      aria-label={`${cols} by ${rows} square checkerboard calibration pattern`}
      className={className}
    >
      <rect width={cols} height={rows} fill="#fff" />
      {squares}
      <rect x={0} y={0} width={cols} height={rows} fill="none" stroke="#000" strokeWidth={0.025} />
    </svg>
  );
}

function ConnectionTag({ connection }: { connection: string }) {
  const wifiOnly = connection === "wifi";
  return (
    <Badge variant="outline" className="gap-1 text-xs font-normal">
      {wifiOnly ? <Wifi className="h-3 w-3" /> : <Usb className="h-3 w-3" />}
      {connection === "both" ? "USB + Wi-Fi" : wifiOnly ? "Wi-Fi" : "USB"}
    </Badge>
  );
}

export default function IntrinsicPage() {
  const nodes = useStore((state) => state.nodes);
  const progress = useStore((state) => state.calibration);
  const [selected, setSelected] = useState("");
  const [cols, setCols] = useState(8);
  const [rows, setRows] = useState(6);
  const [squareMm, setSquareMm] = useState(30);
  const [resolution, setResolution] = useState("vga");
  const [transport, setTransport] = useState<"udp" | "usb">("udp");
  const [captureFps, setCaptureFps] = useState(15);
  const [targetFrames, setTargetFrames] = useState(20);
  const [hmirror, setHmirror] = useState(true);
  const [vflip, setVflip] = useState(true);
  const [jpegQuality, setJpegQuality] = useState(12);
  const [exposureLines, setExposureLines] = useState(300);
  const [gain, setGain] = useState(8);
  const [busy, setBusy] = useState<BusyAction>(null);
  const [localSession, setLocalSession] = useState<{ calibrationId: number; previewSession: number; targetFrames: number; routeKey: string } | null>(null);
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus, refetchInterval: 1000 });
  const serverSession = system.data?.intrinsic.find((item) => !selected || String(item.node_id) === selected);
  const session = localSession ?? (serverSession ? {
    calibrationId: serverSession.calibration_id,
    previewSession: serverSession.preview_session,
    targetFrames: serverSession.target_frames,
    routeKey: serverSession.key,
  } : null);
  const [localRecorded, setRecorded] = useState(0);
  const recorded = serverSession?.recorded ?? localRecorded;
  const [previewUrl, setPreviewUrl] = useState("");
  const [result, setResult] = useState<IntrinsicResult | null>(null);
  const [error, setError] = useState("");
  const blobUrlRef = useRef("");
  const patternHostRef = useRef<HTMLDivElement>(null);
  const [patternFullscreen, setPatternFullscreen] = useState(false);
  const [patternScale, setPatternScale] = useState(92);

  /* COM names can change when Windows re-enumerates JPEG vs grayscale UVC.
   * Keep the selection attached to the firmware node ID and resolve the
   * current route key for every preview request. */
  const onlineNodes = useMemo(() => nodes.filter((candidate) => candidate.online && candidate.node_id !== null), [nodes]);
  const node = nodes.find((candidate) => String(candidate.node_id) === selected);
  const locked = session !== null;
  const enoughFrames = session !== null && recorded >= session.targetFrames;
  const matchingProgress = (!session || progress?.calibration_id === undefined || progress.calibration_id === session.calibrationId)
    ? progress
    : null;
  const configValid = Boolean(
    node?.online
      && cols >= 3 && cols <= 20
      && rows >= 3 && rows <= 16
      && Number.isFinite(squareMm) && squareMm >= 1 && squareMm <= 500
      && targetFrames >= 8 && targetFrames <= 50
      && jpegQuality >= 0 && jpegQuality <= 30
      && (exposureLines === -1 || (exposureLines >= 1 && exposureLines <= 1200))
      && (gain === -1 || (gain >= 0 && gain <= 64)),
  );
  const squareCols = Math.max(1, cols + 1);
  const squareRows = Math.max(1, rows + 1);
  const boardWidthMm = squareCols * squareMm;
  const boardHeightMm = squareRows * squareMm;
  const patternUrl = `/pattern?cols=${squareCols}&rows=${squareRows}&square_mm=${encodeURIComponent(squareMm)}`;

  useEffect(() => {
    if (!selected && onlineNodes.length > 0) setSelected(String(onlineNodes[0].node_id));
  }, [onlineNodes, selected]);

  const swapBlob = useCallback((url: string) => {
    if (blobUrlRef.current && blobUrlRef.current !== url) URL.revokeObjectURL(blobUrlRef.current);
    blobUrlRef.current = url;
    setPreviewUrl(url);
  }, []);

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let controller: AbortController | null = null;
    if (!session || !selected || !node?.online) {
      swapBlob("");
      return;
    }

    const tick = async () => {
      if (cancelled) return;
      controller = new AbortController();
      try {
        const url = await api.frameUrl(
          node.port,
          "",
          session.previewSession,
          resolution !== "qvga",
          resolution,
          controller.signal,
        );
        if (cancelled) URL.revokeObjectURL(url);
        else swapBlob(url);
      } catch (reason) {
        if (!cancelled && !(reason instanceof DOMException && reason.name === "AbortError")) {
          fail(reason);
        }
        // A later pull retries transient camera/USB failures.
      }
      if (!cancelled) timer = setTimeout(tick, 750);
    };
    void tick();

    return () => {
      cancelled = true;
      controller?.abort();
      if (timer) clearTimeout(timer);
      if (blobUrlRef.current) URL.revokeObjectURL(blobUrlRef.current);
      blobUrlRef.current = "";
      setPreviewUrl("");
    };
  }, [node?.online, node?.port, session, swapBlob]);

  const fail = (reason: unknown) => setError(reason instanceof Error ? reason.message : String(reason));
  const run = async (action: Exclude<BusyAction, null>, operation: () => Promise<void>) => {
    setBusy(action);
    setError("");
    try { await operation(); } catch (reason) { fail(reason); } finally { setBusy(null); }
  };

  const start = () => run("start", async () => {
    if (!node) throw new Error("selected node is not currently available");
    const routeKey = node.port;
    const started = await api.startIntrinsicCalibration(routeKey, {
      cols,
      rows,
      square_size_mm: squareMm,
      resolution,
      transport,
      capture_fps: captureFps,
      target_frames: targetFrames,
      hmirror,
      vflip,
      jpeg_quality: jpegQuality,
      exposure_lines: exposureLines,
      gain,
    });
    setRecorded(0);
    setResult(null);
    setLocalSession({ calibrationId: started.calibration_id, previewSession: started.preview_session, targetFrames: started.target_frames, routeKey });
  });

  const record = () => session && run("record", async () => {
    const next = await api.recordIntrinsicFrame(session.routeKey, session.calibrationId);
    setRecorded(next.recorded);
    if (next.duplicate) setError("Duplicate frame ignored. Move the checkerboard to a new position, distance, or tilt.");
  });

  const solve = () => session && run("solve", async () => {
    setResult(await api.solveIntrinsicCalibration(session.routeKey, session.calibrationId, {
      cols,
      rows,
      square_size_mm: squareMm,
    }));
  });

  const save = () => session && result && run("save", async () => {
    setResult(await api.saveIntrinsicCalibration(session.routeKey, session.calibrationId));
  });

  const reset = () => session && run("start", async () => {
    await api.cancelIntrinsicCalibration(session.routeKey, session.calibrationId);
    setLocalSession(null);
    setRecorded(0);
    setResult(null);
  });

  useEffect(() => {
    const onFullscreenChange = () => setPatternFullscreen(document.fullscreenElement === patternHostRef.current);
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, []);

  const togglePatternFullscreen = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await patternHostRef.current?.requestFullscreen();
    } catch (reason) {
      fail(reason);
    }
  };
  const adjustPatternScale = (delta: number) => setPatternScale((value) => Math.max(35, Math.min(100, value + delta)));

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Intrinsic Calibration</h1>
          <p className="text-sm text-muted-foreground">Record diverse checkerboard views, solve the lens model, then persist and verify it in node NVS.</p>
        </div>
      </div>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2"><Ruler className="h-5 w-5" />1. Pattern and physical measurement</CardTitle>
        </CardHeader>
        <CardContent>
          <div className="grid gap-5 xl:grid-cols-[minmax(300px,0.7fr)_minmax(440px,1.3fr)]">
            <div className="space-y-4">
              <div className="rounded-lg border border-primary/25 bg-primary/5 p-4">
                <p className="text-sm font-medium">Measure one square edge with a ruler</p>
                <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                  Enter the physical black/white square size—not the whole board. This models the target correctly and keeps future pose estimates in real-world units.
                </p>
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div><Label htmlFor="intrinsic-cols">Inner corners across</Label><Input id="intrinsic-cols" type="number" min={3} max={20} value={cols} onChange={(event) => setCols(Number(event.target.value))} /></div>
                <div><Label htmlFor="intrinsic-rows">Inner corners down</Label><Input id="intrinsic-rows" type="number" min={3} max={16} value={rows} onChange={(event) => setRows(Number(event.target.value))} /></div>
                <div className="col-span-2"><Label htmlFor="intrinsic-square-mm">Measured square edge (mm)</Label><Input id="intrinsic-square-mm" type="number" min={1} max={500} step={0.1} value={squareMm} onChange={(event) => setSquareMm(Number(event.target.value))} /></div>
              </div>

              <div className="grid grid-cols-2 gap-2 rounded-lg border bg-muted/30 p-3 text-sm">
                <div><span className="block text-xs text-muted-foreground">Pattern</span><span className="font-mono font-medium">{squareCols} × {squareRows} squares</span></div>
                <div><span className="block text-xs text-muted-foreground">Measured board area</span><span className="font-mono font-medium">{Number.isFinite(boardWidthMm) ? boardWidthMm.toFixed(1) : "—"} × {Number.isFinite(boardHeightMm) ? boardHeightMm.toFixed(1) : "—"} mm</span></div>
              </div>

              <div className="flex flex-wrap gap-2">
                <Button type="button" variant="outline" onClick={togglePatternFullscreen}><Maximize2 className="mr-2 h-4 w-4" />Show fullscreen here</Button>
                <a href={patternUrl} target="_blank" rel="noreferrer" className={buttonVariants({ variant: "outline" })}><ExternalLink className="mr-2 h-4 w-4" />Open on second display</a>
              </div>
              <p className="text-xs text-muted-foreground">For a printed board, print at 100% scale and verify the square edge with a ruler. For a monitor, resize the pattern until the displayed square measures the value entered above.</p>
            </div>

            <div
              ref={patternHostRef}
              className={cn("relative flex flex-col overflow-hidden bg-neutral-800", patternFullscreen ? "h-screen rounded-none border-0 p-5" : "h-[320px] rounded-xl border p-4 sm:h-[420px]")}
            >
              <div className={cn("mb-3 flex flex-wrap items-center justify-between gap-3 text-white", !patternFullscreen && "hidden")}>
                <div>
                  <p className="font-medium">{squareCols} × {squareRows} squares · {squareMm} mm measured edge</p>
                  <p className="text-xs text-white/65">Move or tilt the camera between captures. Re-measure the square if you resize the display.</p>
                </div>
                <div className="flex flex-wrap items-center justify-end gap-2">
                  <span className="text-xs text-white/70">Display size</span>
                  <Button type="button" size="icon" variant="secondary" aria-label="Decrease pattern size" disabled={patternScale <= 35} onClick={() => adjustPatternScale(-5)}><Minus className="h-4 w-4" /></Button>
                  <input aria-label="Pattern display size" type="range" min={35} max={100} step={1} value={patternScale} onChange={(event) => setPatternScale(Number(event.target.value))} className="w-32 accent-white sm:w-44" />
                  <span className="w-10 text-right text-sm tabular-nums">{patternScale}%</span>
                  <Button type="button" size="icon" variant="secondary" aria-label="Increase pattern size" disabled={patternScale >= 100} onClick={() => adjustPatternScale(5)}><Plus className="h-4 w-4" /></Button>
                  <span className="ml-2 text-sm tabular-nums">{recorded} captured · {session?.targetFrames ?? targetFrames} minimum</span>
                  <Button disabled={!session || busy !== null} onClick={record}>{busy === "record" ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Camera className="mr-2 h-4 w-4" />}Record view</Button>
                  <Button type="button" size="icon" variant="secondary" aria-label="Exit fullscreen pattern" onClick={togglePatternFullscreen}><X className="h-4 w-4" /></Button>
                </div>
              </div>
              <div className="flex min-h-0 flex-1 items-center justify-center">
                <div className="flex items-center justify-center transition-[width,height]" style={{ width: `${patternScale}%`, height: `${patternScale}%` }}>
                  <CheckerboardPattern cols={squareCols} rows={squareRows} className="h-full w-full bg-white shadow-2xl" />
                </div>
              </div>
              {!patternFullscreen && <p className="mt-3 text-center text-xs text-white/65">This preview always matches the corner count above.</p>}
            </div>
          </div>
        </CardContent>
      </Card>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-2">
        <div className="space-y-4">
          <Card>
            <CardHeader><CardTitle>2. Camera setup</CardTitle></CardHeader>
            <CardContent className="space-y-4">
              <div>
                <Label>Camera node</Label>
                <Select value={selected} disabled={locked} onValueChange={(value: string | null) => value && setSelected(value)}>
                  <SelectTrigger><SelectValue placeholder="Select an online node…" /></SelectTrigger>
                  <SelectContent>{onlineNodes.map((item) => (
                    <SelectItem key={item.node_id} value={String(item.node_id)}>{item.port} · id {item.node_id ?? "?"} · {item.ip_address ?? "USB"}</SelectItem>
                  ))}</SelectContent>
                </Select>
                {node && <div className="mt-2"><ConnectionTag connection={node.connection} /></div>}
                {onlineNodes.length === 0 && <p className="mt-1 text-xs text-amber-500">No online nodes detected.</p>}
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div><Label htmlFor="intrinsic-view-count">Minimum diverse views</Label><Input id="intrinsic-view-count" disabled={locked} type="number" min={8} max={50} value={targetFrames} onChange={(event) => setTargetFrames(Number(event.target.value))} /><p className="mt-1 text-xs text-muted-foreground">You can capture up to {MAX_RECORDED_VIEWS}; solving unlocks after this minimum.</p></div>
                <div><Label>Resolution</Label><Select value={resolution} disabled={locked} onValueChange={(value: string | null) => value && setResolution(value)}><SelectTrigger><SelectValue /></SelectTrigger><SelectContent><SelectItem value="qvga">QVGA · 320×240</SelectItem><SelectItem value="vga">VGA · 640×480</SelectItem><SelectItem value="hd">HD · 1280×720</SelectItem><SelectItem value="fhd">FHD · 1920×1080</SelectItem></SelectContent></Select></div>
                <div><Label>Transport</Label><Select value={transport} disabled={locked} onValueChange={(value: string | null) => value && setTransport(value as "udp" | "usb")}><SelectTrigger><SelectValue /></SelectTrigger><SelectContent><SelectItem value="udp">Wi-Fi UDP</SelectItem><SelectItem value="usb">USB UVC</SelectItem></SelectContent></Select></div>
                <div><Label>Qualified FPS</Label><Input disabled={locked} type="number" min={1} max={120} value={captureFps} onChange={(event) => setCaptureFps(Number(event.target.value))} /></div>
                <div><Label>JPEG quality (0 best)</Label><Input disabled={locked} type="number" min={0} max={30} value={jpegQuality} onChange={(event) => setJpegQuality(Number(event.target.value))} /></div>
                <div><Label>Exposure lines (-1 auto)</Label><Input disabled={locked} type="number" min={-1} max={1200} value={exposureLines} onChange={(event) => setExposureLines(Number(event.target.value))} /></div>
                <div><Label>Gain (-1 auto)</Label><Input disabled={locked} type="number" min={-1} max={64} value={gain} onChange={(event) => setGain(Number(event.target.value))} /></div>
              </div>

              <div>
                <Label>Orientation stored with this calibration</Label>
                <div className="mt-2 flex flex-wrap gap-2">
                  <Button type="button" aria-pressed={hmirror} disabled={locked} variant={hmirror ? "default" : "outline"} onClick={() => setHmirror((value) => !value)}>Horizontal mirror {hmirror ? "on" : "off"}</Button>
                  <Button type="button" aria-pressed={vflip} disabled={locked} variant={vflip ? "default" : "outline"} onClick={() => setVflip((value) => !value)}>Vertical flip {vflip ? "on" : "off"}</Button>
                </div>
              </div>

              <div className="flex gap-2">
                {!session ? <Button disabled={!configValid || busy !== null} onClick={start}>{busy === "start" ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Camera className="mr-2 h-4 w-4" />}Start recording session</Button> : <Button variant="outline" disabled={busy !== null} onClick={reset}><RotateCcw className="mr-2 h-4 w-4" />New calibration</Button>}
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader><CardTitle>3. Record views</CardTitle></CardHeader>
            <CardContent className="space-y-3">
              <div className="overflow-hidden rounded-md border bg-black">
                {previewUrl ? <img src={previewUrl} alt="Calibration camera preview" className="aspect-video w-full object-contain" /> : <div className="flex aspect-video items-center justify-center text-sm text-muted-foreground">{session ? "Waiting for camera frame…" : "Start a session to open the preview."}</div>}
              </div>
              <p className="text-xs text-muted-foreground">Keep the whole board sharp and visible. Cover the center, all four edges and corners; vary distance and tilt. Record one view after each move.</p>
              <div className="h-2 overflow-hidden rounded-full bg-muted"><div className="h-full bg-primary transition-all" style={{ width: `${Math.min(100, (recorded / Math.max(1, session?.targetFrames ?? targetFrames)) * 100)}%` }} /></div>
              <div className="flex items-center justify-between gap-3"><span className="text-sm">{enoughFrames ? `${recorded} recorded views · minimum reached` : `${recorded}/${session?.targetFrames ?? targetFrames} minimum views`}</span><Button disabled={!session || busy !== null || recorded >= MAX_RECORDED_VIEWS} onClick={record}>{busy === "record" ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Camera className="mr-2 h-4 w-4" />}Record this view</Button></div>
            </CardContent>
          </Card>
        </div>

        <div className="space-y-4">
          <Card>
            <CardHeader><CardTitle>4. Calibrate</CardTitle></CardHeader>
            <CardContent className="space-y-3">
              <p className="text-sm text-muted-foreground">The solver detects inner corners, rejects redundant poses and outliers, then validates coverage and reprojection error.</p>
              {matchingProgress?.phase && <p className="text-sm">Backend: <span className="capitalize">{matchingProgress.phase.replace(/_/g, " ")}</span>{matchingProgress.message ? ` — ${matchingProgress.message}` : ""}</p>}
              <Button disabled={!enoughFrames || busy !== null} onClick={solve}>{busy === "solve" ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Play className="mr-2 h-4 w-4" />}Solve calibration</Button>
              {!enoughFrames && session && <p className="text-xs text-amber-500">Record {session.targetFrames - recorded} more view{session.targetFrames - recorded === 1 ? "" : "s"} before solving.</p>}
            </CardContent>
          </Card>

          {result && <Card>
            <CardHeader><CardTitle>5. Review and save</CardTitle></CardHeader>
            <CardContent className="space-y-4">
              <div className="flex flex-wrap items-baseline gap-3"><span className="text-sm text-muted-foreground">RMS reprojection error</span><span className={cn("font-mono text-2xl font-bold", result.rms < 0.5 ? "text-green-400" : result.rms < 1 ? "text-amber-400" : "text-red-400")}>{result.rms.toFixed(4)}</span><span className="text-xs text-muted-foreground">px</span></div>
              <div className="grid grid-cols-2 gap-2 font-mono text-sm"><div>fx: {result.k[0][0].toFixed(2)}</div><div>fy: {result.k[1][1].toFixed(2)}</div><div>cx: {result.k[0][2].toFixed(2)}</div><div>cy: {result.k[1][2].toFixed(2)}</div><div>FOV x: {result.fov_x_deg.toFixed(1)}°</div><div>FOV y: {result.fov_y_deg.toFixed(1)}°</div></div>
              <div className="grid grid-cols-2 gap-2 text-xs text-muted-foreground"><div>Detected: {result.quality.detected}/{result.quality.recorded}</div><div>Diverse: {result.quality.diverse}</div><div>Coverage bins: {result.quality.coverage_bins}</div><div>Scale ratio: {result.quality.scale_ratio.toFixed(2)}×</div><div>Angle span: {result.quality.angle_span_deg.toFixed(1)}°</div><div>Outliers removed: {result.quality.outliers_rejected}</div></div>
              <div><p className="mb-1 text-xs text-muted-foreground">Distortion k1, k2, p1, p2, k3, k4, k5, k6</p><p className="break-all font-mono text-xs">[{result.dist.map((value) => value.toFixed(6)).join(", ")}]</p></div>
              {result.verified_on_node ? <Badge className="gap-1 bg-green-600"><Check className="h-3 w-3" />Saved and read back from node NVS</Badge> : <Button disabled={busy !== null} onClick={save}>{busy === "save" ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Save className="mr-2 h-4 w-4" />}Save to node and verify</Button>}
            </CardContent>
          </Card>}

          {error && <Card className="border-red-500/50"><CardContent className="pt-6 text-sm text-red-400">{error}</CardContent></Card>}
        </div>
      </div>
    </div>
  );
}
