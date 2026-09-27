import { useCallback, useEffect, useRef, useState } from "react";
import { WebViewer } from "@rerun-io/web-viewer";
import { useNavigate, useSearch } from "@tanstack/react-router";

import { blueprintFor } from "./blueprint-select";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";

/* Recordings live under MOCAP_RECORDING_DIR/rerun and the studio serves them at
 * /recordings/rerun/<name>.
 *
 * The viewer is Rerun's own web build, bundled into this frontend rather than
 * loaded from app.rerun.io. The hosted viewer cannot work here: it is served
 * over HTTPS while the studio is plain HTTP on 127.0.0.1, and browsers refuse
 * HTTPS->HTTP subresource fetches outright. No server header can override
 * that, so a same-origin bundle is the only correct option - and it keeps the
 * rig working without internet access. */

type Recording = {
  name: string;
  bytes: number;
  modified: number;
  url: string;
  source: string;
};

/* Only these blueprints exist; `source` is parsed from a filename and can be
 * any label, so selection lives in its own module with a check beside it. */
function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatWhen(seconds: number): string {
  if (!seconds) return "";
  return new Date(seconds * 1000).toLocaleString();
}

export default function RecordingsPage() {
  const [items, setItems] = useState<Recording[]>([]);
  const [selected, setSelected] = useState<Recording | null>(null);
  const [filter, setFilter] = useState<string>("all");
  const [err, setErr] = useState("");
  const [deleting, setDeleting] = useState<string | null>(null);
  const host = useRef<HTMLDivElement | null>(null);
  const pane = useRef<HTMLDivElement | null>(null);
  const viewer = useRef<WebViewer | null>(null);

  const refresh = useCallback(async () => {
    try {
      const response = await fetch("/api/recording/list");
      if (!response.ok) throw new Error(`list failed: ${response.status}`);
      const body = (await response.json()) as { recordings?: Recording[] };
      setItems(body.recordings ?? []);
      setErr("");
    } catch (error) {
      setErr(error instanceof Error ? error.message : String(error));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  /* `?open=<name>` (the record toggle's link) opens that file once it is listed. */
  const { open } = useSearch({ from: "/recordings" });
  const navigate = useNavigate({ from: "/recordings" });
  useEffect(() => {
    const match = open && items.find((item) => item.name === open);
    if (match) setSelected((current) => current ?? match);
  }, [open, items]);

  const remove = useCallback(
    async (item: Recording) => {
      if (!window.confirm(`Delete ${item.name} (${formatBytes(item.bytes)})?`)) return;
      setDeleting(item.name);
      try {
        const response = await fetch("/api/recording/delete", {
          method: "POST",
          headers: { "Content-Type": "application/json", "x-mocap-studio": "1" },
          body: JSON.stringify({ name: item.name }),
        });
        if (!response.ok) throw new Error((await response.text()) || `delete failed: ${response.status}`);
        /* Clear the viewer if the open recording just went away, otherwise it
         * keeps showing a file that no longer exists. */
        if (selected?.name === item.name) setSelected(null);
        if (open === item.name) void navigate({ search: {}, replace: true });
        await refresh();
        setErr("");
      } catch (error) {
        setErr(error instanceof Error ? error.message : String(error));
      } finally {
        setDeleting(null);
      }
    },
    [refresh, selected, open, navigate],
  );

  /* One viewer instance for the page; switching recordings swaps the loaded
   * file rather than tearing down the canvas and its WebGPU context.
   *
   * The blueprint is loaded ALONGSIDE the recording. Without one Rerun
   * auto-creates a view per entity leaf, so camera/skew_us/node0..node3
   * become four separate tiles and the spread between nodes - the sync
   * quality the whole metric-first layout exists to show - has to be
   * compared by eye across panels. The blueprint states one chart per
   * metric instead. It is matched to the recording by application id, so a
   * mismatched or missing file is ignored by the viewer rather than
   * breaking playback - hence loading it is best-effort. */
  useEffect(() => {
    /* No selection (e.g. the open file was deleted): drop the viewer so it
     * cannot keep playing a file that no longer exists. */
    if (!selected) {
      viewer.current?.stop();
      viewer.current = null;
      return;
    }
    if (!host.current) return;
    const url = new URL(selected.url, window.location.origin).href;
    const blueprint = new URL(
      `/blueprints/${blueprintFor(selected.source ?? "preview")}.rbl`,
      window.location.origin,
    ).href;
    const sources = [blueprint, url];
    let cancelled = false;

    if (!viewer.current) {
      const instance = new WebViewer();
      viewer.current = instance;
      instance
        .start(sources, host.current, { hide_welcome_screen: true })
        .catch((error: unknown) => {
          if (!cancelled) setErr(error instanceof Error ? error.message : String(error));
        });
    } else {
      viewer.current.open(sources);
    }

    return () => {
      cancelled = true;
    };
  }, [selected]);

  /* The viewer sizes its canvas once, on start, and never follows the
   * container: measured 640x360 fixed inside a 718x505 host, with both the
   * width/height attributes and the inline CSS pinned. Drive it from a
   * ResizeObserver so the drawing buffer tracks the element it lives in.
   *
   * ponytail: reaches into the viewer's own canvas because the published API
   * exposes no resize call. If a later release adds one, use that instead. */
  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const fit = () => {
      const canvas = element.querySelector("canvas");
      if (!canvas) return;
      const width = element.clientWidth;
      const height = element.clientHeight;
      if (width < 1 || height < 1) return;
      const dpr = window.devicePixelRatio || 1;
      canvas.style.width = "100%";
      canvas.style.height = "100%";
      const bufferW = Math.round(width * dpr);
      const bufferH = Math.round(height * dpr);
      if (canvas.width !== bufferW || canvas.height !== bufferH) {
        canvas.width = bufferW;
        canvas.height = bufferH;
        window.dispatchEvent(new Event("resize"));
      }
    };
    const observer = new ResizeObserver(fit);
    observer.observe(element);
    /* The canvas appears asynchronously once wasm boots, so watch for it. */
    const mutations = new MutationObserver(fit);
    mutations.observe(element, { childList: true, subtree: true });
    fit();
    return () => {
      observer.disconnect();
      mutations.disconnect();
    };
  }, []);

  useEffect(() => {
    return () => {
      viewer.current?.stop();
      viewer.current = null;
    };
  }, []);

  const sources = ["all", ...Array.from(new Set(items.map((i) => i.source))).sort()];
  const shown = filter === "all" ? items : items.filter((i) => i.source === filter);

  return (
    /* h-full works because the layout now resolves a height; no need to
     * subtract the padding by hand. */
    /* -m-6 cancels the layout's p-6: this page fills the window rather
     * than sitting inside the standard page padding, and a nested <main>
     * would be invalid anyway since the layout already renders one. */
    <div className="flex h-full flex-col gap-4 -m-6 p-4">
      <header className="flex flex-wrap items-center gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Recordings</h1>
        <NativeSelect
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          aria-label="Filter by source"
        >
          {sources.map((source) => (
            <option key={source} value={source}>
              {source}
            </option>
          ))}
        </NativeSelect>
        <Button variant="outline" onClick={() => void refresh()}>
          Refresh
        </Button>
        {/* Native Fullscreen API - no library, and it escapes the sidebar
          * entirely, which a CSS-only "fullscreen" cannot do. */}
        <Button variant="outline" onClick={() => void pane.current?.requestFullscreen?.()} disabled={!selected}>
          Fullscreen
        </Button>
        <span className="text-sm text-muted-foreground">
          {shown.length} recording{shown.length === 1 ? "" : "s"}
        </span>
        {err && <span role="alert" className="text-sm text-destructive">{err}</span>}
      </header>

      <div className="flex min-h-0 flex-1 gap-4">
        <ul className="w-72 shrink-0 overflow-y-auto rounded-lg border border-border/70 p-2">
          {shown.length === 0 ? (
            <li className="p-2 text-sm text-muted-foreground">
              No recordings yet. Use the record toggle on the camera page.
            </li>
          ) : (
            shown.map((item) => (
              <li key={item.name} className="flex items-start gap-1">
                <button
                  type="button"
                  onClick={() => setSelected(item)}
                  aria-current={selected?.name === item.name ? "true" : undefined}
                  className={`min-w-0 flex-1 rounded px-2 py-1 text-left text-sm ${
                    selected?.name === item.name ? "bg-muted font-medium" : "hover:bg-muted/50"
                  }`}
                >
                  <span className="block truncate">{item.name}</span>
                  <span className="block text-xs text-muted-foreground">
                    {formatBytes(item.bytes)} · {formatWhen(item.modified)}
                  </span>
                </button>
                {/* Deleting frees real disk: sweeps run hundreds of MB each.
                  * confirm() is the native guard - no dialog component needed
                  * for an action this rare. */}
                <button
                  type="button"
                  aria-label={`Delete ${item.name}`}
                  title={`Delete ${item.name}`}
                  onClick={() => void remove(item)}
                  disabled={deleting === item.name}
                  className="shrink-0 rounded px-2 py-1 text-sm text-muted-foreground hover:bg-red-500/10 hover:text-red-500 disabled:opacity-40"
                >
                  {deleting === item.name ? "…" : "✕"}
                </button>
              </li>
            ))
          )}
        </ul>

        <div
          ref={pane}
          className="flex min-h-0 flex-1 flex-col rounded-lg border border-border/70 bg-background"
        >
        <div
          ref={host}
          className="min-h-0 flex-1"
          data-testid="rerun-viewer-host"
        >
          {!selected && (
            <p className="grid h-full place-items-center p-4 text-sm text-muted-foreground">
              Select a recording to play it back.
            </p>
          )}
        </div>
        </div>
      </div>
    </div>
  );
}
