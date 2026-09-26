"use client";

/* Sync sweep: which resolution/fps combinations actually hold frame sync.
 *
 * This is the evidence page for the FTM timesync claim. Frame rate is not
 * evidence - a node can report a healthy fps while its frames land in
 * different trigger slots from everyone else's. What matters is the capture
 * spread within one slot, and how often every camera lands in a slot together.
 */
import { Fragment, useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Loader2, Play } from "lucide-react";

import { api, type SyncSweepHistoryEntry, type SyncSweepStream } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { PageHeader } from "@/components/page-header";
import { SliderField } from "@/components/slider-field";

const RESOLUTIONS = ["qvga", "vga", "hd"] as const;
const RESOLUTION_LABEL: Record<string, string> = {
  qvga: "320×240 (QVGA)",
  vga: "640×480 (VGA)",
  hd: "1280×720 (HD)",
};

/* Trial and report shapes live in lib/api.ts, which mirrors the server's
 * serialised types. Re-declaring them here let the page drift silently when
 * the server gained per-node stats and a stream discriminator. */
type SyncSweepReport = SyncSweepHistoryEntry["report"];

const VERDICT_STYLE: Record<string, string> = {
  PASS: "bg-emerald-500/15 text-emerald-400",
  MARGINAL: "bg-amber-500/15 text-amber-400",
  NODE_SILENT: "bg-red-500/15 text-red-400",
  WRONG_RESOLUTION: "bg-red-500/15 text-red-400",
  LOOSE: "bg-amber-500/15 text-amber-400",
  LOW_YIELD: "bg-amber-500/15 text-amber-400",
  INSUFFICIENT_SLOTS: "bg-amber-500/15 text-amber-400",
  NO_FULL_SLOTS: "bg-red-500/15 text-red-400",
  START_FAILED: "bg-red-500/15 text-red-400",
  NO_DATA: "bg-muted text-muted-foreground",
};

function microseconds(value: number | null) {
  if (value === null || value === undefined) return "—";
  if (value >= 1000) return `${(value / 1000).toFixed(2)} ms`;
  return `${value} µs`;
}

export default function SyncSweepPage() {
  const [selected, setSelected] = useState<string[]>(["qvga", "vga"]);
  const [dwellSeconds, setDwellSeconds] = useState(20);
  const [selectedRun, setSelectedRun] = useState<number | null>(null);
  const [stream, setStream] = useState<SyncSweepStream>("camera");
  const [expanded, setExpanded] = useState<string | null>(null);
  const queryClient = useQueryClient();
  const operation = useQuery({
    /* Operations ride in the pushed system_status snapshot. */
    queryKey: ["system-status"],
    queryFn: api.systemStatus,
    select: (status) => status.operations.find((item) => item.kind === "sync-qualification") ?? null,
  });
  const history = useQuery({
    queryKey: ["sync-sweep-history"],
    queryFn: api.syncSweepHistory,
  });
  /* Fetch history once when a pushed operation finishes, not on a timer. */
  const phase = operation.data?.phase;
  const lastPhase = useRef(phase);
  useEffect(() => {
    if (lastPhase.current === "running" && phase !== "running") void queryClient.invalidateQueries({ queryKey: ["sync-sweep-history"] });
    lastPhase.current = phase;
  }, [phase, queryClient]);
  const start = useMutation({
    mutationFn: api.startSyncQualification,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["system-status"] }),
  });
  const current = operation.data;
  const running = current?.phase === "running" || start.isPending;
  const liveReport = current?.phase === "completed" && current.result && typeof current.result === "object" && "profiles" in current.result
    ? current.result as unknown as SyncSweepReport : null;
  const error = current?.phase === "failed" ? current.error : start.error?.message ?? null;
  const runs = [...(history.data ?? [])].sort((a, b) => b.completed_unix_ms - a.completed_unix_ms);
  const activeRun = runs.find((entry) => entry.started_unix_ms === selectedRun) ?? runs[0] ?? null;
  /* A finished run is only shown from history once it is durably saved; the
   * live result covers the window before the history query refetches. */
  const report = activeRun ? activeRun.report : liveReport;

  const estimateMinutes = () => {
    const perTrial = dwellSeconds * 2 + 18; // dwell + measure + mode change
    const trials = selected.reduce(
      (total, res) => total + (res === "qvga" ? 6 : res === "vga" ? 5 : 4),
      0
    );
    return Math.max(1, Math.round((trials * perTrial) / 60));
  };

  const runSweep = () => start.mutate({
    resolutions: selected,
    dwell_ms: dwellSeconds * 1000,
    target_node_ids: [],
    stream,
  });

  return (
    <div className="space-y-6">
      <PageHeader title="Sync sweep" description="Finds the highest frame rate each resolution can sustain while every camera still captures at the same instant. Scored on the capture spread inside a trigger slot — frame rate alone is not evidence of synchronization." />

      <Card className="space-y-4 p-5">
        <div className="flex flex-wrap items-start gap-6">
          <div className="space-y-2">
            <div className="text-sm font-medium">Stream</div>
            <div className="flex gap-2">
              {(["camera", "tracking"] as const).map((kind) => (
                <button
                  key={kind}
                  type="button"
                  disabled={running}
                  onClick={() => setStream(kind)}
                  className={`rounded-md border px-3 py-1.5 text-sm transition-colors ${
                    stream === kind
                      ? "border-primary bg-primary/15 text-primary"
                      : "border-border text-muted-foreground hover:text-foreground"
                  }`}
                >
                  {kind === "camera" ? "Camera (JPEG/UDP)" : "Tracking (centroids)"}
                </button>
              ))}
            </div>
            <p className="max-w-xs text-xs text-muted-foreground">
              {stream === "camera"
                ? "Network-bound: full frames over Wi-Fi, slots grouped on the shared trigger."
                : "Compute-bound: detection runs on each node, slots recovered from capture time."}
            </p>
          </div>

          <div className="space-y-2">
            <div className="text-sm font-medium">Resolutions</div>
            <div className="flex gap-2">
              {RESOLUTIONS.map((res) => {
                const active = selected.includes(res);
                return (
                  <button
                    key={res}
                    type="button"
                    disabled={running}
                    onClick={() =>
                      setSelected((current) =>
                        current.includes(res)
                          ? current.filter((item) => item !== res)
                          : [...current, res]
                      )
                    }
                    className={`rounded-md border px-3 py-1.5 text-sm transition-colors ${
                      active
                        ? "border-primary bg-primary/15 text-primary"
                        : "border-border text-muted-foreground hover:text-foreground"
                    }`}
                  >
                    {RESOLUTION_LABEL[res]}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="space-y-2">
            <SliderField className="w-48" label="Dwell per step" unit="s" min={8} max={45} value={dwellSeconds} disabled={running} onChange={setDwellSeconds} />
          </div>

          <Button onClick={runSweep} disabled={running || selected.length === 0}>
            {running ? (
              <>
                <Loader2 className="mr-2 h-4 w-4 animate-spin" />
                Sweeping…
              </>
            ) : (
              <>
                <Play className="mr-2 h-4 w-4" />
                Run sweep
              </>
            )}
          </Button>
        </div>

        <p className="text-xs text-muted-foreground">
          {selected.length === 0
            ? "Select at least one resolution."
            : `Roughly ${estimateMinutes()} min. The fleet restarts capture at
               every step, so preview will be interrupted.`}
        </p>
      </Card>

      {error && (
        <Card role="alert" className="border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {error}
        </Card>
      )}

      {current && (
        <Card className="space-y-2 p-5 text-sm">
          <div className="flex items-center gap-3">
            {running && <Activity className="h-4 w-4 animate-pulse text-primary" />}
            <span className="font-medium">{String(current.progress.message ?? current.phase)}</span>
          </div>
          <pre className="max-h-44 overflow-auto rounded bg-black/40 p-3 text-xs text-muted-foreground">{JSON.stringify(current.progress, null, 2)}</pre>
        </Card>
      )}

      {/* History beside the results, not stacked above them. The run list is a
        * picker for the table below it, so scrolling past a dozen runs to reach
        * the data you just selected made the two impossible to compare. On a
        * narrow screen it falls back to stacked. */}
      <div className="grid gap-6 lg:grid-cols-[22rem_minmax(0,1fr)] lg:items-start">
      {runs.length > 0 && (
        <Card className="p-5 lg:sticky lg:top-6">
          <div className="mb-3 text-sm font-medium">Sweep history</div>
          {/* Cap the rail so the list scrolls instead of pushing the page
            * taller than the table it selects into. */}
          <div className="space-y-2 lg:max-h-[calc(100vh-10rem)] lg:overflow-y-auto lg:pr-1">
            {runs.map((entry) => {
              const active = entry.started_unix_ms === (activeRun?.started_unix_ms ?? -1);
              const passing = entry.report.trials.filter((trial) => trial.verdict === "PASS").length;
              return (
                <button
                  key={entry.started_unix_ms}
                  type="button"
                  onClick={() => setSelectedRun(entry.started_unix_ms)}
                  className={`w-full rounded border p-3 text-left text-xs transition-colors ${active ? "border-primary bg-primary/10" : "border-border hover:bg-muted/40"}`}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
                    <span className="font-medium">{new Date(entry.completed_unix_ms).toLocaleString()}</span>
                    <span className="tabular-nums text-muted-foreground">
                      {entry.report.trials.length} trials · {passing} pass · {Math.round((entry.completed_unix_ms - entry.started_unix_ms) / 1000)}s
                    </span>
                  </div>
                  <div className="mt-1 text-muted-foreground">
                    {(entry.report.stream ?? "camera") === "tracking" ? "tracking stream" : "camera stream"} · cameras {entry.report.cameras.join(", ") || "none"} · dwell {(entry.request.dwell_ms ?? 0) / 1000}s ·{" "}
                    {entry.report.profiles.map((profile) => `${profile.resolution.toUpperCase()} ${profile.fps} FPS`).join(" · ") || "no passing profile"}
                  </div>
                  {entry.rerun_path && <div className="mt-1 truncate font-mono text-[11px] text-muted-foreground" title={entry.rerun_path}>rerun: {entry.rerun_path}</div>}
                </button>
              );
            })}
          </div>
        </Card>
      )}

      {report && (
        <div className="space-y-6">
          {report.hardware?.some((check) => check.verdict !== "PASS") && (
            /* A board that corrupts its own memory makes every row below suspect. */
            <Card className="border-red-500/40 p-5">
              <div className="text-sm font-medium text-red-400">Hardware check failed: results from these boards are not trustworthy</div>
              <ul className="mt-2 space-y-1 text-xs text-muted-foreground">
                {report.hardware.filter((check) => check.verdict !== "PASS").map((check) => (
                  <li key={check.node_id ?? check.port ?? check.mac}>
                    <span className={check.verdict === "FAIL" ? "text-red-400" : "text-amber-400"}>{check.verdict}</span>
                    {" "}node {check.node_id ?? check.port}{check.mac ? ` (${check.mac})` : ""}: {check.detail}
                  </li>
                ))}
              </ul>
            </Card>
          )}
          <Card className="p-5">
            <div className="text-sm font-medium">
              {activeRun ? `Run ${new Date(activeRun.completed_unix_ms).toLocaleString()}` : "Latest result"} · recommended settings
            </div>
            <div className="mt-3 flex flex-wrap gap-6">
              {report.profiles.length === 0 && <div className="text-sm text-muted-foreground">No configuration passed in this run.</div>}
              {report.profiles.map((profile) => (
                  <div key={profile.resolution}>
                    <div className="text-xs text-muted-foreground">
                      {RESOLUTION_LABEL[profile.resolution] ?? profile.resolution}
                    </div>
                    <div className="text-lg font-semibold tabular-nums">{profile.fps} fps</div>
                    {/* The spread is the evidence behind the number: an fps
                        recommendation with no measured spread is just a guess. */}
                    <div className="text-xs text-muted-foreground">
                      {profile.spread_median_us === null ? "no spread measured" : `${microseconds(profile.spread_median_us)} spread`}
                      {" · "}
                      {Math.round(profile.full_slot_yield * 100)}% complete
                      {" · "}
                      {profile.full_slots_per_s.toFixed(2)} full slots/s
                    </div>
                  </div>
                ))}
            </div>
            <p className="mt-3 text-xs text-muted-foreground">
              {report.cameras.length} cameras ({report.cameras.join(", ")}).
              A slot passes when every camera captures within{" "}
              {microseconds(report.estimator_window_us)} of the others.
              {activeRun?.rerun_path ? " Full per-frame data is in this run's Rerun recording." : ""}
            </p>
          </Card>

          <Card className="overflow-x-auto">
            <table className="w-full min-w-[56rem] text-sm">
              <thead className="bg-muted/40 text-xs uppercase text-muted-foreground">
                <tr>
                  <th className="px-3 py-2 text-left font-medium">Stream</th>
                  <th className="px-3 py-2 text-left font-medium">Resolution</th>
                  <th className="px-3 py-2 text-right font-medium">FPS</th>
                  <th className="px-3 py-2 text-right font-medium">Cameras</th>
                  <th className="px-3 py-2 text-right font-medium">Full slots</th>
                  <th className="px-3 py-2 text-right font-medium">Yield</th>
                  <th className="px-3 py-2 text-right font-medium">Full slots/s</th>
                  <th className="px-3 py-2 text-right font-medium">Median</th>
                  <th className="px-3 py-2 text-right font-medium">p95</th>
                  <th className="px-3 py-2 text-right font-medium">Max</th>
                  <th className="px-3 py-2 text-right font-medium">Median bytes</th>
                  <th className="px-3 py-2 text-left font-medium">Verdict</th>
                </tr>
              </thead>
              <tbody>
                {report.trials.map((trial) => {
                  const key = `${trial.stream ?? "camera"}-${trial.resolution}-${trial.fps}`;
                  const open = expanded === key;
                  return (
                  <Fragment key={key}>
                  <tr
                    className="cursor-pointer border-t border-border/60 hover:bg-muted/30"
                    onClick={() => setExpanded(open ? null : key)}
                  >
                    <td className="px-3 py-2">
                      <span className="mr-1 text-muted-foreground">{open ? "▾" : "▸"}</span>
                      {(trial.stream ?? "camera") === "tracking" ? "tracking" : "camera"}
                    </td>
                    <td className="px-3 py-2">{trial.resolution}</td>
                    <td className="px-3 py-2 text-right tabular-nums">{trial.fps}</td>
                    <td className="px-3 py-2 text-right tabular-nums" title={`nodes ${(trial.camera_ids ?? []).join(", ")}`}>
                      {trial.cameras}
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">
                      {trial.slots_all_cameras}
                      <span className="text-muted-foreground">
                        /{trial.slots_seen}
                      </span>
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">
                      {(trial.full_slot_yield * 100).toFixed(0)}%
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">{trial.full_slots_per_s.toFixed(2)}</td>
                    <td className="px-3 py-2 text-right tabular-nums">
                      {microseconds(trial.spread_median_us)}
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">
                      {microseconds(trial.spread_p95_us)}
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">{microseconds(trial.spread_max_us)}</td>
                    <td className="px-3 py-2 text-right tabular-nums">{trial.median_bytes ?? "—"}</td>
                    <td className="px-3 py-2">
                      <span
                        className={`rounded px-2 py-0.5 text-xs font-medium ${
                          VERDICT_STYLE[trial.verdict] ??
                          "bg-muted text-muted-foreground"
                        }`}
                        title={trial.reason}
                      >
                        {trial.verdict}
                      </span>
                      {trial.reason && (
                        <div className="mt-0.5 text-xs text-muted-foreground">
                          {trial.reason}
                        </div>
                      )}
                    </td>
                  </tr>
                  {open && (
                    <tr className="border-t border-border/40 bg-muted/20">
                      <td colSpan={12} className="px-3 py-3">
                        {trial.nodes?.length ? (
                          <>
                          <table className="w-full text-xs">
                            <thead className="text-muted-foreground">
                              <tr>
                                <th className="px-2 py-1 text-left font-medium">Node</th>
                                <th className="px-2 py-1 text-right font-medium">Frames</th>
                                <th className="px-2 py-1 text-right font-medium">Measured FPS</th>
                                <th className="px-2 py-1 text-right font-medium">In full slots</th>
                                <th className="px-2 py-1 text-right font-medium">Missed</th>
                                <th className="px-2 py-1 text-right font-medium">Dup</th>
                                <th className="px-2 py-1 text-right font-medium">Interval med</th>
                                <th className="px-2 py-1 text-right font-medium">Interval p95</th>
                                <th className="px-2 py-1 text-right font-medium">Interval max</th>
                                <th className="px-2 py-1 text-right font-medium">Offset med</th>
                                <th className="px-2 py-1 text-right font-medium">Bytes min/med/max</th>
                                <th className="px-2 py-1 text-right font-medium">Size</th>
                              </tr>
                            </thead>
                            <tbody>
                              {trial.nodes.map((node) => (
                                <tr key={node.node_id} className={node.frames === 0 ? "text-red-400" : ""}>
                                  <td className="px-2 py-1">node {node.node_id}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{node.frames}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{node.measured_fps.toFixed(2)}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{node.slots_present}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{node.slots_missing}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{node.duplicate_slots}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{microseconds(node.median_interval_us)}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{microseconds(node.p95_interval_us)}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{microseconds(node.max_interval_us)}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">{microseconds(node.median_offset_us)}</td>
                                  <td className="px-2 py-1 text-right tabular-nums">
                                    {node.min_bytes ?? "—"}/{node.median_bytes ?? "—"}/{node.max_bytes ?? "—"}
                                  </td>
                                  <td className="px-2 py-1 text-right tabular-nums">
                                    {node.width ? `${node.width}×${node.height}` : "—"}
                                  </td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                          {trial.telemetry?.length ? (
                            <table className="mt-3 w-full text-xs">
                              <thead className="text-muted-foreground">
                                <tr>
                                  <th className="px-2 py-1 text-left font-medium">Firmware</th>
                                  <th className="px-2 py-1 text-right font-medium">Published</th>
                                  <th className="px-2 py-1 text-right font-medium">Grab fail</th>
                                  <th className="px-2 py-1 text-right font-medium">TX drop</th>
                                  <th className="px-2 py-1 text-right font-medium">TX sent</th>
                                  <th className="px-2 py-1 text-right font-medium">Trig fail</th>
                                  <th className="px-2 py-1 text-right font-medium">Queue max</th>
                                  <th className="px-2 py-1 text-right font-medium">Pre-copy skip</th>
                                  <th className="px-2 py-1 text-right font-medium">RSSI</th>
                                  <th className="px-2 py-1 text-right font-medium">PSRAM free</th>
                                </tr>
                              </thead>
                              <tbody>
                                {trial.telemetry.map((item) => (
                                  <tr key={item.node_id} className={item.error ? "text-amber-400" : ""}>
                                    <td className="px-2 py-1">
                                      node {item.node_id}
                                      {item.error && <span className="ml-1 text-[10px]">({item.error})</span>}
                                    </td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.frames_published ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.grab_failures ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.transport_drops ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.tx_sent ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.trigger_failures ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{microseconds(item.queue_age_max_us)}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.admission_skipped_before_copy ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">{item.rssi_dbm ?? "—"}</td>
                                    <td className="px-2 py-1 text-right tabular-nums">
                                      {item.psram_free ? `${(item.psram_free / 1024).toFixed(0)}k` : "—"}
                                    </td>
                                  </tr>
                                ))}
                              </tbody>
                            </table>
                          ) : null}
                          </>
                        ) : (
                          <span className="text-xs text-muted-foreground">
                            No per-node telemetry recorded for this trial (it never started).
                          </span>
                        )}
                      </td>
                    </tr>
                  )}
                  </Fragment>
                  );
                })}
              </tbody>
            </table>
          </Card>
        </div>
      )}
      </div>
    </div>
  );
}
