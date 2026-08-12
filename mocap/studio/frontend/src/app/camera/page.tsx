"use client";

import { useEffect, useState } from "react";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Usb, Wifi, Lightbulb } from "lucide-react";

function CameraTile({
  port,
  ip,
  role,
  nodeId,
  connection,
}: {
  port: string;
  ip: string | null;
  role: string;
  nodeId: number | null;
  connection: string;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [err, setErr] = useState("");

  useEffect(() => {
    let mounted = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let inFlight = false;
    async function pull() {
      if (inFlight) return;
      inFlight = true;
      try {
        const u = await api.frameUrl(port, ip ?? "");
        if (!mounted) {
          URL.revokeObjectURL(u);
          return;
        }
        setUrl((prev) => {
          if (prev) URL.revokeObjectURL(prev);
          return u;
        });
        setErr("");
      } catch (e: any) {
        if (mounted) setErr(e.message || String(e));
      } finally {
        inFlight = false;
      }
    }
    async function loop() {
      await pull();
      if (mounted) timer = setTimeout(loop, 500);
    }
    loop();
    return () => {
      mounted = false;
      if (timer) clearTimeout(timer);
      setUrl((prev) => {
        if (prev) URL.revokeObjectURL(prev);
        return null;
      });
    };
  }, [port, ip]);

  return (
    <Card className="overflow-hidden">
      <div className="flex items-center justify-between px-3 py-2 border-b border-border">
        <div className="flex items-center gap-2">
          <span className="font-mono text-xs font-medium">{port}</span>
          <Badge variant={role === "MASTER" ? "default" : "secondary"} className="text-[10px]">
            {role}
          </Badge>
          {nodeId !== null && (
            <span className="text-[10px] text-muted-foreground">id={nodeId}</span>
          )}
        </div>
        <div className="flex items-center gap-2 text-muted-foreground">
          {connection === "both" ? (
            <span className="flex gap-0.5">
              <Usb className="h-3 w-3" />
              <Wifi className="h-3 w-3" />
            </span>
          ) : connection === "usb" ? (
            <Usb className="h-3 w-3" />
          ) : (
            <Wifi className="h-3 w-3" />
          )}
          <button
            title="Identify (blink LED)"
            onClick={() => api.identify(port).catch(() => {})}
          >
            <Lightbulb className="h-3 w-3" />
          </button>
        </div>
      </div>
      <div className="aspect-[4/3] bg-black flex items-center justify-center">
        {url ? (
          // eslint-disable-next-line @next/next/no-img-element
          <img src={url} alt={port} className="w-full h-full object-contain" />
        ) : err ? (
          <span className="text-xs text-red-400 px-4 text-center">
            {err.includes("os error 10061") || err.toLowerCase().includes("connection")
              ? "no stream (put node in frame_sync or `cam on`)"
              : err}
          </span>
        ) : (
          <span className="text-xs text-muted-foreground">connecting…</span>
        )}
      </div>
    </Card>
  );
}

export default function CameraPage() {
  const nodes = useStore((s) => s.nodes);
  const cams = nodes.filter((n) => n.ip_address);

  return (
    <div className="space-y-4">
      <div>
        <h1 className="text-2xl font-bold tracking-tight">Camera</h1>
        <p className="text-sm text-muted-foreground">
          Live JPEG pull from each node&apos;s TCP:8080 stream (~2 fps). A node only
          appears here once it has a Wi-Fi IP; put it in <code>frame_sync</code> or{" "}
          <code>cam on</code> to serve frames.
        </p>
      </div>
      {cams.length === 0 ? (
        <div className="rounded-lg border border-border p-8 text-center text-muted-foreground">
          No nodes with a Wi-Fi IP yet — waiting for discovery…
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {cams.map((n) => (
            <CameraTile
              key={n.port}
              port={n.port}
              ip={n.ip_address}
              role={n.role}
              nodeId={n.node_id}
              connection={n.connection}
            />
          ))}
        </div>
      )}
    </div>
  );
}
