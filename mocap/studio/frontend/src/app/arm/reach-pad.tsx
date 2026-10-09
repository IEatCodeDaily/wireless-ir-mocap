"use client";

/* Reach-aware control surface for the arm, robot frame. Two views of the
 * real envelope (reach.ts = the server's Workspace::allows):
 * - top view (x forward = up, y left = left): every point the tool can reach
 *   at the target height, bounded by the J1 arc; drag = x, y, scroll = z;
 * - side view (r out, z up) at the target's yaw: the J2/J3 envelope; drag
 *   = r, z with the yaw kept.
 * Released anywhere: a target outside the envelope snaps to the nearest
 * reachable point on the way to it (the server does the same and says so). */
import { useEffect, useMemo, useRef, useState } from "react";
import { nearest, reachable, TABLE_Z, type Ws } from "./reach";

type V3 = [number, number, number];
const R = 360; // mm, past L1 + L2 + tool
const Z_TOP = 200; // mm, side view top (the envelope tops out ~165)

export function ReachPad({ pose, goal, ws, tool, disabled, onMove }: {
  pose: V3 | null; goal: V3 | null; ws: Ws; tool: V3 | null; disabled: boolean; onMove: (p: V3) => void;
}) {
  const [draft, setDraft] = useState<V3 | null>(null);
  const dragging = useRef(false);
  const wheelTimer = useRef<number | undefined>(undefined);
  const target = draft ?? goal ?? pose;
  // The outlines below run ~10^5 reach checks: key them on values rounded to
  // what the drawing resolves (1 mm, 1 deg), not on every 10 Hz status push
  // (a fresh `tool` array each time made them recompute every tick: 50% CPU).
  // The outlines follow the target only while someone can drag it: during
  // follow (disabled) the pose moves every push, and re-running ~10^5 reach
  // checks per change took a whole core. 5 mm / 3 deg otherwise.
  const live = useRef<{ at: V3 | null; tool: V3 | null }>({ at: null, tool: null });
  if (!disabled || !live.current.at) live.current = { at: target, tool };
  const anchor = live.current.at;
  const z = Math.round((anchor?.[2] ?? 0) / 5) * 5;
  const yawT = anchor ? Math.round((Math.atan2(anchor[1], anchor[0]) * 180) / Math.PI / 3) * 3 * Math.PI / 180 : 0;
  // The tool offset is solved from the live pose: it jitters across rounding
  // edges while the arm moves, so it's frozen with the anchor too.
  const toolA = live.current.tool;
  const toolKey = toolA?.map((v) => Math.round(v / 2) * 2).join(",") ?? "";
  const toolR = useMemo(() => toolA && toolA.map((v) => Math.round(v / 2) * 2) as V3, [toolKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const wsKey = JSON.stringify(ws);
  const wsR = useMemo(() => ws, [wsKey]); // eslint-disable-line react-hooks/exhaustive-deps
  const [j1lo, j1hi] = ws.joint_limits[0];
  // Top view: per yaw (1° steps, inside J1) the nearest and farthest reachable radius at this height.
  const area = useMemo(() => {
    const far: string[] = [], near: string[] = [];
    for (let deg = j1lo; deg <= j1hi; deg += 1) {
      const a = (deg * Math.PI) / 180, at = (r: number): V3 => [r * Math.cos(a), r * Math.sin(a), z];
      let lo: number | null = null, hi: number | null = null;
      for (let r = 0; r <= R; r += 1) if (!reachable(at(r), wsR, toolR)) { lo ??= r; hi = r; }
      if (lo == null || hi == null) continue;
      const pt = (r: number) => { const p = at(r); return `${(-p[1]).toFixed(1)},${(-p[0]).toFixed(1)}`; };
      far.push(pt(hi)); near.unshift(pt(lo));
    }
    return far.length ? `M${far.join("L")}L${near.join("L")}Z` : "";
  }, [z, wsR, toolR, j1lo, j1hi]);
  // Side view at the target's yaw, the same way: per radius (1 mm) the lowest and highest reachable z.
  // ponytail: one z span per radius; true of this arm's envelope (the rim notch sits at its bottom edge).
  const slice = useMemo(() => {
    const upper: string[] = [], lower: string[] = [];
    for (let r = 0; r <= R; r += 1) {
      let lo: number | null = null, hi: number | null = null;
      for (let h = wsR.floor_z_mm; h <= Z_TOP; h += 1) if (!reachable([r * Math.cos(yawT), r * Math.sin(yawT), h], wsR, toolR)) { lo ??= h; hi = h; }
      if (lo != null && hi != null) { upper.push(`${r},${-hi}`); lower.unshift(`${r},${-lo}`); }
    }
    return upper.length ? `M${upper.join("L")}L${lower.join("L")}Z` : "";
  }, [yawT, wsR, toolR]);

  const pad = useRef<SVGSVGElement>(null);
  const side = useRef<SVGSVGElement>(null);
  const local = (svg: SVGSVGElement | null, e: React.PointerEvent) => svg && new DOMPoint(e.clientX, e.clientY).matrixTransform(svg.getScreenCTM()!.inverse());
  const fromPad = (e: React.PointerEvent): V3 | null => {
    const p = local(pad.current, e);
    return p && [Math.round(-p.y), Math.round(-p.x), (draft ?? target)?.[2] ?? 0]; // screen up = +x, screen left = +y
  };
  const fromSide = (e: React.PointerEvent): V3 | null => {
    const p = local(side.current, e);
    if (!p) return null;
    const r = Math.max(0, p.x);
    return [Math.round(r * Math.cos(yawT)), Math.round(r * Math.sin(yawT)), Math.round(-p.y)];
  };
  const from = pose;
  // Where a release would really go: the target, or the snap toward it.
  const landing = draft && from ? nearest(draft, from, ws, tool) : draft;
  const send = (p: V3 | null) => { if (p) onMove(p); setDraft(null); };
  const drag = (pick: (e: React.PointerEvent) => V3 | null) => ({
    onPointerDown: (e: React.PointerEvent) => { if (disabled) return; (e.target as Element).setPointerCapture(e.pointerId); dragging.current = true; setDraft(pick(e)); },
    onPointerMove: (e: React.PointerEvent) => { if (dragging.current) setDraft(pick(e)); },
    onPointerUp: () => { dragging.current = false; send(draft); },
  });
  // Scroll on the top view = z, 5 mm a notch; works mid-drag too. Sent 400 ms after the last notch unless a drag is on.
  const onWheel = (e: WheelEvent) => {
    if (disabled) return;
    e.preventDefault();
    setDraft((d) => {
      const base = d ?? target; if (!base) return d;
      const next: V3 = [base[0], base[1], Math.round(Math.min(Z_TOP, Math.max(ws.floor_z_mm, base[2] - Math.sign(e.deltaY) * 5)))];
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
  const top = (p: V3 | null, cls: string, size: number) => p && <circle cx={-p[1]} cy={-p[0]} r={size} className={cls} />;
  const sideAt = (p: V3 | null) => p && { cx: Math.hypot(p[0], p[1]), cy: -p[2] };
  const arc = (deg: number) => { const a = (deg * Math.PI) / 180; return { x2: -R * Math.sin(a), y2: -R * Math.cos(a) }; };
  const j1Arc = `M${arc(j1lo).x2},${arc(j1lo).y2}A${R},${R} 0 ${j1hi - j1lo > 180 ? 1 : 0} 0 ${arc(j1hi).x2},${arc(j1hi).y2}`;
  const rimTop = ws.no_go_z_mm;

  return <div className="space-y-1.5">
    {/* Same height side by side; each view keeps its own scale (meet). */}
    <div className="grid h-48 grid-cols-[minmax(0,1.45fr)_minmax(0,1fr)] gap-2">
      <svg ref={pad} viewBox={`${-R - 10} ${-R - 46} ${2 * R + 20} ${R + 46 + Math.max(44, ws.no_go_r_mm + 8)}`} className={`size-full touch-none select-none rounded-md bg-muted/40 ${disabled ? "opacity-50" : "cursor-crosshair"}`} {...drag(fromPad)} role="img" aria-label="Top view: drag to set the target x, y; scroll for z">
        {/* Green = reachable at the target height; the J1 arc bounds the swing. */}
        <path d={area} className="fill-emerald-500/30 stroke-emerald-400/70" strokeWidth={1.5} />
        <path d={j1Arc} className="fill-none stroke-slate-400/40" strokeWidth={1.5} strokeDasharray="6 5" />
        {[j1lo, j1hi].map((d) => <line key={d} x1={0} y1={0} {...arc(d)} className="stroke-slate-400/50" strokeWidth={1.5} strokeDasharray="6 5" />)}
        <circle r={ws.no_go_r_mm} className="fill-none stroke-red-400/70" strokeWidth={1.5} strokeDasharray="4 4" />
        <text x={0} y={-R - 14} textAnchor="middle" className="fill-slate-300 text-[30px]">+x</text>
        <text x={-R + 4} y={-R - 14} className="fill-slate-400 text-[26px]">at z {z.toFixed(0)}</text>
        <text x={arc(j1hi).x2 + 4} y={arc(j1hi).y2 + 32} className="fill-slate-400 text-[26px]">+y · J1 {String(j1hi).replace("-", "−")}°</text>
        <text x={arc(j1lo).x2 - 4} y={arc(j1lo).y2 + 32} textAnchor="end" className="fill-slate-400 text-[26px]">J1 {String(j1lo).replace("-", "−")}°</text>
        <rect x={-14} y={-14} width={28} height={28} className="fill-slate-500" />
        {top(goal, "fill-yellow-400/80", 7)}
        {pose && target && <line x1={-pose[1]} y1={-pose[0]} x2={-target[1]} y2={-target[0]} className="stroke-yellow-300/60" strokeWidth={2} strokeDasharray="5 4" />}
        {top(pose, "fill-blue-400 stroke-white", 9)}
        {draft && <circle cx={-draft[1]} cy={-draft[0]} r={11} className={`fill-none ${why ? "stroke-red-400" : "stroke-yellow-300"}`} strokeWidth={3} />}
        {draft && why && landing && <circle cx={-landing[1]} cy={-landing[0]} r={8} className="fill-yellow-300/80" />}
      </svg>
      <svg ref={side} viewBox={`-20 ${-Z_TOP - 12} ${R + 40} ${Z_TOP - TABLE_Z + 36}`} className={`size-full touch-none select-none rounded-md bg-muted/40 ${disabled ? "opacity-50" : "cursor-crosshair"}`} {...drag(fromSide)} role="img" aria-label="Side view at the target's yaw: drag to set the reach and height">
        <path d={slice} className="fill-emerald-500/30 stroke-emerald-400/70" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />
        <line x1={-20} x2={R + 10} y1={-TABLE_Z} y2={-TABLE_Z} className="stroke-slate-400/70" strokeWidth={2} />
        <line x1={-20} x2={R + 10} y1={-ws.floor_z_mm} y2={-ws.floor_z_mm} className="stroke-slate-400/40" strokeWidth={1} strokeDasharray="4 4" />
        <rect x={0} y={-rimTop} width={ws.no_go_r_mm} height={rimTop - TABLE_Z} className="fill-red-400/10 stroke-red-400/70" strokeWidth={1.5} strokeDasharray="4 4" />
        <line x1={0} x2={0} y1={-TABLE_Z} y2={-Z_TOP} className="stroke-slate-500/60" strokeWidth={1.5} />
        <text x={R + 14} y={-Z_TOP + 18} textAnchor="end" className="fill-slate-300 text-[26px]">r →</text>
        <text x={8} y={-Z_TOP + 18} className="fill-slate-300 text-[26px]">z ↑ · yaw {((yawT * 180) / Math.PI).toFixed(0)}°</text>
        <text x={R + 4} y={-TABLE_Z + 20} textAnchor="end" className="fill-slate-400 text-[22px]">table</text>
        {goal && <circle {...sideAt(goal)} r={5} className="fill-yellow-400/80" />}
        {pose && <circle {...sideAt(pose)} r={6} className="fill-blue-400 stroke-white" />}
        {draft && <circle {...sideAt(draft)} r={8} className={`fill-none ${why ? "stroke-red-400" : "stroke-yellow-300"}`} strokeWidth={2.5} />}
        {draft && why && landing && <circle {...sideAt(landing)} r={5} className="fill-yellow-300/80" />}
      </svg>
    </div>
    {/* One line, fixed height: what a release does. */}
    <p className={`h-4 truncate text-xs tabular-nums ${why ? "text-amber-400" : "text-muted-foreground"}`}>
      {why ? `Out of reach (${why}) — snaps to ${landing ? landing.map((v) => v.toFixed(0)).join(", ") : "nowhere: Home first"}`
        : target ? `target ${target.map((v) => v.toFixed(0)).join(", ")} · r ${Math.hypot(target[0], target[1]).toFixed(0)} mm — top: drag x, y · scroll z · side: drag r, z`
        : "connect the arm"}
    </p>
  </div>;
}
