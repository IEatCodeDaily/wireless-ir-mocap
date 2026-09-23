"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { useStore } from "@/lib/store";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Camera, Check, LoaderCircle } from "lucide-react";

type IntrinsicSession = { calibrationId: number; previewSession: number; routeKey: string; nodeId: number };
type Step = "setup" | "intrinsics" | "extrinsic" | "done";

function CalibrationPreview({ routeKey, session }: { routeKey: string; session: number }) {
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    let controller: AbortController | undefined;
    const tick = async () => {
      controller = new AbortController();
      try {
        const next = await api.frameUrl(routeKey, "", session, true, "vga", controller.signal);
        if (cancelled) URL.revokeObjectURL(next);
        else setUrl((previous) => { if (previous) URL.revokeObjectURL(previous); return next; });
        setError("");
      } catch (reason) {
        if (!cancelled && !(reason instanceof DOMException && reason.name === "AbortError")) setError(reason instanceof Error ? reason.message : String(reason));
      }
      if (!cancelled) timer = setTimeout(tick, 500);
    };
    void tick();
    return () => { cancelled = true; controller?.abort(); clearTimeout(timer); };
  }, [routeKey, session]);
  return <div className="overflow-hidden rounded-md border bg-black">{url ? <img src={url} alt="Full calibration camera preview" className="aspect-video w-full object-contain" /> : <div className="flex aspect-video items-center justify-center text-sm text-muted-foreground">{error || "Waiting for camera frame…"}</div>}</div>;
}

export default function FullCalibrationPage() {
  const nodes = useStore((state) => state.nodes);
  const online = useMemo(() => nodes.filter((node) => node.online && node.node_id !== null), [nodes]);
  const [selected, setSelected] = useState<number[]>([]);
  const [cols, setCols] = useState(9);
  const [rows, setRows] = useState(7);
  const [squareMm, setSquareMm] = useState(20);
  const [views, setViews] = useState(12);
  const [resolution, setResolution] = useState("vga");
  const [transport, setTransport] = useState<"udp" | "usb">("udp");
  const [captureFps, setCaptureFps] = useState(0);
  const [step, setStep] = useState<Step>("setup");
  const [cameraIndex, setCameraIndex] = useState(0);
  const [session, setSession] = useState<IntrinsicSession | null>(null);
  const [recorded, setRecorded] = useState(0);
  const [completed, setCompleted] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState("");
  const jpegRef = useRef<Record<number, Uint8Array>>({});

  const queryClient = useQueryClient();
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus, refetchInterval: 1000 });
  const sweepHistory = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory });
  const fullSnapshot = system.data?.full_calibration as { phase?: Step | "complete"; selected_node_ids?: number[]; active_node_id?: number; completed_node_ids?: number[]; result?: string } | null | undefined;
  const latestProfile = [...(sweepHistory.data ?? [])].reverse().flatMap((entry) => entry.report.profiles).find((profile) => profile.resolution === resolution);
  const effectiveSelected = fullSnapshot?.selected_node_ids ?? selected;
  const effectiveStep = fullSnapshot?.phase === "complete" ? "done" : fullSnapshot?.phase ?? step;
  const effectiveCompleted = fullSnapshot?.completed_node_ids ?? completed;
  const effectiveCaptureFps = captureFps || latestProfile?.fps || 0;
  const chosen = effectiveSelected.map((id) => online.find((node) => node.node_id === id)).filter(Boolean) as typeof online;
  const effectiveCameraIndex = fullSnapshot?.active_node_id === undefined ? cameraIndex : Math.max(0, chosen.findIndex((node) => node.node_id === fullSnapshot.active_node_id));
  const current = chosen[effectiveCameraIndex];
  const serverIntrinsic = system.data?.intrinsic.find((item) => item.node_id === current?.node_id);
  const effectiveSession = session ?? (serverIntrinsic ? {
    calibrationId: serverIntrinsic.calibration_id,
    previewSession: serverIntrinsic.preview_session,
    routeKey: serverIntrinsic.key,
    nodeId: serverIntrinsic.node_id,
  } : null);
  const effectiveRecorded = serverIntrinsic?.recorded ?? recorded;
  const run = async (operation: () => Promise<void>) => {
    setBusy(true); setError("");
    try { await operation(); } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); }
  };

  const begin = () => run(async () => {
    if (chosen.length < 2) throw new Error("Select at least two cameras.");
    if (transport === "udp" && effectiveCaptureFps === 0) throw new Error("Run synchronized FPS qualification first.");
    if (!(await api.recordingStatus()).recording) await api.startRecording("full", "magenta-checkerboard");
    const snapshot = { phase: "intrinsics", selected_node_ids: effectiveSelected, active_node_id: chosen[0]?.node_id, completed_node_ids: [], result: "" };
    await api.updateFullCalibration(snapshot);
    await queryClient.invalidateQueries({ queryKey: ["system-status"] });
    setStep("intrinsics"); setCameraIndex(0); setCompleted([]); setResult("");
  });

  const startCamera = () => current && run(async () => {
    const started = await api.startIntrinsicCalibration(current.port, {
      cols, rows, square_size_mm: squareMm, resolution, transport, capture_fps: effectiveCaptureFps, target_frames: views,
      hmirror: true, vflip: true, jpeg_quality: 12, exposure_lines: 300, gain: 8,
    });
    setSession({ calibrationId: started.calibration_id, previewSession: started.preview_session, routeKey: current.port, nodeId: current.node_id! });
    setRecorded(0);
  });

  const recordView = () => effectiveSession && run(async () => {
    const next = await api.recordIntrinsicFrame(effectiveSession.routeKey, effectiveSession.calibrationId);
    setRecorded(next.recorded);
    if (next.duplicate) setError("Duplicate ignored — move or tilt the board.");
  });

  const solveCamera = () => effectiveSession && run(async () => {
    await api.solveIntrinsicCalibration(effectiveSession.routeKey, effectiveSession.calibrationId, { cols, rows, square_size_mm: squareMm });
    await api.saveIntrinsicCalibration(effectiveSession.routeKey, effectiveSession.calibrationId);
    await queryClient.invalidateQueries({ queryKey: ["saved-calibration"] });
    const nextCompleted = [...effectiveCompleted, effectiveSession.nodeId];
    const hasNext = effectiveCameraIndex + 1 < chosen.length;
    await api.updateFullCalibration({
      phase: hasNext ? "intrinsics" : "extrinsic",
      selected_node_ids: effectiveSelected,
      active_node_id: hasNext ? chosen[effectiveCameraIndex + 1]?.node_id : undefined,
      completed_node_ids: nextCompleted,
      result: "",
    });
    await queryClient.invalidateQueries({ queryKey: ["system-status"] });
    setCompleted(nextCompleted); setSession(null); setRecorded(0);
    if (hasNext) setCameraIndex(effectiveCameraIndex + 1);
    else setStep("extrinsic");
  });

  const captureAndSolveExtrinsics = () => run(async () => {
    const { session: previewSession } = await api.startCameraSession({ resolution, transport, synchronized: true, shutter_mode: "frex", capture_fps: effectiveCaptureFps, prefer_jpeg: true, jpeg_quality: 12, exposure_lines: 300, gain: 8, white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, target_node_ids: chosen.map((node) => node.node_id!) });
    const captured = await Promise.all(chosen.map(async (node) => {
      const frame = await api.frame(node.port, node.ip_address ?? "", previewSession, true);
      if (frame.format !== "jpeg") throw new Error(`Node ${node.node_id} returned grayscale.`);
      jpegRef.current[node.node_id!] = frame.data;
      let binary = "";
      for (let offset = 0; offset < frame.data.length; offset += 8192) binary += String.fromCharCode(...frame.data.subarray(offset, offset + 8192));
      return { camera_id: node.node_id!, jpeg_base64: btoa(binary) };
    }));
    const solved = await api.solveExtrinsics({
      target: "checkerboard_magenta", cols, rows, square_size_mm: squareMm,
      constellation_points_mm: [], frames: captured,
    });
    await queryClient.invalidateQueries({ queryKey: ["saved-calibration"] });
    await api.stopRecording();
    const summary = `${solved.extrinsics.length} cameras solved; mean reprojection ${(
      solved.extrinsics.reduce((sum, item) => sum + item.reproj_error, 0) / solved.extrinsics.length
    ).toFixed(3)} px`;
    await api.updateFullCalibration({ phase: "complete", selected_node_ids: effectiveSelected, completed_node_ids: effectiveCompleted, result: summary });
    await queryClient.invalidateQueries({ queryKey: ["system-status"] });
    setResult(summary);
    setStep("done");
  });

  const toggle = (id: number) => setSelected((ids) => ids.includes(id) ? ids.filter((value) => value !== id) : [...ids, id]);

  return <div className="space-y-6">
    <div><h1 className="text-2xl font-bold tracking-tight">Full Calibration</h1><p className="text-sm text-muted-foreground">One magenta checkerboard, per-camera intrinsics, synchronized fleet extrinsics, one Rerun recording.</p></div>
    <Card><CardHeader><CardTitle>1. Target and cameras</CardTitle></CardHeader><CardContent className="space-y-4">
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <label className="text-xs">Inner columns<Input type="number" min={3} max={20} value={cols} onChange={(e) => setCols(Number(e.target.value))} /></label>
        <label className="text-xs">Inner rows<Input type="number" min={3} max={16} value={rows} onChange={(e) => setRows(Number(e.target.value))} /></label>
        <label className="text-xs">Square mm<Input type="number" min={1} max={500} value={squareMm} onChange={(e) => setSquareMm(Number(e.target.value))} /></label>
        <label className="text-xs">Views per camera<Input type="number" min={8} max={50} value={views} onChange={(e) => setViews(Number(e.target.value))} /></label>
      </div>
      <div className="flex flex-wrap gap-4">
        <label className="text-xs">Resolution<select className="ml-2 rounded border bg-background px-2 py-1" value={resolution} onChange={(e) => { setResolution(e.target.value); setCaptureFps(0); }}><option value="qvga">QVGA</option><option value="vga">VGA</option><option value="hd">HD 720p</option><option value="fhd">FHD</option></select></label>
        <label className="text-xs">Transport<select className="ml-2 rounded border bg-background px-2 py-1" value={transport} onChange={(e) => { setTransport(e.target.value as "udp" | "usb"); setCaptureFps(0); }}><option value="udp">Wi-Fi UDP</option><option value="usb">USB UVC</option></select></label>
        <label className="text-xs">Capture cadence (FPS)<Input className="mt-1 w-28" type="number" min={1} max={120} value={effectiveCaptureFps || ""} placeholder={latestProfile ? String(latestProfile.fps) : "required"} onChange={(e) => setCaptureFps(Number(e.target.value))} /></label>
      </div>
      <div className="flex flex-wrap gap-2">{online.map((node) => <Button key={node.node_id} type="button" variant={effectiveSelected.includes(node.node_id!) ? "default" : "outline"} onClick={() => toggle(node.node_id!)} disabled={effectiveStep !== "setup"}>Node {node.node_id} · {node.connection}</Button>)}</div>
      {latestProfile && captureFps === 0 && <p className="text-xs text-muted-foreground">Using saved Sync Sweep result: {latestProfile.fps} FPS for {resolution.toUpperCase()}. Override it above if needed.</p>}
      {!latestProfile && captureFps === 0 && <p className="text-xs text-amber-400">Set an explicit cadence, or run Sync Sweep first.</p>}
      {effectiveStep === "setup" && <div className="flex flex-wrap items-center gap-3"><Button onClick={begin} disabled={busy || effectiveSelected.length < 2 || effectiveCaptureFps === 0}>{busy && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Begin full recording</Button></div>}
    </CardContent></Card>

    {effectiveStep === "intrinsics" && current && <Card><CardHeader><CardTitle>2. Intrinsics · node {current.node_id}</CardTitle></CardHeader><CardContent className="space-y-4">
      <div className="flex flex-wrap gap-2">{chosen.map((node, index) => <Badge key={node.node_id} variant={effectiveCompleted.includes(node.node_id!) ? "default" : index === effectiveCameraIndex ? "secondary" : "outline"}>{effectiveCompleted.includes(node.node_id!) && <Check className="mr-1 h-3 w-3" />}Node {node.node_id}</Badge>)}</div>
      <p className="text-sm text-muted-foreground">{transport === "usb" ? `Connect node ${current.node_id} through its native OTG/UVC port.` : `Node ${current.node_id} will capture over Wi-Fi without moving the rig.`} Move and tilt the board between views.</p>
      {effectiveSession && <CalibrationPreview routeKey={effectiveSession.routeKey} session={effectiveSession.previewSession} />}
      {!effectiveSession ? <Button onClick={startCamera} disabled={busy}><Camera className="mr-2 h-4 w-4" />Open node {current.node_id}</Button> : <div className="space-y-3"><p className="font-mono text-sm">{effectiveRecorded}/{views} views</p><div className="flex gap-2"><Button onClick={recordView} disabled={busy}>Record view</Button><Button onClick={solveCamera} disabled={busy || effectiveRecorded < views}>Solve, save, next camera</Button></div></div>}
    </CardContent></Card>}

    {effectiveStep === "extrinsic" && <Card><CardHeader><CardTitle>3. Synchronized extrinsics</CardTitle></CardHeader><CardContent className="space-y-3"><p className="text-sm text-muted-foreground">Place the same board where every camera sees it. Keep the magenta origin visible.</p><Button onClick={captureAndSolveExtrinsics} disabled={busy}>{busy && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Capture fleet and solve</Button></CardContent></Card>}
    {effectiveStep === "done" && <Card><CardContent className="pt-6"><p className="font-medium text-green-400">Full calibration complete</p><p className="text-sm text-muted-foreground">{fullSnapshot?.result ?? result}</p></CardContent></Card>}
    {error && <div className="rounded-md border border-red-500/40 bg-red-500/10 p-3 text-sm text-red-400">{error}</div>}
  </div>;
}
