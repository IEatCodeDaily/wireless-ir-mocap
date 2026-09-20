"use client";

/* Sync sweep: which resolution/fps combinations actually hold frame sync.
 *
 * This is the evidence page for the FTM timesync claim. Frame rate is not
 * evidence - a node can report a healthy fps while its frames land in
 * different trigger slots from everyone else's. What matters is the capture
 * spread within one slot, and how often every camera lands in a slot together.
 */
import { useState } from "react";
import { Activity, Loader2, Play } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";

const RESOLUTIONS = ["qvga", "vga", "hd"] as const;
const RESOLUTION_LABEL: Record<string, string> = {
  qvga: "320×240 (QVGA)",
  vga: "640×480 (VGA)",
  hd: "1280×720 (HD)",
};

interface SyncTrial {
  resolution: string;
  fps: number;
  cameras: number;
  slots_seen: number;
  slots_all_cameras: number;
  full_slot_yield: number;
  full_slots_per_s: number;
  spread_median_us: number | null;
  spread_p95_us: number | null;
  spread_max_us: number | null;
  median_bytes: number | null;
  verdict: string;
  reason: string;
}

interface SyncProfile {
  resolution: string;
  fps: number;
  spread_median_us: number | null;
  full_slot_yield: number;
  full_slots_per_s: number;
}

interface SyncSweepReport {
  estimator_window_us: number;
  cameras: number[];
  trials: SyncTrial[];
  /* Single recommendation source: `best` (pure max fps) was removed because
   * it could contradict the yield-aware profiles below. */
  profiles: SyncProfile[];
}

const VERDICT_STYLE: Record<string, string> = {
  PASS: "bg-emerald-500/15 text-emerald-400",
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
  const [running, setRunning] = useState(false);
  const [report, setReport] = useState<SyncSweepReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  const estimateMinutes = () => {
    const perTrial = dwellSeconds * 2 + 18; // dwell + measure + mode change
    const trials = selected.reduce(
      (total, res) => total + (res === "qvga" ? 6 : res === "vga" ? 5 : 4),
      0
    );
    return Math.max(1, Math.round((trials * perTrial) / 60));
  };

  async function runSweep() {
    setRunning(true);
    setError(null);
    setReport(null);
    try {
      const response = await fetch("/api/camera/sync-sweep", {
        method: "POST",
        headers: { "Content-Type": "application/json", "x-mocap-studio": "1" },
        body: JSON.stringify({
          resolutions: selected,
          dwell_ms: dwellSeconds * 1000,
        }),
      });
      const text = await response.text();
      if (!response.ok) throw new Error(text || response.statusText);
      setReport(JSON.parse(text) as SyncSweepReport);
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setRunning(false);
    }
  }

  return (
    <div className="space-y-6 p-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">Sync sweep</h1>
        <p className="mt-1 max-w-3xl text-sm text-muted-foreground">
          Finds the highest frame rate each resolution can sustain while every
          camera still captures at the same instant. Scored on the capture
          spread inside a trigger slot — frame rate alone is not evidence of
          synchronization.
        </p>
      </div>

      <Card className="space-y-4 p-5">
        <div className="flex flex-wrap items-end gap-6">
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
            <label htmlFor="dwell" className="block text-sm font-medium">
              Dwell per step
            </label>
            <div className="flex items-center gap-2">
              <input
                id="dwell"
                type="range"
                min={8}
                max={45}
                step={1}
                value={dwellSeconds}
                disabled={running}
                onChange={(event) => setDwellSeconds(Number(event.target.value))}
                className="w-40"
              />
              <span className="w-12 text-sm tabular-nums">{dwellSeconds}s</span>
            </div>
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
        <Card className="border-red-500/40 bg-red-500/5 p-4 text-sm text-red-400">
          {error}
        </Card>
      )}

      {running && !report && (
        <Card className="flex items-center gap-3 p-5 text-sm text-muted-foreground">
          <Activity className="h-4 w-4 animate-pulse text-primary" />
          Driving the fleet through each configuration. Results appear when the
          sweep completes.
        </Card>
      )}

      {report && (
        <>
          <Card className="p-5">
            <div className="text-sm font-medium">Recommended settings</div>
            <div className="mt-3 flex flex-wrap gap-6">
              {RESOLUTIONS.filter((res) => selected.includes(res)).map((res) => {
                const profile = report.profiles.find((p) => p.resolution === res);
                return (
                  <div key={res}>
                    <div className="text-xs text-muted-foreground">
                      {RESOLUTION_LABEL[res]}
                    </div>
                    <div className="text-lg font-semibold tabular-nums">
                      {profile ? `${profile.fps} fps` : "none passed"}
                    </div>
                    {/* The spread is the evidence behind the number: an fps
                        recommendation with no measured spread is just a guess. */}
                    {profile && (
                      <div className="text-xs text-muted-foreground">
                        {profile.spread_median_us === null
                          ? "no spread measured"
                          : `${microseconds(profile.spread_median_us)} spread`}
                        {" · "}
                        {Math.round(profile.full_slot_yield * 100)}% complete
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
            <p className="mt-3 text-xs text-muted-foreground">
              {report.cameras.length} cameras ({report.cameras.join(", ")}).
              A slot passes when every camera captures within{" "}
              {microseconds(report.estimator_window_us)} of the others.
            </p>
          </Card>

          <Card className="overflow-hidden">
            <table className="w-full text-sm">
              <thead className="bg-muted/40 text-xs uppercase text-muted-foreground">
                <tr>
                  <th className="px-4 py-2 text-left font-medium">Resolution</th>
                  <th className="px-4 py-2 text-right font-medium">FPS</th>
                  <th className="px-4 py-2 text-right font-medium">Full slots</th>
                  <th className="px-4 py-2 text-right font-medium">Yield</th>
                  <th className="px-4 py-2 text-right font-medium">Median spread</th>
                  <th className="px-4 py-2 text-right font-medium">p95 spread</th>
                  <th className="px-4 py-2 text-left font-medium">Verdict</th>
                </tr>
              </thead>
              <tbody>
                {report.trials.map((trial) => (
                  <tr
                    key={`${trial.resolution}-${trial.fps}`}
                    className="border-t border-border/60"
                  >
                    <td className="px-4 py-2">{trial.resolution}</td>
                    <td className="px-4 py-2 text-right tabular-nums">{trial.fps}</td>
                    <td className="px-4 py-2 text-right tabular-nums">
                      {trial.slots_all_cameras}
                      <span className="text-muted-foreground">
                        /{trial.slots_seen}
                      </span>
                    </td>
                    <td className="px-4 py-2 text-right tabular-nums">
                      {(trial.full_slot_yield * 100).toFixed(0)}%
                    </td>
                    <td className="px-4 py-2 text-right tabular-nums">
                      {microseconds(trial.spread_median_us)}
                    </td>
                    <td className="px-4 py-2 text-right tabular-nums">
                      {microseconds(trial.spread_p95_us)}
                    </td>
                    <td className="px-4 py-2">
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
                ))}
              </tbody>
            </table>
          </Card>
        </>
      )}
    </div>
  );
}
