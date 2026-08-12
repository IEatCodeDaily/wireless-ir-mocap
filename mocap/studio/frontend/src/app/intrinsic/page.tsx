"use client";

import { useState, useRef, useEffect } from "react";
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
import { Camera, Play, LoaderCircle, Usb, Wifi, RefreshCw } from "lucide-react";
import { cn } from "@/lib/utils";

type CalibMode = "usb" | "tcp";

export default function IntrinsicPage() {
  const nodes = useStore((s) => s.nodes);
  const cal = useStore((s) => s.calibration);
  const [mode, setMode] = useState<CalibMode>("usb");
  const [selected, setSelected] = useState<string>("");
  const [usbDevices, setUsbDevices] = useState<any[]>([]);
  const [usbDevice, setUsbDevice] = useState<number>(0);
  const [cols, setCols] = useState(7);
  const [rows, setRows] = useState(5);
  const [squareMm, setSquareMm] = useState(27.0);
  const [res, setRes] = useState("vga");
  const [numFrames, setNumFrames] = useState(20);
  const [running, setRunning] = useState(false);
  const [previewUrl, setPreviewUrl] = useState<string>("");
  const [result, setResult] = useState<any>(null);
  const [error, setError] = useState("");
  const previewTimer = useRef<ReturnType<typeof setInterval> | null>(null);

  const node = nodes.find((n) => n.port === selected);
  const onlineNodes = nodes.filter((n) => n.online);

  useEffect(() => {
    if (!selected && onlineNodes.length > 0) setSelected(onlineNodes[0].port);
  }, [onlineNodes, selected]);

  // Refresh USB devices on mount.
  async function refreshUsbDevices() {
    try {
      const res = await fetch("/api/intrinsic/usb/devices");
      const data = await res.json();
      setUsbDevices(data.devices || []);
      if (data.devices?.length > 0) setUsbDevice(data.devices[0].index);
    } catch {}
  }
  useEffect(() => { refreshUsbDevices(); }, []);

  // Live preview — paused while calibrating to avoid camera conflict.
  useEffect(() => {
    setPreviewUrl("");
    if (previewTimer.current) clearInterval(previewTimer.current);
    if (running) return; // don't poll during calibration

    if (mode === "usb" && usbDevices.length > 0 && usbDevice !== undefined) {
      const update = () => {
        setPreviewUrl(`/api/intrinsic/usb/preview?device_index=${usbDevice}&t=${Date.now()}`);
      };
      update();
      previewTimer.current = setInterval(update, 500);
    } else if (mode === "tcp" && selected && node?.ip_address) {
      const update = () => {
        setPreviewUrl(`${api.frameUrl(selected, node.ip_address!)}&t=${Date.now()}`);
      };
      update();
      previewTimer.current = setInterval(update, 600);
    }

    return () => {
      if (previewTimer.current) clearInterval(previewTimer.current);
    };
  }, [mode, usbDevice, selected, node?.ip_address, running]);

  async function calibrate() {
    setRunning(true);
    setError("");
    setResult(null);
    try {
      let r;
      if (mode === "usb") {
        // USB calibration — capture from UVC webcam, write to node via UART.
        const params = new URLSearchParams({
          device_index: String(usbDevice),
          port: selected,
          cols: String(cols), rows: String(rows),
          square_size_mm: String(squareMm),
          resolution: res, num_frames: String(numFrames),
        });
        const resp = await fetch(`/api/intrinsic/calibrate_usb?${params}`, { method: "POST" });
        if (!resp.ok) throw new Error(await resp.text());
        r = await resp.json();
      } else {
        // TCP calibration — existing path.
        if (!node?.ip_address) {
          setError("Node not on network. Use USB mode or set its IP.");
          setRunning(false);
          return;
        }
        r = await api.calibrateIntrinsic(selected, {
          cols, rows, square_size_mm: squareMm,
          resolution: res, num_frames: numFrames, ip: node.ip_address,
        });
      }
      setResult(r);
    } catch (e: any) {
      setError(e.message || String(e));
    } finally {
      setRunning(false);
    }
  }

  const phase = cal?.port === selected ? cal.phase : null;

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
              {/* Mode toggle */}
              <div className="flex gap-2">
                <Button
                  size="sm" variant={mode === "usb" ? "default" : "outline"}
                  onClick={() => setMode("usb")}
                >
                  <Usb className="mr-2 h-4 w-4" /> USB UVC
                </Button>
                <Button
                  size="sm" variant={mode === "tcp" ? "default" : "outline"}
                  onClick={() => setMode("tcp")}
                >
                  <Wifi className="mr-2 h-4 w-4" /> TCP Stream
                </Button>
              </div>

              {/* USB device selector */}
              {mode === "usb" && (
                <div>
                  <div className="flex items-center justify-between">
                    <Label>USB Camera</Label>
                    <Button size="sm" variant="ghost" onClick={refreshUsbDevices}
                      aria-label="Refresh USB devices" title="Refresh">
                      <RefreshCw className="h-3 w-3" />
                    </Button>
                  </div>
                  <Select value={String(usbDevice)} onValueChange={(v: string | null) => v && setUsbDevice(+v)}>
                    <SelectTrigger>
                      <SelectValue placeholder="Select USB camera…" />
                    </SelectTrigger>
                    <SelectContent>
                      {usbDevices.map((d) => (
                        <SelectItem key={d.index} value={String(d.index)}>
                          {d.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  {usbDevices.length === 0 && (
                    <p className="mt-1 text-xs text-amber-500">
                      No USB cameras found. Connect the node in UVC mode.
                    </p>
                  )}
                </div>
              )}

              {/* Node selector (for UART write-back) */}
              <div>
                <Label>Node (UART port for NVS write-back)</Label>
                <Select value={selected} onValueChange={(v: string | null) => v && setSelected(v)}>
                  <SelectTrigger>
                    <SelectValue placeholder="Select a node…" />
                  </SelectTrigger>
                  <SelectContent>
                    {nodes.map((n) => (
                      <SelectItem key={n.port} value={n.port}>
                        {n.port} · id {n.node_id} · {n.role}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              {/* TCP node selector */}
              {mode === "tcp" && (
                <div>
                  <Label>Network node (for TCP stream)</Label>
                  <Select value={selected} onValueChange={(v: string | null) => v && setSelected(v)}>
                    <SelectTrigger>
                      <SelectValue placeholder="Select a node…" />
                    </SelectTrigger>
                    <SelectContent>
                      {onlineNodes.filter(n => n.ip_address).map((n) => (
                        <SelectItem key={n.port} value={n.port}>
                          {n.port} · {n.ip_address}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              )}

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
                {mode === "tcp" && (
                  <Button variant="outline" onClick={() => selected && api.camOn(selected, res)}
                    disabled={!selected || running}>
                    <Camera className="mr-2 h-4 w-4" /> Start camera
                  </Button>
                )}
                <Button onClick={calibrate} disabled={running || (mode === "usb" && (usbDevices.length === 0 || !selected))}>
                  {running ? <LoaderCircle className="mr-2 h-4 w-4 animate-spin" /> : <Play className="mr-2 h-4 w-4" />}
                  Capture &amp; Calibrate
                </Button>
              </div>
              {error && <p className="text-xs text-red-500">{error}</p>}
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Live preview {mode === "usb" ? "(USB)" : "(TCP)"}</CardTitle>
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
                  {mode === "usb"
                    ? "Select a USB camera to preview."
                    : "Select a network node to preview."}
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

                <div className="grid grid-cols-2 gap-2 font-mono text-sm">
                  <div>fx: <span className="text-primary">{result.K[0][0].toFixed(2)}</span></div>
                  <div>fy: <span className="text-primary">{result.K[1][1].toFixed(2)}</span></div>
                  <div>cx: <span className="text-primary">{result.K[0][2].toFixed(2)}</span></div>
                  <div>cy: <span className="text-primary">{result.K[1][2].toFixed(2)}</span></div>
                </div>

                <div>
                  <div className="mb-1 text-xs text-muted-foreground">Distortion</div>
                  <div className="font-mono text-xs text-muted-foreground">
                    [{result.dist.map((d: number) => d.toFixed(4)).join(", ")}]
                  </div>
                </div>

                <div className="flex gap-2">
                  {result.pushed_to_node && <Badge className="bg-green-600">pushed to node NVS</Badge>}
                  {result.saved_to_config && <Badge className="bg-blue-600">saved to config</Badge>}
                  {!result.pushed_to_node && !result.saved_to_config && (
                    <Badge variant="secondary">calibration only</Badge>
                  )}
                </div>

                {result.per_image_errors?.length > 0 && (
                  <div>
                    <div className="mb-1 text-xs text-muted-foreground">
                      Per-image RMS ({result.n_images} images)
                    </div>
                    <div className="flex h-16 items-end gap-0.5">
                      {result.per_image_errors.map((e: number, i: number) => {
                        const max = Math.max(...result.per_image_errors, 0.5);
                        return (
                          <div key={i}
                            className={cn("flex-1 rounded-t",
                              e < 0.5 ? "bg-green-500" : e < 1.0 ? "bg-amber-500" : "bg-red-500")}
                            style={{ height: `${(e / max) * 100}%` }}
                            title={`image ${i}: ${e.toFixed(3)}px`}
                          />
                        );
                      })}
                    </div>
                  </div>
                )}
              </CardContent>
            </Card>
          )}
        </div>
      </div>
    </div>
  );
}
