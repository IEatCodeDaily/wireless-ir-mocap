import { useCallback, useEffect, useState } from "react";

/* Recordings live under MOCAP_RECORDING_DIR/rerun and are served by the studio
 * itself at /recordings/rerun/<name>. The viewer is Rerun's own hosted web
 * build pointed at that URL - it reads .rrd natively, so there is nothing to
 * parse or render here.
 *
 * ponytail: the hosted viewer needs internet access. Vendor rerun's web build
 * into the frontend only if the rig has to work fully offline. */
const VIEWER = "https://app.rerun.io/version/0.38.1/index.html";

type Recording = {
  name: string;
  bytes: number;
  modified: number;
  url: string;
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function RecordingViewer() {
  const [items, setItems] = useState<Recording[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [err, setErr] = useState("");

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

  /* The viewer fetches the .rrd itself, so it needs an absolute URL. */
  const src = selected
    ? `${VIEWER}?url=${encodeURIComponent(new URL(selected, window.location.origin).href)}`
    : null;

  return (
    <section className="flex flex-col gap-3">
      <header className="flex items-center gap-3">
        <h2 className="text-lg font-semibold">Recordings</h2>
        <button
          type="button"
          onClick={() => void refresh()}
          className="rounded border px-2 py-1 text-sm"
        >
          Refresh
        </button>
        {err && <span className="text-sm text-red-600">{err}</span>}
      </header>

      {items.length === 0 ? (
        <p className="text-sm text-neutral-500">
          No recordings yet. Start one with the record toggle, then refresh.
        </p>
      ) : (
        <ul className="flex flex-col gap-1">
          {items.map((item) => (
            <li key={item.name}>
              <button
                type="button"
                onClick={() => setSelected(item.url)}
                aria-current={selected === item.url ? "true" : undefined}
                className={`w-full rounded px-2 py-1 text-left text-sm ${
                  selected === item.url ? "bg-neutral-200 font-medium" : "hover:bg-neutral-100"
                }`}
              >
                {item.name}
                <span className="ml-2 text-neutral-500">{formatBytes(item.bytes)}</span>
              </button>
            </li>
          ))}
        </ul>
      )}

      {src && (
        <iframe
          src={src}
          title="Rerun viewer"
          className="h-[70vh] w-full rounded border"
        />
      )}
    </section>
  );
}
