"use client";

/* Reach-aware control surface for the arm, in the robot's own cylinder
 * coordinates: a top-down pad (x forward = up, y left = left) shading every
 * point the tool can reach at the target height, and a Z bar shading the
 * heights reachable at the target spot. Drag on the pad for x, y and scroll
 * (or Shift+drag) on it for z in the same gesture; the Z bar also drags.
 * The target is sent on release / when scrolling pauses, and only if
 * reachable (same check as the server, reach.ts). */
import { useEffect, useMemo, useRef, useState } from "react";
import { reachable } from "./reach";

type V3 = [number, number, number];
type Ws = Parameters<typeof reachable>[1];
const CELL = 1; // mm radial sampling of the reach outline

export function ReachPad({ pose, goal, ws, tool, disabled, onMove }: {
  pose: V3 | null; goal: V3 | null; ws: Ws; tool: V3 | null; disabled: boolean; onMove: (p: V3) => void;
}) {
  const [draft, setDraft] = useState<V3 | null>(null);
  const dragging = useRef(false);
  const wheelTimer = useRef<number | undefined>(undefined);
  const R = ws.r_max_mm + 20;
  const target = draft ?? goal ?? pose;
  const z = target?.[2] ?? 0;
  // Reachable cells at the target height (top view).
  // Reach at this height as one smooth outline: per yaw (1° steps) the nearest and
  // farthest reachable radius (1 mm), walked out along the far edge and back along the near one.
  const area = useMemo(() => {
    const far: string[] = [], near: string[] = [];
    for (let deg = -ws.yaw_max_deg; deg <= ws.yaw_max_deg; deg += 1) {
      const a = (deg * Math.PI) / 180, at = (r: number): V3 => [r * Math.cos(a), r * Math.sin(a), z];
      let lo: number | null = null, hi: number | null = null;
      for (let r = 0; r <= R; r += CELL) if (!reachable(at(r), ws, tool)) { lo ??= r; hi = r; }
      if (lo == null || hi == null) continue;
      const pt = (r: number) => { const p = at(r); return `${(-p[1]).toFixed(1)},${(-p[0]).toFixed(1)}`; };
      far.push(pt(hi)); near.unshift(pt(lo));
    }
    return far.length ? `M${far.join("L")}L${near.join("L")}Z` : "";
  }, [R, z, ws, tool]);
  // Reachable heights at the target spot (Z bar).
  const zs = useMemo(() => {
    const out: number[] = [];
    if (target) for (let h = ws.z_min_mm; h <= ws.z_max_mm; h += 5) if (!reachable([target[0], target[1], h], ws, tool)) out.push(h);
    return out;
  }, [target?.[0], target?.[1], ws, tool]); // eslint-disable-line react-hooks/exhaustive-deps

  const pad = useRef<SVGSVGElement>(null);
  const bar = useRef<SVGSVGElement>(null);
  const fromPad = (e: React.PointerEvent): V3 | null => {
    const svg = pad.current, base = target ?? [0, 0, 0];
    if (!svg) return null;
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.getScreenCTM()!.inverse());
    return [Math.round(-p.y), Math.round(-p.x), base[2]]; // screen up = +x, screen left = +y
  };
  const fromBar = (e: React.PointerEvent): V3 | null => {
    const svg = bar.current, base = target;
    if (!svg || !base) return null;
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.getScreenCTM()!.inverse());
    return [base[0], base[1], Math.round(Math.min(ws.z_max_mm, Math.max(ws.z_min_mm, -p.y)))];
  };
  const send = (p: V3 | null) => { if (p && !reachable(p, ws, tool)) onMove(p); setDraft(null); };
  // Shift+drag on the pad = z (up = higher): x, y stay where the drag started.
  const shiftZ = useRef<{ y: number; z: number; base: V3 } | null>(null);
  const drag = (from: (e: React.PointerEvent) => V3 | null) => ({
    onPointerDown: (e: React.PointerEvent) => {
      if (disabled) return;
      (e.target as Element).setPointerCapture(e.pointerId); dragging.current = true;
      const base = draft ?? target;
      shiftZ.current = e.shiftKey && from === fromPad && base ? { y: e.clientY, z: base[2], base } : null;
      setDraft(shiftZ.current ? base : from(e));
    },
    onPointerMove: (e: React.PointerEvent) => {
      if (!dragging.current) return;
      const sz = shiftZ.current;
      if (sz) { const z = Math.round(Math.min(ws.z_max_mm, Math.max(ws.z_min_mm, sz.z + (sz.y - e.clientY) * 0.5))); setDraft([sz.base[0], sz.base[1], z]); }
      else { const p = from(e); if (p && draft && from === fromPad) p[2] = draft[2]; setDraft(p); }
    },
    onPointerUp: () => { dragging.current = false; shiftZ.current = null; send(draft); },
  });
  // Scroll on the pad = z, 5 mm a notch; works mid-drag too. Sent 400 ms after the last notch unless a drag is still on.
  const onWheel = (e: WheelEvent) => {
    if (disabled) return;
    e.preventDefault();
    setDraft((d) => {
      const base = d ?? target; if (!base) return d;
      const z = Math.round(Math.min(ws.z_max_mm, Math.max(ws.z_min_mm, base[2] - Math.sign(e.deltaY) * 5)));
      const next: V3 = [base[0], base[1], z];
      window.clearTimeout(wheelTimer.current);
      wheelTimer.current = window.setTimeout(() => { if (!dragging.current) send(next); }, 400);
      return next;
    });
  };
  // Non-passive listener: React's onWheel is passive and can't stop the page scrolling.
  const wheelRef = useRef(onWheel); wheelRef.current = onWheel;
  useEffect(() => {
    const el = pad.current; if (!el) return;
    const h = (e: WheelEvent) => wheelRef.current(e);
    el.addEventListener("wheel", h, { passive: false });
    return () => { el.removeEventListener("wheel", h); window.clearTimeout(wheelTimer.current); };
  }, []);
  const why = draft ? reachable(draft, ws, tool) : null;
  const r = target ? Math.hypot(target[0], target[1]) : null;
  const yaw = target ? (Math.atan2(target[1], target[0]) * 180) / Math.PI : null;
  const dot = (p: V3 | null, cls: string, size: number) => p && <circle cx={-p[1]} cy={-p[0]} r={size} className={cls} />;

  return <div className="space-y-1.5">
    <div className="flex gap-2">
      <svg ref={pad} viewBox={`${-R - 10} ${-R - 30} ${2 * R + 20} ${R + 30 + ws.no_go_r_mm + 10}`} className={`aspect-[2/1.4] min-w-0 flex-1 touch-none select-none rounded-md bg-muted/40 ${disabled ? "opacity-50" : "cursor-crosshair"}`} {...drag(fromPad)} role="img" aria-label="Top view: click or drag to set the target x, y">
        {/* Green = reachable at the target height; the rest (incl. the base's no-go notch) is not. */}
        <path d={area} className="fill-emerald-500/30 stroke-emerald-400/70" strokeWidth={1.5} />
        {[ws.r_min_mm, ws.r_max_mm].map((rr) => <circle key={rr} r={rr} className="fill-none stroke-slate-400/40" strokeWidth={1.5} strokeDasharray="6 5" />)}
        <circle r={ws.no_go_r_mm} className="fill-none stroke-red-400/70" strokeWidth={1.5} strokeDasharray="4 4" />
        <line x1={0} y1={0} x2={0} y2={-R} className="stroke-slate-500/50" strokeWidth={1} />
        <text x={0} y={-R - 10} textAnchor="middle" className="fill-slate-300 text-[18px]">+x</text>
        <text x={-R} y={36} className="fill-slate-300 text-[18px]">+y</text>
        <text x={R} y={36} textAnchor="end" className="fill-slate-300 text-[18px]">−y</text>
        <text x={ws.r_max_mm * 0.71 + 4} y={-ws.r_max_mm * 0.71 - 4} className="fill-slate-400 text-[15px]">{ws.r_max_mm}</text>
        <text x={ws.r_min_mm * 0.71 + 4} y={-ws.r_min_mm * 0.71 - 4} className="fill-slate-400 text-[15px]">{ws.r_min_mm}</text>
        <rect x={-14} y={-14} width={28} height={28} className="fill-slate-500" />
        {dot(goal, "fill-yellow-400/80", 7)}
        {pose && target && <line x1={-pose[1]} y1={-pose[0]} x2={-target[1]} y2={-target[0]} className="stroke-yellow-300/60" strokeWidth={2} strokeDasharray="5 4" />}
        {dot(pose, "fill-blue-400 stroke-white", 9)}
        {draft && <circle cx={-draft[1]} cy={-draft[0]} r={11} className={`fill-none ${why ? "stroke-red-400" : "stroke-yellow-300"}`} strokeWidth={3} />}
      </svg>
      <div className="flex w-12 flex-col items-center gap-0.5">
        <span className="text-[10px] font-semibold text-muted-foreground">Z</span>
        <div className="flex min-h-0 flex-1 gap-1">
          <svg ref={bar} viewBox={`0 ${-ws.z_max_mm - 6} 24 ${ws.z_max_mm - ws.z_min_mm + 12}`} preserveAspectRatio="none" className={`w-6 touch-none select-none rounded-md bg-muted/40 ${disabled ? "opacity-50" : "cursor-ns-resize"}`} {...drag(fromBar)} role="img" aria-label="Height: click or drag to set the target z">
            {zs.map((h) => <rect key={h} x={2} y={-h - 2.5} width={20} height={5} className="fill-emerald-500/30" />)}
            {pose && <rect x={0} y={-pose[2] - 2} width={24} height={4} className="fill-blue-400" />}
            {draft && <rect x={0} y={-draft[2] - 1.5} width={24} height={3} className={why ? "fill-red-400" : "fill-yellow-300"} />}
          </svg>
          <div className="flex flex-col justify-between py-0.5 text-[10px] tabular-nums leading-none text-muted-foreground"><span>{ws.z_max_mm}</span><span>{ws.z_min_mm}</span></div>
        </div>
      </div>
    </div>
    <p className={`text-xs tabular-nums ${why ? "text-amber-400" : "text-muted-foreground"}`}>
      {why ? `Can't go there: ${why}` : target ? `target r ${r!.toFixed(0)} mm · yaw ${yaw!.toFixed(0)}° · z ${target[2].toFixed(0)} mm — drag: x, y · scroll or Shift+drag: z · green = reachable at that height` : "connect the arm"}
    </p>
  </div>;
}
