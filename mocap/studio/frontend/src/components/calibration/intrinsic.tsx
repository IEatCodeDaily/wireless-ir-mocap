import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useStore } from "@/lib/store";
import { api, type IntrinsicCalibrationSolution, type SystemStatus } from "@/lib/api";
import { BoardConfigCard, CaptureConfigCard, boardValid, type Board, type Capture } from "./config";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { LoaderCircle } from "lucide-react";

const initialBoard: Board = { cols: 8, rows: 6, squareMm: 30, target: "checkerboard_magenta", constellation: "" };
const initialCapture: Capture = { resolution: "vga", transport: "udp", fps: 15, frames: 30, shutter: "frex", quality: 12, exposure: 300, gain: 8, targetFrames: 20, hmirror: true, vflip: true };

export default function IntrinsicPanel({ system, selectedId, onSaved }: { system?: SystemStatus; selectedId?: number; onSaved: (id: number) => void }) {
  const nodes = useStore((s) => s.nodes).filter((n) => n.online && n.node_id != null);
  const progress = useStore((s) => s.calibration);
  const [selected, setSelected] = useState<number | null>(null);
  const [board, setBoard] = useState<Board>(initialBoard);
  const [capture, setCapture] = useState<Capture>(initialCapture);
  const [localSession, setLocalSession] = useState<{ calibrationId: number; previewSession: number; targetFrames: number; routeKey: string; nodeId: number } | null>(null);
  const [localRecorded, setLocalRecorded] = useState(0);
  const [result, setResult] = useState<IntrinsicCalibrationSolution | null>(null);
  const [error, setError] = useState("");
  const client = useQueryClient();
  const id = selected ?? selectedId ?? nodes[0]?.node_id;
  const node = nodes.find((n) => n.node_id === id);
  const serverSession = system?.intrinsic.find((s) => s.node_id === id);
  const session = serverSession ? { calibrationId: serverSession.calibration_id, previewSession: serverSession.preview_session, targetFrames: serverSession.target_frames, routeKey: serverSession.key, nodeId: serverSession.node_id } : localSession?.nodeId === id ? localSession : null;
  const recorded = serverSession?.recorded ?? localRecorded;
  const mutation = useMutation({ mutationFn: async (action: () => Promise<void>) => action(), onMutate: () => setError(""), onError: (reason) => setError(reason instanceof Error ? reason.message : String(reason)), onSettled: () => client.invalidateQueries({ queryKey: ["system-status"] }) });
  const run = (action: () => Promise<void>) => mutation.mutate(action);
  useEffect(() => { if (selectedId !== undefined) setSelected(selectedId); }, [selectedId]);
  const valid = boardValid(board) && Boolean(node) && capture.targetFrames >= 8 && capture.targetFrames <= 50 && capture.quality >= 0 && capture.quality <= 30 && (capture.exposure === -1 || capture.exposure >= 1 && capture.exposure <= 1200) && (capture.gain === -1 || capture.gain >= 0 && capture.gain <= 64);
  return <div className="grid gap-6 xl:grid-cols-[260px_1fr]">
    <Card className="self-start xl:sticky xl:top-6"><CardHeader><CardTitle>Cameras</CardTitle></CardHeader><CardContent className="flex gap-2 overflow-x-auto xl:flex-col">{nodes.length ? nodes.map((n) => <Button key={n.node_id} variant={n.node_id === id ? "default" : "outline"} disabled={Boolean(session)} onClick={() => { setSelected(n.node_id); setResult(null); }} className="justify-start whitespace-nowrap">Node {n.node_id} · {n.connection}</Button>) : <p className="text-sm text-muted-foreground">No cameras online. Power the nodes and join the studio network.</p>}</CardContent></Card>
    <div className="space-y-6"><BoardConfigCard value={board} onChange={setBoard} disabled={Boolean(session)} /><CaptureConfigCard mode="intrinsic" value={capture} onChange={setCapture} disabled={Boolean(session)} />
      <Card><CardHeader><CardTitle>Record diverse views</CardTitle></CardHeader><CardContent className="space-y-4">
        <p className="text-sm text-muted-foreground">Keep the board sharp and fully visible. Cover the center, edges and corners; vary distance and tilt between captures.</p>
        {session ? <Preview routeKey={session.routeKey} session={session.previewSession} resolution={capture.resolution} /> : <p className="text-sm text-muted-foreground">Start a session to open the preview.</p>}
        <div role="progressbar" aria-valuenow={recorded} aria-valuemin={0} aria-valuemax={session?.targetFrames ?? capture.targetFrames} className="h-2 overflow-hidden rounded-full bg-muted"><div className="h-full bg-primary" style={{ width: `${Math.min(100, recorded / (session?.targetFrames ?? capture.targetFrames) * 100)}%` }} /></div>
        <p className="font-mono text-sm">{recorded} / {session?.targetFrames ?? capture.targetFrames} minimum views</p>
        {serverSession && <AutoCaptureStatus session={serverSession} />}
        {!session ? <Button disabled={!valid || mutation.isPending} onClick={() => run(async () => { if (node?.node_id == null) throw new Error("Select an online camera"); const started = await api.startIntrinsicCalibration(node.port, { cols: board.cols, rows: board.rows, square_size_mm: board.squareMm, resolution: capture.resolution, transport: capture.transport, capture_fps: capture.fps, target_frames: capture.targetFrames, hmirror: capture.hmirror, vflip: capture.vflip, jpeg_quality: capture.quality, exposure_lines: capture.exposure, gain: capture.gain }); setLocalSession({ calibrationId: started.calibration_id, previewSession: started.preview_session, targetFrames: started.target_frames, routeKey: node.port, nodeId: node.node_id }); setLocalRecorded(0); setResult(null); })}>Start recording session</Button> : <div className="flex flex-wrap gap-2"><Button variant="outline" disabled={mutation.isPending || serverSession?.phase !== "capturing"} onClick={() => run(async () => { await api.setIntrinsicAuto(session.routeKey, session.calibrationId, !serverSession?.auto_enabled); })}>{serverSession?.auto_enabled ? "Pause automatic capture" : "Resume automatic capture"}</Button><Button disabled={mutation.isPending || recorded >= 200} onClick={() => run(async () => { const next = await api.recordIntrinsicFrame(session.routeKey, session.calibrationId); setLocalRecorded(next.recorded); })}>Record view</Button><Button variant="outline" disabled={mutation.isPending} onClick={() => run(async () => { await api.cancelIntrinsicCalibration(session.routeKey, session.calibrationId); setLocalSession(null); setLocalRecorded(0); setResult(null); })}>Discard session</Button></div>}
        {!valid && !session && <p className="text-xs text-destructive">Select an online camera and enter valid board and capture settings.</p>}
      </CardContent></Card>
      <Card><CardHeader><CardTitle>Solve and save</CardTitle></CardHeader><CardContent className="space-y-3">
        {progress && session && progress.calibration_id === session.calibrationId && <p aria-live="polite" className="text-sm">{progress.phase.replace(/_/g, " ")} {progress.message}</p>}
        <Button disabled={!session || recorded < session.targetFrames || mutation.isPending} onClick={() => session && run(async () => setResult(await api.solveIntrinsicCalibration(session.routeKey, session.calibrationId, { cols: board.cols, rows: board.rows, square_size_mm: board.squareMm })))}>{mutation.isPending && <LoaderCircle className="mr-2 h-4 w-4 animate-spin" />}Solve calibration</Button>
        {session && recorded < session.targetFrames && <p className="text-xs text-amber-600 dark:text-amber-400">Record {session.targetFrames - recorded} more views before solving.</p>}
        {result && <div className="space-y-3"><p className="font-mono text-2xl">{result.rms.toFixed(4)} px · {result.rms < 0.5 ? "Good" : result.rms <= 1 ? "Fair" : "Re-calibrate"}</p><div className="grid grid-cols-2 gap-2 font-mono text-sm"><span>fx: {result.k[0][0].toFixed(2)}</span><span>fy: {result.k[1][1].toFixed(2)}</span><span>cx: {result.k[0][2].toFixed(2)}</span><span>cy: {result.k[1][2].toFixed(2)}</span><span>FOV x: {result.fov_x_deg.toFixed(1)}°</span><span>FOV y: {result.fov_y_deg.toFixed(1)}°</span></div><p className="text-xs text-muted-foreground">Detected {result.quality.detected}/{result.quality.recorded} · diverse {result.quality.diverse} · coverage bins {result.quality.coverage_bins} · scale {result.quality.scale_ratio.toFixed(2)}× · angle {result.quality.angle_span_deg.toFixed(1)}° · outliers {result.quality.outliers_rejected}</p><p className="break-all font-mono text-xs">Distortion: [{result.dist.map((v) => v.toFixed(6)).join(", ")}]</p>{result.verified_on_node ? <Badge>Saved and verified on node NVS</Badge> : <Button disabled={!session || mutation.isPending} onClick={() => session && run(async () => { const saved = await api.saveIntrinsicCalibration(session.routeKey, session.calibrationId); setResult(saved); if (saved.verified_on_node) onSaved(session.nodeId); })}>Save to node and verify</Button>}</div>}
      </CardContent></Card>{error && <Card className="border-destructive/50 bg-destructive/5"><CardContent role="alert" className="pt-6 text-sm text-destructive">{error}</CardContent></Card>}
    </div>
  </div>;
}

function Preview({ routeKey, session, resolution }: { routeKey: string; session: number; resolution: string }) {
  const frame = useQuery({ queryKey: ["calibration-frame", routeKey, session], queryFn: ({ signal }) => api.frameUrl(routeKey, "", session, true, resolution, signal), refetchInterval: 750, staleTime: 500 });
  useEffect(() => () => { if (frame.data) URL.revokeObjectURL(frame.data); }, [frame.data]);
  return <div className="overflow-hidden rounded-md border bg-muted">{frame.data ? <img src={frame.data} alt="Calibration camera preview" className="aspect-video w-full object-contain" /> : <div className="flex aspect-video items-center justify-center text-sm text-muted-foreground">{frame.error?.message ?? "Waiting for camera frame…"}</div>}</div>;
}

/* Server-owned auto-capture progress, shared by the Intrinsic tab and the
 * guided All-tab flow. */
export function AutoCaptureStatus({ session }: { session: SystemStatus["intrinsic"][number] }) {
  const filled = session.coverage.filter(Boolean).length;
  return <div className="space-y-2">
    <p className="text-sm">{session.auto_enabled ? "Auto capture on" : "Auto capture paused"} · {session.recorded} kept / {session.attempts} attempted · board seen {(session.board_seen_rate * 100).toFixed(0)}% · {filled}/16 coverage bins</p>
    {session.last_reject_reason && <p className="text-xs text-muted-foreground">Last frame: {session.last_reject_reason}</p>}
    <div className="grid w-fit grid-cols-4 gap-1" role="img" aria-label={`${filled} of 16 image coverage bins filled`}>{session.coverage.map((on, index) => <span key={index} className={`h-4 w-4 rounded-sm ${on ? "bg-primary" : "bg-muted"}`} />)}</div>
  </div>;
}
