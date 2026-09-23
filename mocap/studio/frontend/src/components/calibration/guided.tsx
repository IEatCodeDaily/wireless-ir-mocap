"use client";

import { AutoCaptureStatus } from "./intrinsic";
import { useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { useStore } from "@/lib/store";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { LoaderCircle } from "lucide-react";

type Result = { phase: string; selected_node_ids: number[]; preview_session?: number; extrinsic_candidates?: number; intrinsics?: { node_id: number; saved: boolean; rms?: number; views_kept?: number; reason?: string }[]; extrinsic?: { solved: boolean; reason?: string; solution?: { extrinsics: { camera_id: number; reproj_error: number }[] } }; result?: string };

function CalibrationPreview({ routeKey, session, resolution }: { routeKey: string; session: number; resolution: string }) {
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    let controller: AbortController | undefined;
    const tick = async () => {
      controller = new AbortController();
      try {
        const next = await api.frameUrl(routeKey, "", session, true, resolution, controller.signal);
        if (cancelled) URL.revokeObjectURL(next);
        else setUrl((previous) => { if (previous) URL.revokeObjectURL(previous); return next; });
        setError("");
      } catch (reason) {
        if (!cancelled && !(reason instanceof DOMException && reason.name === "AbortError")) setError(reason instanceof Error ? reason.message : String(reason));
      }
      if (!cancelled) timer = setTimeout(tick, 500);
    };
    void tick();
    return () => { cancelled = true; controller?.abort(); clearTimeout(timer); setUrl((previous) => { if (previous) URL.revokeObjectURL(previous); return ""; }); };
  }, [routeKey, session, resolution]);
  return <div className="overflow-hidden rounded-md border bg-black">{url ? <img src={url} alt={`Calibration preview for ${routeKey}`} className="aspect-video w-full object-contain" /> : <div className="flex aspect-video items-center justify-center text-sm text-muted-foreground">{error || "Waiting for camera frame…"}</div>}</div>;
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
  /* FREX caps exposure at 400 rows (must stay below VTS); gain is the other
   * brightness knob. Both apply at start and live while capturing. */
  const [exposure, setExposure] = useState(400);
  const [gain, setGain] = useState(16);
  const [tuneError, setTuneError] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const queryClient = useQueryClient();
  const system = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus, refetchInterval: 1000 });
  const sweepHistory = useQuery({ queryKey: ["sync-sweep-history"], queryFn: api.syncSweepHistory });
  const snapshot = system.data?.full_calibration as Result | null | undefined;
  const latestProfile = [...(sweepHistory.data ?? [])].reverse().flatMap((entry) => entry.report.profiles).find((profile) => profile.resolution === resolution);
  const fps = captureFps || latestProfile?.fps || 0;
  const ids = snapshot?.selected_node_ids ?? selected;
  const cameraSessions = system.data?.intrinsic.filter((item) => ids.includes(item.node_id)) ?? [];
  const run = async (operation: () => Promise<void>) => {
    setBusy(true); setError("");
    try { await operation(); } catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { setBusy(false); await queryClient.invalidateQueries({ queryKey: ["system-status"] }); }
  };
  const begin = () => run(async () => {
    if (selected.length < 2) throw new Error("Select at least two cameras.");
    if (!fps) throw new Error("Set a synchronized capture cadence first.");
    await api.startFullCalibration({ node_ids: selected, cols, rows, square_size_mm: squareMm, resolution, transport, capture_fps: fps, target_frames: views, hmirror: true, vflip: true, jpeg_quality: 12, exposure_lines: exposure, gain });
  });
  const liveTune = async (nextExposure: number, nextGain: number) => {
    setTuneError("");
    try { await api.tuneCameras({ jpeg_quality: 12, exposure_lines: nextExposure, gain: nextGain, white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0, keep_other: true, target_node_ids: ids }); }
    catch (reason) { setTuneError(reason instanceof Error ? reason.message : String(reason)); }
  };
  const tuning = <div className="flex flex-wrap items-end gap-6">
    <label className="text-xs">Exposure · {exposure} rows<input className="block w-48 accent-primary" type="range" min={1} max={400} value={exposure} onChange={(e) => setExposure(Number(e.target.value))} onPointerUp={() => snapshot?.phase === "capturing" && void liveTune(exposure, gain)} onKeyUp={() => snapshot?.phase === "capturing" && void liveTune(exposure, gain)} /></label>
    <label className="text-xs">Gain · {gain}<input className="block w-48 accent-primary" type="range" min={0} max={64} value={gain} onChange={(e) => setGain(Number(e.target.value))} onPointerUp={() => snapshot?.phase === "capturing" && void liveTune(exposure, gain)} onKeyUp={() => snapshot?.phase === "capturing" && void liveTune(exposure, gain)} /></label>
    <p className="text-xs text-muted-foreground">{snapshot?.phase === "capturing" ? "Applied live to the selected cameras when you release the slider." : "Too dark? Raise gain first; exposure tops out at 400 rows while synchronized."}</p>
    {tuneError && <p role="alert" className="text-xs text-destructive">Tuning failed: {tuneError}</p>}
  </div>;
  const solve = () => run(async () => { await api.solveFullCalibration(); await queryClient.invalidateQueries({ queryKey: ["saved-calibration"] }); });
  const toggle = (id: number) => setSelected((ids) => ids.includes(id) ? ids.filter((value) => value !== id) : [...ids, id]);
  return <div className="space-y-6">
    <div><h1 className="text-2xl font-bold tracking-tight">Full Calibration</h1><p className="text-sm text-muted-foreground">One synchronized pass: per-camera intrinsics and shared extrinsics.</p></div>
    <Card><CardHeader><CardTitle>Target and cameras</CardTitle></CardHeader><CardContent className="space-y-4">
      <p className="text-sm">Use a checkerboard with a visible <strong>magenta origin marker</strong> (checkerboard_magenta). This target is required for All calibration.</p>
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <label className="text-xs">Inner columns<Input type="number" min={3} max={20} value={cols} disabled={!!snapshot} onChange={(e) => setCols(Number(e.target.value))} /></label>
        <label className="text-xs">Inner rows<Input type="number" min={3} max={16} value={rows} disabled={!!snapshot} onChange={(e) => setRows(Number(e.target.value))} /></label>
        <label className="text-xs">Square mm<Input type="number" min={1} max={500} value={squareMm} disabled={!!snapshot} onChange={(e) => setSquareMm(Number(e.target.value))} /></label>
        <label className="text-xs">Views per camera<Input type="number" min={8} max={50} value={views} disabled={!!snapshot} onChange={(e) => setViews(Number(e.target.value))} /></label>
      </div>
      <div className="flex flex-wrap gap-4">
        <label className="text-xs">Resolution<select className="ml-2 rounded border bg-background px-2 py-1" value={resolution} disabled={!!snapshot} onChange={(e) => { setResolution(e.target.value); setCaptureFps(0); }}><option value="qvga">QVGA</option><option value="vga">VGA</option><option value="hd">HD 720p</option><option value="fhd">FHD</option></select></label>
        <label className="text-xs">Transport<select className="ml-2 rounded border bg-background px-2 py-1" value={transport} disabled={!!snapshot} onChange={(e) => { setTransport(e.target.value as "udp" | "usb"); setCaptureFps(0); }}><option value="udp">Wi-Fi UDP</option><option value="usb">USB UVC</option></select></label>
        <label className="text-xs">Capture cadence (FPS)<Input className="mt-1 w-28" type="number" min={1} max={120} value={fps || ""} disabled={!!snapshot} placeholder="required" onChange={(e) => setCaptureFps(Number(e.target.value))} /></label>
      </div>
      {tuning}
      <div className="flex flex-wrap gap-2">{online.map((node) => <Button key={node.node_id} type="button" variant={ids.includes(node.node_id!) ? "default" : "outline"} onClick={() => toggle(node.node_id!)} disabled={!!snapshot}>Node {node.node_id} · {node.connection}</Button>)}</div>
      {!snapshot && <Button onClick={begin} disabled={busy || selected.length < 2 || !fps}>{busy && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Start all cameras</Button>}
    </CardContent></Card>
    {snapshot?.phase === "capturing" && <Card><CardHeader><CardTitle>Automatic capture</CardTitle></CardHeader><CardContent className="space-y-4">
      <p className="text-sm">Move and tilt the whole board through the cameras’ views. Synchronized views: {snapshot.extrinsic_candidates ?? 0}</p>
      {tuning}
      <div className="grid gap-4 md:grid-cols-2">{ids.map((id) => { const item = cameraSessions.find((s) => s.node_id === id); return <div key={id} className="space-y-2"><h3 className="font-medium">Node {id} · {item?.recorded ?? 0}/{item?.target_frames ?? views} views</h3>{item && <><CalibrationPreview routeKey={item.key} session={item.preview_session} resolution={resolution} /><AutoCaptureStatus session={item} /></>}</div>; })}</div>
      <Button onClick={solve} disabled={busy || ids.some((id) => !cameraSessions.some((s) => s.node_id === id && s.recorded >= s.target_frames))}>{busy && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Solve and save</Button>
    </CardContent></Card>}
    {snapshot?.phase === "solving" && <p role="status">Solving and saving camera intrinsics…</p>}
    {snapshot?.phase === "complete" && <Card><CardHeader><CardTitle>Calibration result</CardTitle></CardHeader><CardContent className="space-y-3">
      {snapshot.intrinsics?.map((item) => <p key={item.node_id}>Node {item.node_id}: {item.saved ? `intrinsics saved · RMS ${item.rms?.toFixed(3)} px · ${item.views_kept} views kept` : `intrinsics failed · ${item.reason}`}</p>)}
      <p role="status">{snapshot.result}</p>
      {snapshot.extrinsic?.solved ? <p>Extrinsics solved for {snapshot.extrinsic.solution?.extrinsics.length} cameras.</p> : <p>Couldn’t solve extrinsics. Run extrinsic calibration separately with the calibration wand or Extrinsic tab.</p>}
    </CardContent></Card>}
    {error && <div role="alert" className="rounded-md border border-red-500/40 bg-red-500/10 p-3 text-sm text-red-400">{error}</div>}
  </div>;
}
