import { useRef, useState } from "react";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { SliderField } from "@/components/slider-field";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

type Target = "checkerboard_magenta" | "checkerboard_ambiguous" | "ir_constellation";
export type Board = { cols: number; rows: number; squareMm: number; target: Target; constellation: string };
export const boardValid = (b: Board) => b.target === "ir_constellation" || (b.cols >= 3 && b.cols <= 20 && b.rows >= 3 && b.rows <= 16 && Number.isFinite(b.squareMm) && b.squareMm >= 1 && b.squareMm <= 500);
export function BoardConfigCard({ value, onChange, disabled = false, showTargetSelect = false }: { value: Board; onChange: (value: Board) => void; disabled?: boolean; showTargetSelect?: boolean }) {
  const [showPattern, setShowPattern] = useState(false);
  const host = useRef<HTMLDivElement>(null);
  const change = (patch: Partial<Board>) => onChange({ ...value, ...patch });
  const { cols, rows, squareMm, target } = value;
  const pattern = `/pattern?cols=${cols + 1}&rows=${rows + 1}&square_mm=${encodeURIComponent(squareMm)}`;
  return <Card><CardHeader><CardTitle>Pattern and physical measurement</CardTitle></CardHeader><CardContent className="space-y-4">
    {showTargetSelect && <div><Label htmlFor="board-target">Calibration target</Label><Select value={target} disabled={disabled} onValueChange={(v) => v && change({ target: v as Target })}><SelectTrigger id="board-target" className="w-full"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="checkerboard_magenta">Checkerboard + magenta origin</SelectItem><SelectItem value="checkerboard_ambiguous">Plain checkerboard (ambiguous)</SelectItem><SelectItem value="ir_constellation">Custom IR constellation</SelectItem></SelectContent></Select></div>}
    {target === "ir_constellation" ? <div><Label htmlFor="led-coordinates">LED coordinates (X,Y,Z mm; one per line)</Label><textarea id="led-coordinates" value={value.constellation} disabled={disabled} onChange={(e) => change({ constellation: e.target.value })} rows={5} className="w-full rounded-md border bg-background p-2 font-mono text-sm" /></div> : <>
      <p className="text-xs text-muted-foreground">Measure one black/white square edge with a ruler, not the whole board. Print at 100% or resize the screen pattern to match the measured edge.</p>
      <div className="grid gap-3 sm:grid-cols-2"><div><Label htmlFor="board-cols">Inner corners across</Label><Input id="board-cols" type="number" min={3} max={20} disabled={disabled} value={cols} onChange={(e) => change({ cols: Number(e.target.value) })} /></div><div><Label htmlFor="board-rows">Inner corners down</Label><Input id="board-rows" type="number" min={3} max={16} disabled={disabled} value={rows} onChange={(e) => change({ rows: Number(e.target.value) })} /></div><div><Label htmlFor="board-square">Measured square edge (mm)</Label><Input id="board-square" type="number" min={1} max={500} step={0.1} disabled={disabled} value={squareMm} onChange={(e) => change({ squareMm: Number(e.target.value) })} /></div></div>
      <p className="font-mono text-xs">{cols} × {rows} inner corners → {cols + 1} × {rows + 1} squares, {((cols + 1) * squareMm).toFixed(1)} × {((rows + 1) * squareMm).toFixed(1)} mm</p>
      {!boardValid(value) && <p className="text-xs text-destructive">Corners must be 3–20 across and 3–16 down; square edge 1–500 mm.</p>}
      <div className="flex gap-2"><Button variant="outline" onClick={() => setShowPattern(true)}>Show pattern fullscreen</Button><a href={pattern} target="_blank" rel="noreferrer" className={buttonVariants({ variant: "outline" })}>Open on second display</a></div>
      {showPattern && <div ref={host} className="fixed inset-0 z-50 flex flex-col items-center justify-center bg-neutral-800 p-6"><div className="mb-2 flex gap-2"><Button onClick={() => host.current?.requestFullscreen()}>Fullscreen</Button><Button variant="secondary" onClick={() => { if (document.fullscreenElement) void document.exitFullscreen(); setShowPattern(false); }}>Close</Button></div><iframe title="Checkerboard pattern" src={pattern} className="h-full w-full bg-white" /></div>}
    </>}
  </CardContent></Card>;
}

export type Capture = { resolution: string; transport: "udp" | "usb"; fps: number; frames: number; shutter: "rolling" | "frex"; quality: number; exposure: number; gain: number; targetFrames: number; hmirror: boolean; vflip: boolean };
export function CaptureConfigCard({ mode, value, onChange, disabled = false, nodeCount = 1, qualifiedFps }: { mode: "intrinsic" | "extrinsic"; value: Capture; onChange: (value: Capture) => void; disabled?: boolean; nodeCount?: number; qualifiedFps?: number }) {
  const change = (patch: Partial<Capture>) => onChange({ ...value, ...patch });
  const names: Record<string, string> = { qvga: "QVGA · 320×240", vga: "VGA · 640×480", hd: "HD · 1280×720", fhd: "FHD · 1920×1080" };
  const estimated = nodeCount * (value.fps || qualifiedFps || 15) * ({ qvga: 0.005, vga: 0.011, hd: 0.027, fhd: 0.06 }[value.resolution] ?? 0.011);
  const number = (id: string, title: string, key: keyof Capture, min: number, max: number) => <div><Label htmlFor={id}>{title}</Label><Input id={id} type="number" min={min} max={max} disabled={disabled} value={value[key] as number} onChange={(e) => change({ [key]: Number(e.target.value) })} /></div>;
  /* -1 is the sensor's auto mode; the slider only shows while manual. */
  const auto = (key: "exposure" | "gain", title: string, max: number, fallback: number, unit?: string) => <div className="space-y-1">
    <label className="flex items-center gap-2 text-xs font-medium text-muted-foreground"><input type="checkbox" className="accent-primary" checked={value[key] < 0} disabled={disabled} onChange={(e) => change({ [key]: e.target.checked ? -1 : fallback })} />{title} auto</label>
    {value[key] >= 0 && <SliderField label={title} unit={unit} min={key === "gain" ? 0 : 1} max={max} value={value[key]} disabled={disabled} onChange={(next) => change({ [key]: next })} />}
  </div>;
  return <Card><CardHeader><CardTitle>Capture setup</CardTitle></CardHeader><CardContent className="space-y-4"><div className="grid gap-4 sm:grid-cols-2">
    <div><Label htmlFor={`${mode}-resolution`}>Capture resolution</Label><Select value={value.resolution} disabled={disabled} onValueChange={(v) => v && change({ resolution: v, fps: 0 })}><SelectTrigger id={`${mode}-resolution`} className="w-full"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="qvga">QVGA · 320×240 · fastest</SelectItem><SelectItem value="vga">VGA · 640×480 · recommended</SelectItem><SelectItem value="hd">HD · 1280×720 · limit 10 fps</SelectItem><SelectItem value="fhd">FHD · 1920×1080 · single camera only</SelectItem></SelectContent></Select><p className={estimated > 1 ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>≈{estimated.toFixed(1)} MB/s of ~1 MB/s fleet budget{estimated > 1 ? "; expect dropped frames" : ""}.</p></div>
    <div><Label htmlFor={`${mode}-transport`}>Transport</Label><Select value={value.transport} disabled={disabled} onValueChange={(v) => v && change({ transport: v as Capture["transport"], fps: 0 })}><SelectTrigger id={`${mode}-transport`} className="w-full"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="udp">Wi-Fi UDP</SelectItem><SelectItem value="usb">USB UVC</SelectItem></SelectContent></Select></div>
    <div>{number(`${mode}-fps`, "Capture FPS", "fps", 0, 120)}<p className="text-xs text-muted-foreground">{value.fps ? "Explicit cadence" : qualifiedFps ? `Using qualified ${qualifiedFps} FPS from sync sweep` : "No sweep result — set an explicit cadence or use the camera default."}</p></div>
    {mode === "extrinsic" ? number("extrinsic-frames", "Frames per camera", "frames", 1, 200) : number("intrinsic-views", "Minimum diverse views", "targetFrames", 8, 50)}
    <div><Label htmlFor={`${mode}-shutter`}>Shutter</Label><Select value={value.shutter} disabled={disabled} onValueChange={(v) => v && change({ shutter: v as Capture["shutter"] })}><SelectTrigger id={`${mode}-shutter`} className="w-full"><SelectValue /></SelectTrigger><SelectContent><SelectItem value="frex">FREX · synchronized</SelectItem><SelectItem value="rolling">Rolling</SelectItem></SelectContent></Select></div>
  </div><details><summary className="cursor-pointer text-sm">Advanced camera tuning</summary><div className="grid gap-4 pt-3 sm:grid-cols-2"><SliderField label="JPEG quality (0 best)" min={0} max={30} value={value.quality} disabled={disabled} onChange={(quality) => change({ quality })} />{auto("exposure", "Exposure", 1200, 300, "rows")}{auto("gain", "Gain", 64, 8)}</div></details>
    {mode === "intrinsic" && <div className="flex gap-2"><Button variant={value.hmirror ? "default" : "outline"} disabled={disabled} aria-pressed={value.hmirror} onClick={() => change({ hmirror: !value.hmirror })}>Horizontal mirror {value.hmirror ? "on" : "off"}</Button><Button variant={value.vflip ? "default" : "outline"} disabled={disabled} aria-pressed={value.vflip} onClick={() => change({ vflip: !value.vflip })}>Vertical flip {value.vflip ? "on" : "off"}</Button></div>}
    <p className="font-mono text-xs text-muted-foreground">{names[value.resolution]} · {value.transport === "udp" ? "Wi-Fi UDP" : "USB UVC"} · {value.fps || qualifiedFps || "default"} fps · {mode === "extrinsic" ? `${value.frames} frames · ` : ""}{value.shutter.toUpperCase()}</p>
  </CardContent></Card>;
}
