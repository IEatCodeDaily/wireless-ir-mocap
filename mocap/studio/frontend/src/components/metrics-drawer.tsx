"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { PanelRightClose, PanelRightOpen, RefreshCw, Trash2 } from "lucide-react";
import { api } from "@/lib/api";
import type { NodeState } from "@/lib/api";
import { STUDIO_EVENT } from "@/lib/store";

/** One entry in the command/reply diagnostics stream. */
type DiagnosticsLine = {
  id: number;
  direction: "sent" | "reply" | "error";
  target: string;
  text: string;
  at_ms: number;
};

/* Per-node detail drawer.
 *
 * Reads the registry for link/sync state and polls `cam stats` + `cam tune`
 * over the existing raw-command endpoint, so it needs no new server routes.
 * `cam tune` now also reports the sensor's RESOLVED exposure and gain, which
 * is the only way to see what auto-exposure actually settled on. */

type NodeDetail = {
  tune: Record<string, string>;
  live: Record<string, string>;
  track: Record<string, string>;
  error?: string;
};

/** Parse `key=value` pairs out of one firmware status line. */
function parseKeyValues(text: string, prefix: string): Record<string, string> {
  const line = text
    .split("\n")
    .map((entry) => entry.trim())
    .find((entry) => entry.startsWith(prefix));
  if (!line) return {};
  const out: Record<string, string> = {};
  for (const token of line.slice(prefix.length).trim().split(/\s+/)) {
    const split = token.indexOf("=");
    if (split > 0) out[token.slice(0, split)] = token.slice(split + 1);
  }
  return out;
}

function Row({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="flex items-baseline justify-between gap-3 py-0.5">
      <span className="text-[11px] text-muted-foreground">{label}</span>
      <span className="font-mono text-[11px] tabular-nums text-foreground">
        {value}
        {hint ? <span className="ml-1 text-muted-foreground">{hint}</span> : null}
      </span>
    </div>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="border-t border-border px-3 py-2 first:border-t-0">
      <div className="mb-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
        {title}
      </div>
      {children}
    </div>
  );
}

export function MetricsDrawer() {
  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<"metrics" | "diagnostics">("metrics");
  const [nodes, setNodes] = useState<NodeState[]>([]);
  const [details, setDetails] = useState<Record<string, NodeDetail>>({});
  const [busy, setBusy] = useState(false);
  const [lines, setLines] = useState<DiagnosticsLine[]>([]);
  const lineIdRef = useRef(0);
  /* Drawer width is dragged, not fixed: 320 px was too narrow to read a
   * `cam stats` reply without wrapping every line. Persisted so the size
   * survives a reload. */
  const [width, setWidth] = useState(() => {
    const saved = Number(localStorage.getItem("mocap.drawerWidth"));
    return Number.isFinite(saved) && saved >= 280 ? Math.min(saved, 1200) : 380;
  });
  const dragRef = useRef<{ startX: number; startWidth: number } | null>(null);

  useEffect(() => {
    localStorage.setItem("mocap.drawerWidth", String(width));
  }, [width]);

  /* Pointer events on window, not the handle: a fast drag outruns the 6 px
   * handle and would otherwise drop the gesture. */
  useEffect(() => {
    const onMove = (event: PointerEvent) => {
      const drag = dragRef.current;
      if (!drag) return;
      const delta = drag.startX - event.clientX;
      setWidth(Math.min(1200, Math.max(280, drag.startWidth + delta)));
    };
    const onUp = () => {
      dragRef.current = null;
      document.body.style.userSelect = "";
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
  }, []);

  /* Subscribe to the studio event stream for command/reply diagnostics, and
   * seed from the server's backlog so a drawer opened after traffic already
   * happened shows history instead of an empty pane. */
  useEffect(() => {
    let cancelled = false;
    void api.getDiagnostics().then((backlog) => {
      if (cancelled || backlog.length === 0) return;
      setLines((previous) =>
        previous.length > 0
          ? previous
          : backlog.slice(-300).map((line) => ({ ...line, id: ++lineIdRef.current })),
      );
    });
    const onEvent = (raw: Event) => {
      const event = (raw as CustomEvent<{ event: string; payload: unknown }>).detail;
      if (event.event !== "diagnostics") return;
      const payload = event.payload as Omit<DiagnosticsLine, "id">;
      setLines((previous) => {
        const next = [...previous, { ...payload, id: ++lineIdRef.current }];
        /* ponytail: fixed 300-line ring; add virtualisation if this ever
         * needs to hold a full session's traffic. */
        return next.length > 300 ? next.slice(next.length - 300) : next;
      });
    };
    window.addEventListener(STUDIO_EVENT, onEvent);
    return () => {
      cancelled = true;
      window.removeEventListener(STUDIO_EVENT, onEvent);
    };
  }, []);

  const refresh = useCallback(async () => {
    setBusy(true);
    try {
      const list = await api.getNodes();
      setNodes(list);
      const collected: Record<string, NodeDetail> = {};
      /* Per-node reads are independent; run them together so the drawer does
       * not pay node_count x round trip on every refresh. */
      await Promise.all(
        list
          .filter((node) => node.node_id !== null && node.node_id !== undefined)
          .map(async (node) => {
            try {
              const [stats, tune] = await Promise.all([
                api.rawCommand(node.port, "cam stats"),
                api.rawCommand(node.port, "cam tune"),
              ]);
              collected[node.port] = {
                tune: parseKeyValues(tune, "tune:"),
                live: parseKeyValues(tune, "live:"),
                track: parseKeyValues(stats, "track:"),
              };
            } catch (error: unknown) {
              collected[node.port] = {
                tune: {},
                live: {},
                track: {},
                error: error instanceof Error ? error.message : String(error),
              };
            }
          }),
      );
      setDetails(collected);
    } catch {
      // Registry unavailable; keep the last good snapshot rather than blanking.
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    if (!open || tab !== "metrics") return;
    void refresh();
    const timer = setInterval(() => void refresh(), 4000);
    return () => clearInterval(timer);
  }, [open, tab, refresh]);

  if (!open) {
    return (
      <button
        type="button"
        aria-label="Open node metrics"
        onClick={() => setOpen(true)}
        className="fixed right-0 top-1/2 z-40 -translate-y-1/2 rounded-l-md border border-r-0 border-border bg-card px-2 py-3 text-muted-foreground shadow hover:text-foreground"
      >
        <PanelRightOpen className="h-4 w-4" />
      </button>
    );
  }

  return (
    <aside
      className="fixed right-0 top-0 z-40 flex h-screen flex-col border-l border-border bg-card shadow-xl"
      style={{ width }}
    >
      {/* Drag handle. role=separator with arrow keys so the drawer is
        * resizable without a pointer. */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize metrics drawer"
        aria-valuenow={width}
        aria-valuemin={280}
        aria-valuemax={1200}
        tabIndex={0}
        onPointerDown={(event) => {
          dragRef.current = { startX: event.clientX, startWidth: width };
          document.body.style.userSelect = "none";
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowLeft") setWidth((w) => Math.min(1200, w + 24));
          else if (event.key === "ArrowRight") setWidth((w) => Math.max(280, w - 24));
          else return;
          event.preventDefault();
        }}
        className="absolute left-0 top-0 h-full w-1.5 cursor-col-resize hover:bg-primary/40 focus:bg-primary/60 focus:outline-none"
      />
      <div className="flex items-center justify-between border-b border-border px-3 py-2">
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setTab("metrics")}
            className={`rounded px-2 py-0.5 text-xs font-semibold ${
              tab === "metrics" ? "bg-muted text-foreground" : "text-muted-foreground"
            }`}
          >
            Metrics
          </button>
          <button
            type="button"
            onClick={() => setTab("diagnostics")}
            className={`rounded px-2 py-0.5 text-xs font-semibold ${
              tab === "diagnostics" ? "bg-muted text-foreground" : "text-muted-foreground"
            }`}
          >
            Diagnostics
            {lines.length > 0 ? (
              <span className="ml-1 font-mono text-[10px] text-muted-foreground">
                {lines.length}
              </span>
            ) : null}
          </button>
        </div>
        <div className="flex items-center gap-1">
          {tab === "diagnostics" ? (
            <button
              type="button"
              aria-label="Clear diagnostics"
              onClick={() => setLines([])}
              className="rounded p-1 text-muted-foreground hover:text-foreground"
            >
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          ) : (
            <button
              type="button"
              aria-label="Refresh node metrics"
              onClick={() => void refresh()}
              className="rounded p-1 text-muted-foreground hover:text-foreground"
            >
              <RefreshCw className={`h-3.5 w-3.5 ${busy ? "animate-spin" : ""}`} />
            </button>
          )}
          <button
            type="button"
            aria-label="Close node metrics"
            onClick={() => setOpen(false)}
            className="rounded p-1 text-muted-foreground hover:text-foreground"
          >
            <PanelRightClose className="h-4 w-4" />
          </button>
        </div>
      </div>

      {tab === "diagnostics" ? (
        <div className="flex-1 overflow-auto px-2 py-1">
          {lines.length === 0 ? (
            <p className="px-1 py-4 text-xs text-muted-foreground">
              No traffic yet. Every command the server sends to a node, and its reply, appears
              here while this drawer is open.
            </p>
          ) : (
            lines
              .slice()
              .reverse()
              .map((line) => (
                <div key={line.id} className="border-b border-border/50 py-1">
                  <div className="flex items-baseline justify-between gap-2">
                    <span
                      className={`font-mono text-[10px] font-semibold ${
                        line.direction === "sent"
                          ? "text-sky-500"
                          : line.direction === "error"
                            ? "text-destructive"
                            : "text-emerald-500"
                      }`}
                    >
                      {line.direction === "sent" ? "→" : line.direction === "error" ? "✕" : "←"}{" "}
                      {line.target}
                    </span>
                    <span className="font-mono text-[10px] text-muted-foreground">
                      {new Date(line.at_ms).toLocaleTimeString()}
                    </span>
                  </div>
                  <pre className="whitespace-pre-wrap break-all font-mono text-[10px] leading-snug text-foreground">
                    {line.text}
                  </pre>
                </div>
              ))
          )}
        </div>
      ) : (
      <div className="flex-1 overflow-auto">
        {nodes.length === 0 ? (
          <p className="px-3 py-4 text-xs text-muted-foreground">No nodes discovered.</p>
        ) : (
          nodes.map((node) => {
            const detail = details[node.port];
            const live = detail?.live ?? {};
            const tune = detail?.tune ?? {};
            const track = detail?.track ?? {};
            const frames = Number(track.frames ?? 0);
            const markers = Number(track.markers ?? 0);
            const perFrame = frames > 0 ? (markers / frames).toFixed(2) : "-";
            return (
              <div key={node.port} className="border-b border-border pb-1">
                <div className="flex items-center justify-between bg-muted/40 px-3 py-1.5">
                  <span className="text-xs font-semibold">
                    node {node.node_id ?? "?"}{" "}
                    <span className="font-normal text-muted-foreground">{node.role}</span>
                  </span>
                  <span
                    className={`text-[10px] ${node.online ? "text-emerald-500" : "text-destructive"}`}
                  >
                    {node.online ? "online" : "offline"}
                  </span>
                </div>

                <Section title="link">
                  <Row label="address" value={node.ip_address || node.port} />
                  <Row label="transport" value={node.connection ?? "-"} />
                  <Row label="camera" value={node.camera_running ? "running" : "idle"} />
                </Section>

                <Section title="clock sync">
                  <Row label="valid" value={node.sync_valid ? "yes" : "no"} />
                  <Row label="drift" value={`${node.drift_ppm ?? "-"}`} hint="ppm" />
                  <Row label="residual σ" value={`${node.resid_ns_std ?? "-"}`} hint="ns" />
                  <Row label="rtt median" value={`${node.rtt_med_ns ?? "-"}`} hint="ns" />
                </Section>

                <Section title="sensor (resolved)">
                  {/* Requested values read back as -1 under auto; these are the
                      registers the sensor actually settled on. */}
                  <Row
                    label="exposure"
                    value={live.exposure_rows ?? "-"}
                    hint={live.exposure_rows ? "rows" : undefined}
                  />
                  <Row label="gain" value={live.gain ?? "-"} />
                  <Row label="HTS / VTS" value={`${live.hts ?? "-"} / ${live.vts ?? "-"}`} />
                </Section>

                <Section title="sensor (requested)">
                  <Row
                    label="exposure"
                    value={tune.exposure === "-1" ? "auto" : (tune.exposure ?? "-")}
                  />
                  <Row label="gain" value={tune.gain === "-1" ? "auto" : (tune.gain ?? "-")} />
                  <Row label="white balance" value={tune.wb ?? "-"} />
                  <Row label="jpeg quality" value={tune.quality ?? "-"} />
                </Section>

                <Section title="tracking">
                  <Row label="running" value={track.running === "1" ? "yes" : "no"} />
                  <Row label="measured" value={track.measured ?? "-"} hint="fps" />
                  <Row label="frames" value={track.frames ?? "-"} />
                  <Row label="markers/frame" value={perFrame} />
                  <Row label="frame peak" value={track.peak ?? "-"} />
                  <Row label="bright frames" value={track.bright_frames ?? "-"} />
                  <Row label="capture fails" value={track.capture_fail ?? "-"} />
                  <Row label="truncated" value={track.truncated ?? "-"} />
                </Section>

                {detail?.error ? (
                  <p className="px-3 py-1 text-[10px] text-destructive">{detail.error}</p>
                ) : null}
              </div>
            );
          })
        )}
      </div>
      )}
    </aside>
  );
}
