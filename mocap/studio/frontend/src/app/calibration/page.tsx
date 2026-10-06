import { useState } from "react";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { api } from "@/lib/api";
import { useStore } from "@/lib/store";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";
import { cameraRecords, readyIntrinsic, simulated } from "@/components/calibration/records";
import IntrinsicPanel from "@/components/calibration/intrinsic";
import ExtrinsicPanel from "@/components/calibration/extrinsic-panel";
import GuidedPanel from "@/components/calibration/guided";
import { PageHeader } from "@/components/page-header";
import { Stat } from "@/components/stat";

// "just now" / "5 min ago" / "3 h ago" / "4 d ago"
function ago(unixMs: number) {
  const min = Math.max(0, Math.floor((Date.now() - unixMs) / 60000));
  return min < 1 ? "just now" : min < 60 ? `${min} min ago` : min < 1440 ? `${Math.floor(min / 60)} h ago` : `${Math.floor(min / 1440)} d ago`;
}

export default function CalibrationPage() {
  const { tab = "all" } = useSearch({ from: "/calibration" });
  const navigate = useNavigate({ from: "/calibration" });
  const nodes = useStore((s) => s.nodes).filter((n) => n.online && n.node_id != null).sort((a, b) => a.node_id! - b.node_id!);
  const wsConnected = useStore((s) => s.wsConnected);
  const [selectedId, setSelectedId] = useState<number>();
  const [guided, setGuided] = useState(false);
  const status = useQuery({ queryKey: ["system-status"], queryFn: api.systemStatus });
  const saved = useQuery({ queryKey: ["saved-calibration"], queryFn: api.savedCalibration });
  const client = useQueryClient();
  const cancel = useMutation({ mutationFn: api.stopActivity, onSettled: () => client.invalidateQueries({ queryKey: ["system-status"] }) });
  const running = status.data?.operations.find((op) => op.phase === "running");
  const calibrated = nodes.filter((n) => cameraRecords(saved.data, n.node_id!).some((entry) => readyIntrinsic(saved.data, n.node_id!, entry.record?.resolution ?? ""))).length;
  const solution = saved.data?.extrinsics;
  const errors = nodes.flatMap((n) => cameraRecords(saved.data, n.node_id!).filter((entry) => !simulated(entry)).map((entry) => entry.record?.solution.rms).filter((rms): rms is number => typeof rms === "number"));
  const worst = errors.length ? Math.max(...errors) : null;
  const solvedAt = saved.data?.extrinsics_solved_unix_ms;
  const solvedLabel = !solution ? "Never solved" : solvedAt == null ? "Solved (time unavailable)" : `Solved ${ago(solvedAt)}`;
  const switchTab = (next: "all" | "intrinsic" | "extrinsic") => void navigate({ search: { tab: next } });
  /* Extrinsic is a full-window workspace (3D + steps); the other tabs scroll. */
  const fill = tab === "extrinsic";
  return <div className={fill ? "flex h-full min-h-[560px] flex-col gap-4" : "max-w-[1600px] space-y-6"}>
    <PageHeader title="Calibration" description={`Calibrate each lens, then solve the rig geometry. ${calibrated}/${nodes.length} online cameras have real saved intrinsics.`} />
    {!wsConnected && <p role="status" className="rounded-lg border bg-muted p-2 text-xs">Live updates disconnected — reconnecting; values may be stale.</p>}
    {running && <div className="sticky top-0 z-20 flex items-center justify-between gap-4 border-b bg-card/95 p-3 backdrop-blur" aria-live="polite"><span className="text-sm">{running.kind.replace(/-/g, " ")} · {String(running.progress.phase ?? "Running").replace(/_/g, " ")}</span><Button size="sm" variant="outline" disabled={cancel.isPending} onClick={() => cancel.mutate(running.kind)}>{cancel.isPending ? "Cancelling…" : "Cancel"}</Button></div>}
    <Tabs className={fill ? "flex min-h-0 flex-1 flex-col" : undefined} value={tab} onValueChange={(value) => switchTab(value as "all" | "intrinsic" | "extrinsic")}><TabsList variant="line"><TabsTrigger value="all">All <Badge variant="outline">{calibrated}/{nodes.length}</Badge></TabsTrigger><TabsTrigger value="intrinsic">Intrinsic</TabsTrigger><TabsTrigger value="extrinsic">Extrinsic</TabsTrigger></TabsList>
      <TabsContent value="all" keepMounted className="space-y-6 pt-5">
        <Card><CardHeader><CardTitle>Rig summary</CardTitle></CardHeader><CardContent className="space-y-4"><div className="grid gap-4 md:grid-cols-3"><Stat size="lg" label="Intrinsics" value={saved.isPending ? "Checking…" : `${calibrated}/${nodes.length}`} /><Stat size="lg" label="Extrinsics" value={saved.isPending ? "Checking…" : solvedLabel} /><Stat size="lg" label="Worst intrinsic RMS" value={worst == null ? "—" : `${worst.toFixed(2)} px`} /></div><div className="flex flex-wrap gap-2"><Button onClick={() => setGuided((value) => !value)}>{guided ? "Hide guided run" : "Run guided full calibration"}</Button><Button variant="outline" disabled={calibrated < 2} title={calibrated < 2 ? "Needs real intrinsics on at least two cameras" : undefined} onClick={() => switchTab("extrinsic")}>Re-solve extrinsics</Button></div>{saved.isError && <p role="alert" className="text-xs text-destructive">Could not load saved calibration records.</p>}</CardContent></Card>
        {guided && <GuidedPanel />}
        <Card><CardHeader><CardTitle>Camera status</CardTitle></CardHeader><CardContent>{nodes.length ? <Table><TableHeader><TableRow><TableHead>Camera</TableHead><TableHead>Intrinsic</TableHead><TableHead>Resolution</TableHead><TableHead>Extrinsic</TableHead><TableHead>Action</TableHead></TableRow></TableHeader><TableBody>{nodes.map((n) => {
          const records = cameraRecords(saved.data, n.node_id!);
          const real = records.filter((entry) => !simulated(entry));
          const posed = solution?.extrinsics.find((pose) => pose.camera_id === n.node_id);
          return <TableRow key={n.node_id}><TableCell className="font-mono">Node {n.node_id}<span className="block text-xs text-muted-foreground">{n.port}{n.port === `net@${n.ip_address}` ? "" : ` · ${n.ip_address ?? "No Wi-Fi IP"}`}</span></TableCell><TableCell>{real.length ? <Badge className="bg-emerald-600/20 text-emerald-400">Calibrated · {real.map((entry) => typeof entry.record?.solution.rms === "number" ? `${entry.record.solution.rms.toFixed(2)} px` : "error unknown").join(", ")}</Badge> : records.length ? <Badge className="bg-amber-500/15 text-amber-400">Simulated only</Badge> : <Badge variant="secondary">Not calibrated</Badge>}</TableCell><TableCell className="font-mono">{(real.length ? real : records).map((entry) => `${entry.record?.resolution?.toUpperCase() ?? "Unknown"}${simulated(entry) ? " (simulated)" : ""}`).join(", ") || "—"}</TableCell><TableCell>{posed ? <Badge className="bg-emerald-600/20 text-emerald-400 tabular-nums">Posed · {posed.reproj_error.toFixed(2)} px</Badge> : <Badge variant="secondary">Not in solution</Badge>}</TableCell><TableCell><Button size="sm" variant="outline" onClick={() => { setSelectedId(n.node_id!); switchTab("intrinsic"); }}>Calibrate</Button></TableCell></TableRow>;
        })}</TableBody></Table> : <p className="text-sm text-muted-foreground">No cameras online. Power the nodes and join the studio Wi-Fi.</p>}</CardContent></Card>
      </TabsContent>
      <TabsContent value="intrinsic" keepMounted className="pt-5"><IntrinsicPanel system={status.data} selectedId={selectedId} onSaved={() => client.invalidateQueries({ queryKey: ["saved-calibration"] })} /></TabsContent>
      <TabsContent value="extrinsic" keepMounted className="min-h-0 flex-1 pt-3"><ExtrinsicPanel onCalibrate={(id) => { setSelectedId(id); switchTab("intrinsic"); }} /></TabsContent>
    </Tabs>
  </div>;
}
