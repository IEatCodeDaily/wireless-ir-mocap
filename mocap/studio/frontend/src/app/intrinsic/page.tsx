"use client";

import { useState, useRef, useEffect, useCallback } from "react";
import Link from "next/link";
import { useStore } from "@/lib/store";
import { api } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from "@/components/ui/select";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Camera, Play, LoaderCircle, Usb, Wifi, Info } from "lucide-react";
import { cn } from "@/lib/utils";

// Mirror of the Rust `calibrate_intrinsic` payload (see api.ts).
type IntrinsicResult = Awaited<ReturnType<typeof api.calibrateIntrinsic>>;

function ConnectionTag({ conn }: { conn: string }) {
  const isWifi = conn === "wifi";
  const label = conn === "both" ? "USB+WiFi" : conn === "wifi" ? "WiFi" : "USB";
  return (
    <Badge variant="outline" className="gap-1 text-xs font-normal">
      {isWifi ? <Wifi className="h-3 w-3" /> : <Usb className="h-3 w-3" />}
      {label}
    </Badge>
  );
}

export default function IntrinsicPage() {
  const nodes = useStore((s) => s.nodes);
  const cal = useStore((s) => s.calibration);
  const [selected, setSelected] = useState<string>("");
  const [cols, setCols] = useState(7);
  const [rows, setRows] = useState(5);
  const [squareMm, setSquareMm] = useState(27.0);
  const [res, setRes] = useState("vga");
  const [numFrames, setNumFrames] = useState(20);
  const [running, setRunning] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string>("");
  const [result, setResult] = useState<IntrinsicResult | null>(null);
  const [error, setError] = useState("");

  // Track the live blob URL so we can revoke it when the next frame lands and
  // on unmount — otherwise every preview pull leaks an object URL.
  const blobUrlRef = useRef<string>("");
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelledRef = useRef(false);

  // Camera selector: only online nodes with a known IP can be streamed.
  const onlineNodes = nodes.filter((n) => n.online && n.ip_address);
  const node = nodes.find((n) => n.port === selected);

  useEffect(() => {
    if (!selected && onlineNodes.length > 0) setSelected(onlineNodes[0].port);
  }, [onlineNodes, selected]);

  const swapBlob = useCallback((url: string) => {
    if (blobUrlRef.current && blobUrlRef.current !== url) {
      URL.revokeObjectURL(blobUrlRef.current);
    }
    blobUrlRef.current = url;
    setPreviewUrl(url);
  }, []);

  // Live preview: one JPEG per pull via api.frameUrl (which now returns an
  // awaited blob URL). Self-rescheduling setTimeout — not setInterval — so a
  // slow pull can't stack overlapping requests. Paused while calibrating to
  // avoid contending for the camera stream.
  useEffect(() => {
    cancelledRef.current = false;
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }

    const ip = node?.ip_address;
    const online = node?.online ?? false;
    if (running || !selected || !ip || !online) {
      swapBlob("");
      return;
    }

    const tick = async () => {
      if (cancelledRef.current) return;
      try {
        const url = await api.frameUrl(selected, ip);
        if (cancelledRef.current) {
          URL.revokeObjectURL(url);
          return;
        }
        swapBlob(url);
      } catch {
        // Transient pull failure (camera off, network blip) — next tick retries.
      }
      if (!cancelledRef.current) {
        timerRef.current = setTimeout(tick, 600);
      }
    };
    tick();

    return () => {
      cancelledRef.current = true;
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      if (blobUrlRef.current) {
        URL.revokeObjectURL(blobUrlRef.current);
        blobUrlRef.current = "";
        setPreviewUrl("");
      }
    };
  }, [selected, node?.ip_address, node?.online, running, swapBlob]);

  async function calibrate() {
    setRunning(true);
    setError("");
    setResult(null);
    try {
      if (!node?.ip_address) {
        setError("Selected node has no IP address; cannot stream frames.");
        return;
      }
      const r = await api.calibrateIntrinsic(selected, {
        cols, rows, square_size_mm: squareMm,
        resolution: res, num_frames: numFrames, ip: node.ip_address,
      });
      setResult(r);
    } catch (e: any) {
      setError(e.message || String(e));
    } finally {
      setRunning(false);
    }
  }

  const phase = cal?.port === selected ? cal.phase : null;
  const selectedConn = node?.connection ?? "";

  return (
    <div className="space-y-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight">Intrinsic Calibration</h1>
          <p className="text-sm text-muted-foreground">
            Display the checkerboard on your screen. Point the camera at it. Click calibrate.
          </p>
        </div>
        <Link href="/pattern" className="text-sm text-primary hover:underline">
          Open calibration pattern →
        </Link>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-2">
        {/* Left: config + preview */}
        <div className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>Setup</CardTitle>
            </CardHeader>
            <CardContent className="space-y-4">
              {/* Camera node selector — online, IP-bearing nodes only. */}
              <div>
                <Label>Camera node</Label>
                <Select value={selected} onValueChange={(v: string | null) => v && setSelected(v)}>
                  <SelectTrigger>
                    <SelectValue placeholder="Select an online node…" />
                  </SelectTrigger>
                  <SelectContent>
                    {onlineNodes.map((n) => (
                      <SelectItem key={n.port} value={n.port}>
                        <span className="flex items-center gap-2">
                          <span>{n.port} · id {n.node_id} · {n.ip_address}</span>
                          <ConnectionTag conn={n.connection} />
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {onlineNodes.length === 0 && (
                  <p className="mt-1 text-xs text-amber-500">
                    No online nodes with an IP address. Connect a node and wait for it to join the network.
                  </p>
                )}
                {selected ? (
                  <p className="mt-1.5 flex items-center gap-2 text-xs text-muted-foreground">
                    <ConnectionTag conn={selectedConn} />
                    {selectedConn === "wifi"
                      ? "WiFi only — USB connection preferred for stable capture."
                      : "USB connection preferred for stable capture."}
                  </p>
                ) : (
                  <p className="mt-1.5 flex items-center gap-1 text-xs text-muted-foreground">
                    <Info className="h-3 w-3" />
                    USB connection preferred for stable capture.
                  </p>
                )}
              </div>

              {/* Pattern config */}
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <Label>Columns (squares)</Label>
                  <Input type="number" value={cols} min={4} max={20}
                    onChange={(e) => setCols(+e.target.value)} />
                </div>
                <div>
                  <Label>Rows (squares)</Label>
                  <Input type="number" value={rows} min={4} max={16}
                    onChange={(e) => setRows(+e.target.value)} />
                </div>
                <div>
                  <Label>Square size (mm)</Label>
                  <Input type="number" value={squareMm} step={0.1}
                    onChange={(e) => setSquareMm(+e.target.value)} />
                </div>
                <div>
                  <Label>Frames</Label>
                  <Input type="number" value={numFrames} min={5} max={50}
                    onChange={(e) => setNumFrames(+e.target.value)} />
                </div>
              </div>

              <div>
                <Label>Resolution</Label>
                <Select value={res} onValueChange={(v: string | null) => v && setRes(v)}>
                  <SelectTrigger>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="vga">VGA (640×480)</SelectItem>
                    <SelectItem value="sxga">SXGA (1280×1024)</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              <div className="flex gap-2 pt-2">
                <Button variant="outline"
                  onClick={() => selected && api.camOn(selected, res)}
                  disabled={!selected || running}>
                  <Camera className="mr-2 h-4 w-4" /> Start camera
                </Button>
                <Button onClick={calibrate} disabled={running || !selected}>
                  {running ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Play className="mr-2 h-4 w-4" />}
                  Capture &amp; Calibrate
                </Button>
              </div>
              {error && <p className="text-xs text-red-500">{error}</p>}
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Live preview</CardTitle>
            </CardHeader>
            <CardContent>
              {previewUrl ? (
                // eslint-disable-next-line @next/next/no-img-element
                <img
                  src={previewUrl}
                  alt="camera preview"
                  className="w-full rounded-md border border-border bg-black"
                />
              ) : (
                <div className="flex aspect-video items-center justify-center rounded-md border border-border bg-muted/30 text-sm text-muted-foreground">
                  {running ? "Preview paused during calibration…" : "Select an online node to preview."}
                </div>
              )}
            </CardContent>
          </Card>
        </div>

        {/* Right: progress + results */}
        <div className="space-y-4">
          <Card>
            <CardHeader>
              <CardTitle>Progress</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              {phase ? (
                <>
                  <div className="flex items-center gap-2 text-sm">
                    <LoaderCircle className="h-4 w-4 animate-spin text-primary" />
                    <span className="capitalize">{phase.replace(/_/g, " ")}</span>
                  </div>
                  {cal?.total && (
                    <div>
                      <div className="mb-1 text-xs text-muted-foreground">
                        {cal.done}/{cal.total} frames
                      </div>
                      <div className="h-2 rounded-full bg-muted">
                        <div className="h-2 rounded-full bg-primary transition-all"
                          style={{ width: `${((cal.done ?? 0) / (cal.total ?? 1)) * 100}%` }} />
                      </div>
                    </div>
                  )}
                </>
              ) : (
                <p className="text-sm text-muted-foreground">Idle.</p>
              )}
            </CardContent>
          </Card>

          {result && (
            <Card>
              <CardHeader>
                <CardTitle>Result</CardTitle>
              </CardHeader>
              <CardContent className="space-y-4">
                <div className="flex items-baseline gap-3">
                  <span className="text-sm text-muted-foreground">RMS</span>
                  <span className={cn(
                    "font-mono text-2xl font-bold",
                    result.rms < 0.5 ? "text-green-400" :
                    result.rms < 1.0 ? "text-amber-400" : "text-red-400"
                  )}>
                    {result.rms.toFixed(4)}
                  </span>
                  <span className="text-xs text-muted-foreground">px</span>
                </div>

                {/* k is the 3×3 camera matrix [[fx,0,cx],[0,fy,cy],[0,0,1]]. */}
                <div className="grid grid-cols-2 gap-2 font-mono text-sm">
                  <div>fx: <span className="text-primary">{result.k[0][0].toFixed(2)}</span></div>
                  <div>fy: <span className="text-primary">{result.k[1][1].toFixed(2)}</span></div>
                  <div>cx: <span className="text-primary">{result.k[0][2].toFixed(2)}</span></div>
                  <div>cy: <span className="text-primary">{result.k[1][2].toFixed(2)}</span></div>
                </div>

                <div>
                  <div className="mb-1 text-xs text-muted-foreground">Distortion</div>
                  <div className="font-mono text-xs text-muted-foreground">
                    [{result.dist.map((d) => d.toFixed(4)).join(", ")}]
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-2 font-mono text-xs text-muted-foreground">
                  <div>image size: {result.image_size[0]}×{result.image_size[1]}</div>
                  <div>images used: {result.n_images}</div>
                </div>

                <div className="flex gap-2">
                  {result.pushed_to_node ? (
                    <Badge className="bg-green-600">pushed to node NVS</Badge>
                  ) : (
                    <Badge variant="secondary">calibration only</Badge>
                  )}
                </div>
              </CardContent>
            </Card>
          )}
        </div>
      </div>
    </div>
  );
}
