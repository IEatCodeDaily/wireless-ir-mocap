"use client";

/* Objects (rigid bodies): list with enable toggle + live status, and an
 * editor dialog. Saved list = TanStack query ["rigid-bodies"], pushed over
 * WS after every PUT; only the dialog's unsaved draft lives in React state. */
import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, type RigidBody } from "@/lib/api";
import { Card } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { bodyError, BODY_DROP_MS, parseObjectJson, type Bodies, type Track } from "./tracks";

type Draft = { index: number | null; name: string; enabled: boolean; rows: string[][] };
const toRows = (points: number[][]) => points.map((p) => p.map((v) => String(Math.round(v * 100) / 100)));

/* Confirmed/coasting track positions minus their centroid. */
export function capture(tracks: Track[]): string[][] {
  const pts = tracks.filter((t) => t.state !== "tentative").map((t) => t.position);
  const c = [0, 1, 2].map((i) => pts.reduce((s, p) => s + p[i], 0) / Math.max(1, pts.length));
  return toRows(pts.map((p) => p.map((v, i) => v - c[i])));
}

/* The object editor dialog, shared by this panel and the extrinsic tab's wand
 * picker. Owns the save; `onSaved` gets the saved name (null after Delete).
 * `tracks` omitted = no "Capture from tracks" (no 3D tracks before calibration). */
export type ObjectDraft = Draft;
export const newObjectDraft = (): Draft => ({ index: null, name: "", enabled: true, rows: [["", "", ""], ["", "", ""], ["", "", ""]] });
export const editObjectDraft = (list: RigidBody[], index: number): Draft => ({ index, name: list[index].name, enabled: list[index].enabled, rows: toRows(list[index].points_mm) });

export function ObjectEditor({ draft, setDraft, tracks, onSaved }: { draft: Draft | null; setDraft: (d: Draft | null) => void; tracks?: Track[]; onSaved?: (name: string | null) => void }) {
  const saved = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies, staleTime: Infinity });
  const save = useMutation({ mutationFn: (v: { bodies: RigidBody[]; name: string | null }) => api.saveRigidBodies(v.bodies), onSuccess: (_, v) => { setDraft(null); onSaved?.(v.name); } });
  const list = saved.data ?? [];
  const points = draft?.rows.map((r) => r.map((v) => (v.trim() === "" ? NaN : Number(v)))) ?? [];
  const error = draft && bodyError(points, draft.name, list.filter((_, i) => i !== draft.index).map((b) => b.name));
  const setRow = (r: number, c: number, v: string) => draft && setDraft({ ...draft, rows: draft.rows.map((row, i) => (i === r ? row.map((x, j) => (j === c ? v : x)) : row)) });
  const confirmed = tracks?.filter((t) => t.state !== "tentative").length ?? 0;
  const [pasteError, setPasteError] = useState("");
  const paste = async () => {
    try {
      const { name, rows } = parseObjectJson(await navigator.clipboard.readText());
      if (draft) setDraft({ ...draft, name: draft.name || name || "", rows });
      setPasteError("");
    } catch (e) { setPasteError(`Paste JSON: ${e instanceof Error ? e.message : String(e)}`); }
  };
  return <Dialog open={draft !== null} onOpenChange={(open) => { if (!open) { setDraft(null); save.reset(); } }}>
    <DialogContent className="sm:max-w-md">
      <DialogHeader><DialogTitle>{draft?.index === null ? "New object" : `Edit ${list[draft?.index ?? 0]?.name}`}</DialogTitle></DialogHeader>
      {draft && <form className="grid gap-2" aria-label="Object editor" onSubmit={(e) => {
        e.preventDefault();
        if (error) return;
        const body: RigidBody = { name: draft.name, enabled: draft.enabled, points_mm: points as RigidBody["points_mm"] };
        save.mutate({ bodies: draft.index === null ? [...list, body] : list.map((b, i) => (i === draft.index ? body : b)), name: body.name });
      }}>
        <label className="grid gap-1 text-xs">Name<Input name="name" value={draft.name} onChange={(e) => setDraft({ ...draft, name: e.target.value })} /></label>
        <p className="text-xs text-muted-foreground">Points, body frame (mm)</p>
        {draft.rows.map((row, r) => <div key={r} className="flex items-center gap-1" data-point-row>
          <span className="w-5 text-xs text-muted-foreground">{r + 1}</span>
          {row.map((v, c) => <Input key={c} type="number" step="any" aria-label={`Point ${r + 1} ${"XYZ"[c]}`} className="h-7" value={v} onChange={(e) => setRow(r, c, e.target.value)} />)}
          <Button type="button" size="xs" variant="ghost" aria-label={`Remove point ${r + 1}`} onClick={() => setDraft({ ...draft, rows: draft.rows.filter((_, i) => i !== r) })}>✕</Button>
        </div>)}
        <div className="flex flex-wrap gap-2">
          <Button type="button" size="sm" variant="secondary" disabled={draft.rows.length >= 8} onClick={() => setDraft({ ...draft, rows: [...draft.rows, ["", "", ""]] })}>Add point</Button>
          {tracks && <Button type="button" size="sm" variant="secondary" disabled={confirmed < 3 || confirmed > 8} title="Place only the object's markers in view; uses every confirmed track"
            onClick={() => setDraft({ ...draft, rows: capture(tracks) })}>Capture from tracks ({confirmed})</Button>}
          <Button type="button" size="sm" variant="secondary" title='Body {"name","points_mm"}, [[x,y,z],...], or {"T1":[x,y,z],...}' onClick={() => void paste()}>Paste JSON</Button>
          <Button type="button" size="sm" variant="ghost" disabled={!!error} onClick={() => void navigator.clipboard.writeText(JSON.stringify({ name: draft.name, enabled: draft.enabled, points_mm: points }, null, 1))}>Copy JSON</Button>
        </div>
        {pasteError && <p role="alert" className="text-xs text-destructive">{pasteError}</p>}
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        {save.error && <p role="alert" className="text-xs text-destructive">{String(save.error)}</p>}
        <DialogFooter>
          {draft.index !== null && <Button type="button" variant="destructive" disabled={save.isPending} onClick={() => save.mutate({ bodies: list.filter((_, i) => i !== draft.index), name: null })}>Delete</Button>}
          <Button type="submit" disabled={!!error || save.isPending}>Save</Button>
        </DialogFooter>
      </form>}
    </DialogContent>
  </Dialog>;
}

export function ObjectsPanel({ tracks, bodies, now }: { tracks: Track[]; bodies: Bodies; now: number }) {
  const saved = useQuery({ queryKey: ["rigid-bodies"], queryFn: api.rigidBodies, staleTime: Infinity });
  const save = useMutation({ mutationFn: api.saveRigidBodies });
  const [draft, setDraft] = useState<Draft | null>(null);
  const list = saved.data ?? [];

  return <Card className="shrink-0 gap-0 px-2 py-1.5" aria-label="Objects">
    <div className="flex items-center justify-between">
      <p className="text-xs font-semibold">Objects <span className="font-normal text-muted-foreground">{list.length || ""}</span></p>
      <Button size="xs" variant="ghost" onClick={() => setDraft(newObjectDraft())}>Add</Button>
    </div>
    {saved.error && <p role="alert" className="text-[11px] text-destructive">{String(saved.error)}</p>}
    {save.error && <p role="alert" className="text-[11px] text-destructive">{String(save.error)}</p>}
    {list.length ? <table className="w-full text-[11px] tabular-nums">
      <tbody>{list.map((body, index) => {
        const pose = bodies[body.name];
        const live = pose && now - pose.lastMs <= BODY_DROP_MS;
        return <tr key={body.name} data-object={body.name}>
          <td><input type="checkbox" aria-label={`Enable ${body.name}`} checked={body.enabled} disabled={save.isPending}
            onChange={(e) => save.mutate(list.map((b, i) => (i === index ? { ...b, enabled: e.target.checked } : b)))} /></td>
          <td className="max-w-24 truncate font-medium" title={body.name}>{body.name}</td>
          <td className="text-muted-foreground">{body.points_mm.length} pt</td>
          <td className={live ? "text-emerald-500" : "text-muted-foreground"} data-status>{!body.enabled ? "off" : live ? `${pose.visible}/${body.points_mm.length} · ${pose.rms_mm.toFixed(1)} mm` : "not seen"}</td>
          <td className="text-right"><Button size="xs" variant="ghost" onClick={() => setDraft(editObjectDraft(list, index))}>Edit</Button></td>
        </tr>;
      })}</tbody>
    </table> : <p className="text-[11px] text-muted-foreground">No objects. Add one, or place it in view and capture its markers.</p>}
    <ObjectEditor draft={draft} setDraft={setDraft} tracks={tracks} />
  </Card>;
}
