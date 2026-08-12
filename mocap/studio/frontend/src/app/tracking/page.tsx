"use client";

import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Card } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Play, Square } from "lucide-react";

interface MarkerData {
  x: number;
  y: number;
  area: number;
  peak: number;
}

interface CentroidEvent {
  camera_id: number;
  sequence: number;
  capture_us: number;
  markers: MarkerData[];
}

interface CamState {
  camera_id: number;
  sequence: number;
  count: number;
  markers: MarkerData[];
  last_update: number;
}

export default function TrackingPage() {
  const nodes = useStore((s) => s.nodes);
  const [running, setRunning] = useState(false);
  const [cams, setCams] = useState<Record<number, CamState>>({});
  const [totalFrames, setTotalFrames] = useState(0);
  const unlistenRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    let mounted = true;
    listen<CentroidEvent>("centroids", (e) => {
      if (!mounted) return;
      const p = e.payload;
      setCams((prev) => ({
        ...prev,
        [p.camera_id]: {
          camera_id: p.camera_id,
          sequence: p.sequence,
          count: p.markers.length,
          markers: p.markers,
          last_update: Date.now(),
        },
      }));
      setTotalFrames((n) => n + 1);
    }).then((u) => {
      unlistenRef.current = u;
    });
    return () => {
      mounted = false;
      unlistenRef.current?.();
    };
  }, []);

  async function start() {
    try {
      const msg = await api.startTracking();
      setRunning(true);
      console.log(msg);
    } catch (e: any) {
      console.error(e);
    }
  }

  async function stop() {
    try {
      const msg = await api.stopTracking();
      setRunning(false);
      console.log(msg);
    } catch (e: any) {
      console.error(e);
    }
  }

  const initiators = nodes.filter((n) => n.role === "INITIATOR");
  const camList = Object.values(cams).sort((a, b) => a.camera_id - b.camera_id);

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Tracking</h1>
          <p className="text-sm text-muted-foreground">
            {initiators.length} camera nodes · {totalFrames} frames received ·{" "}
            {running ? "LIVE" : "stopped"}
          </p>
        </div>
        <div className="flex gap-2">
          <Button onClick={start} disabled={running}>
            <Play className="mr-2 h-4 w-4" /> Start
          </Button>
          <Button onClick={stop} disabled={!running} variant="destructive">
            <Square className="mr-2 h-4 w-4" /> Stop
          </Button>
        </div>
      </div>

      {!running && camList.length === 0 ? (
        <div className="rounded-lg border border-border p-8 text-center text-muted-foreground">
          Press <strong>Start</strong> to put all initiator nodes into LIVE_TRACK mode.
          Centroid data will stream here over UDP (IRP1 protocol).
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {camList.map((cam) => (
            <Card key={cam.camera_id} className="p-4">
              <div className="mb-2 flex items-center justify-between">
                <div className="flex items-center gap-2">
                  <Badge variant="secondary">cam {cam.camera_id}</Badge>
                  <span className="text-xs text-muted-foreground">
                    seq {cam.sequence}
                  </span>
                </div>
                <span className="text-sm font-bold text-primary">
                  {cam.count} markers
                </span>
              </div>
              <div className="space-y-1">
                {cam.markers.slice(0, 8).map((m, i) => (
                  <div
                    key={i}
                    className="flex items-center justify-between font-mono text-xs"
                  >
                    <span>
                      ({m.x.toFixed(1)}, {m.y.toFixed(1)})
                    </span>
                    <span className="text-muted-foreground">
                      area={m.area} peak={m.peak}
                    </span>
                  </div>
                ))}
                {cam.markers.length > 8 && (
                  <div className="text-xs text-muted-foreground">
                    ... +{cam.markers.length - 8} more
                  </div>
                )}
              </div>
            </Card>
          ))}
        </div>
      )}
    </div>
  );
}
