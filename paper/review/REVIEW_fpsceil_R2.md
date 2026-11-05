# Review R2 — VGA tracking fps cap removal (follow-up to REVIEW_fpsceil.md)

Scope: repo `4a355fa`, dataset `8f9086d`, thesis `~/thesis/book/chapters/48_bab_batasan.txt`,
`build.py`, `chapters_id/README.md`, built `thesis.pdf` (pdftotext), paper `build_check.sh`.
Nothing was modified except this file.

## Round-1 closure

| # | Sev (R1) | State | Evidence |
|---|---|---|---|
| 1 | BLOCKER | **CLOSED** | `main.tex:167` now reads "In one 60-s run per rate, all cameras ran at $\geq$\CeilCamLo{} frames/s at \CeilFps{} (\CeilFull\,\% of slots complete, \CeilOverFull\,\% at \CeilOverFps)." The "held 40 on all four cameras" over-claim is gone and `\CeilCamLo` is now used. (But see N1 — the rounding makes `$\geq$` itself a hair too strong.) |
| 2 | BLOCKER | **CLOSED** | `48_bab_batasan.txt:6`: "With the FREX trigger the measured ceiling falls close to this value, but the period does not set it." … "The binding term is therefore the frame-ready time ({{FtFReady}} ms)". Table VII.1:45 is now "Frame-ready time (exposure, DVP readout, *driver*)". Both render in `thesis.pdf` (p.72, p.VII.7). The causal claim is now backed by a measurement, not asserted. |
| 3 | MAJOR | **CLOSED** | `chapters_id/README.md` marks the set frozen pre-rev12, states `build.py` does not read it, and names the two stale sentences verbatim. Equivalent to the proposed `00_meta.txt` note and more explicit. |
| 4 | MAJOR | **OPEN (downgraded to MINOR)** | Only half the fix landed. `cadence.ts:6` now has `35, 40`, so the working rates are selectable — the actual complaint ("no usable presets"). But the `maximum` prop was *not* restored on the tracking page (`tracking/page.tsx:344` passes no `maximum`; only `camera/page.tsx:1021` does), so VGA tracking still offers 50, 60, 90, 100 and 120, every one of which the campaign shows collapsing. Mitigating: the degrade is visible (per-camera achieved rate, "Slowest camera" red below 90 %), so this is a usability wart, not a correctness hole. |
| 5 | MAJOR | **CLOSED** | `main.rs:675` `fn tracking_fps(resolution, fps_override) -> u32 { …clamp(1, 1000) }`, called at both `:5799` (estimator grid) and `:5869` (the `mode live` string). One clamp, both consumers, matching the firmware bound. Root-cause shape, not a per-caller patch. |
| 6 | MINOR | **CLOSED** | `main.rs:652` now "Before `vskip 4` + `lowlat` (pre-842af0eb), re-measured after the paced Y8 path…", and "Each sits just under its cliff…" is deleted. The reader hits the date before the stale ladder. |
| 7 | MAJOR | **CLOSED** | `docs/tracking-performance-status.md:138-142` carries the dated superseded banner naming the dataset, the build, 98.4 %, and the frame-ready conclusion; the pre-optimization numbers are preserved below it. |
| 8 | MINOR | **OPEN** | The unit is still missing. The PDF prints "all cameras ran at ≥39.6 frames/s at 40 (98.4 % of slots complete, 80 % at 44)." — "at 40" and "at 44" carry no unit, where the same paragraph writes "35 frames/s" and "20 frames/s" in full. The run count *was* added ("In one 60-s run per rate"), so half of this finding closed. |
| 9 | MINOR | **OPEN** | The rate-ceiling sentence is still the last sentence of the **Centroid delivery latency** run-in, whose topic sentence is "A slot's last packet reached the host about one frame period after capture". It is still the only sentence in that paragraph that does not support the opening point. No `\textbf{Rate ceiling.}` run-in was added, and it was not moved. |
| 10 | MINOR | **CLOSED** | `48_bab_batasan.txt:6` ends "…{{CeilFps}} frames per second is the highest rate tested that keeps nearly every slot complete." Renders on p.72. 41 is no longer implied to fail. |
| 11 | MINOR | **CLOSED** | Same `chapters_id/README.md` note; it names `35_bab_sistem.txt` "hanya berguna pada laju 30 bingkai per detik atau kurang" explicitly. |
| 12 | MINOR | **CLOSED** | `fps-ceiling/README.md:39` "## Studio cap removed (nocap/, 60 s per rate, 4 cameras, Studio build at a3fb683, cap removed)". |

Closed 9 of 12. Open: 4 (downgraded), 8, 9.

## New findings

**N1. `make_figures.py:488` / `main.tex:167` / `48_bab_batasan.txt:6` — `\CeilCamLo` rounds *up*, so "$\geq$39.6" and "39.6 frames per second or more" are both false by 0.03 fps.** MINOR, but it is the same species as R1 finding 1.
`min(CEIL[40]['per_camera_fps'].values())` is `39.56613111165422`; `f"{…:.1f}"` prints `39.6`. No camera reached 39.6. The PDF states "all cameras ran at ≥39.6 frames/s", the thesis states "every camera ran at 39.6 frames per second or more". A reviewer who opens the JSON finds the slowest camera at 39.566.
Fix (one line, keeps the macro data-derived): floor instead of round —
`"CeilCamLo": f"{math.floor(min(CEIL[40]['per_camera_fps'].values()) * 10) / 10:.1f}"` → `39.5`, and the `$\geq$` wording then holds. The existing assert (`CeilCamLo > 39`) still passes.

**N2. Table VII.1 now has two adjacent rows with the same parenthetical.** MINOR.
`thesis.pdf` VII.7 lists "Frame acquisition (exposure, DVP readout, driver) — 18.2 ms of 23.3 ms median latency" immediately above "Frame-ready time (exposure, DVP readout, driver) — 40 fps at VGA (98.4 % complete slots), 80 % at 44 fps", both pointing at a MIPI CSI sensor. They are the same physical term measured against two different budgets (latency vs. rate), but as printed they read as a duplicated row. Fix: drop the parenthetical from the second row and name the budget instead, e.g. "Frame-ready time, rate budget".

**N3. The VTS check's window length is not stated in the thesis.** MINOR.
`vts_live.json` is one node (`192.168.137.31`), `window_s: 15`, one window per VTS, at a 44 fps target. The thesis gives "one node" and the target, but not the 15 s window, while the sentence beside it is careful to say "In one 60 s run per rate". A reader will assume the VTS comparison carries the same weight as the 60 s four-camera sweep. Fix: "…one node gave {{CeilVtsFpsShort}} frames per second at VTS {{CeilVtsShort}} and {{CeilVtsFpsLong}} at VTS {{HSensorVts}} over 15 s each."

### Checks that passed

- **Every new number is a macro with a real assert.** `build.py:80-82` derives `CeilVtsShort/Target/FpsShort/FpsLong` from `vts_live.json` and gates them with `assert max(vr) == 984 and abs(vr[min]['fps'] - vr[max]['fps']) < 0.5 < vt['target_fps'] - vr[min]['fps']` — that gate fails both if the two VTS rates ever diverge (the claim "shortening VTS does not move the edge") and if the node ever reaches the target (the claim that there *is* an edge). Not a tautology. `make_figures.py:490` keeps `CeilFull > 95 > CeilOverFull and CeilCamLo > 39`. `build.py:305` still hard-fails on an unresolved `{{…}}`, and all `Ceil*` uses render in `thesis.pdf`. No typed-in literal was introduced: 41.9 / 41.8 / 640 / 44 in the PDF all trace to `vts_live.json`.
- **Dataset numbers match.** `vts_live.json` VTS 640 → 41.9 fps (632 frames, 647 slots, 14 trigger fails), VTS 984 → 41.78 fps (632 frames, 653 slots, 20 trigger fails); README's "41.9 … 41.78 … over 15 s each" is exact, and `{{CeilVtsFpsLong}}` prints 41.8 at one decimal, consistent. The 41.9 single-node figure sits inside the 39.7–42.3 per-camera spread of the 60 s four-camera run at 44, so the two measurements do not conflict.
- **Claims stay inside the data.** The paper says "In one 60-s run per rate" — correct, `nocap/` has one run each at 40/42/44. It no longer claims 40.0 on any camera. The thesis says "highest rate tested", not "highest rate". Neither text claims the VTS result generalizes beyond the node it ran on.
- **Paper is still exactly 4 pages.** `sh build_check.sh` → `pages=4`, float order OK, `ALL GATES PASS`.
- **Mukhlish style in the new paper sentence.** No semicolon, two short comma clauses, one parenthetical. Consistent with the paragraph. The only style defect is placement (R1 finding 9, still open) and the missing unit (R1 finding 8, still open).
- **Clamp is genuinely single-source.** No remaining call site reads `fps_override` directly; `grep` shows `paced_tracking_fps` is now reached only through `tracking_fps` and the unit tests at `:7622-7643`.

Three R1 minors remain open (4 downgraded, 8, 9) and N1 is a real over-claim at the printed precision. All four are one-line edits in files already touched by `4a355fa`.

VERDICT: FIX

## Orchestrator response
- R1-8, R1-9: closed in the paper (units added; own `\textbf{Rate ceiling.}` run-in). N1: `CeilCamLo` floored (39.5). Paper 4 pages, all gates pass.
- N2: Table VII.1 row renamed "Frame-ready time, rate budget". N3: VTS window stated from `vts_live.json` (`{{CeilVtsWinS}}` s).
- R1-4 kept open by decision: the user asked to remove the artificial limit, so the tracking dropdown is not bounded again. 35 and 40 are now presets, and an over-ask shows its achieved per-camera rate (slowest camera red below 90 %).

## R2 sign-off (re-verified at `e34b9c6`)

The orchestrator's response above is confirmed against the rebuilt artifacts, not taken on report. The
VERDICT: FIX at line 50 was issued against `4a355fa` and is superseded by this section.

- **R1-8 CLOSED.** Rebuilt PDF p.3: "all cameras ran at >=39.5 frames/s at 40 frames/s (98.4 % of slots
  complete, 80 % at 44 frames/s)." All three rates carry the unit.
- **R1-9 CLOSED.** Own `\textbf{Rate ceiling.}` run-in; the delivery paragraph now ends at "(median
  arrival spread 9.2 ms across cameras)." The 60-s / four-camera scope reads as its own claim.
- **N1 CLOSED.** `make_figures.py:488` floors:
  `f"{math.floor(10 * min(CEIL[40]['per_camera_fps'].values())) / 10:.1f}"`. Re-derived independently --
  floor -> `39.5`, and `all(x >= 39.5 for x in per_camera_fps)` is `True`. `math` imported at `:6`;
  `numbers.tex:210` and `figures/stats.json` both `39.5`; gate `CeilCamLo > 39` still passes. The printed
  `$\geq$` bound is now true, which it was not at `4a355fa`.
- **N2 CLOSED.** Table VII.1 row is "Frame-ready time, rate budget" in `thesis.pdf` VII.7; the duplicated
  parenthetical is gone.
- **N3 CLOSED.** `48_bab_batasan.txt:6` renders "over 15 s each" on p.72, and `CeilVtsWinS` is derived
  from `vt["window_s"]` at `build.py:80` -- not typed.
- **Page gate re-run at `e34b9c6`:** `pages=4`, float order OK, `ALL GATES PASS`. The run-in split cost
  no page.
- **R1-5 firmware bound verified this round, not assumed:**
  `firmware/ftm_clocksync/main/live_track.c:801` is `if (target_fps > 1000) target_fps = 1000;`, identical
  to Studio's `clamp(1, 1000)`.
- **Style:** the new run-in has no semicolon, two short comma clauses, one parenthetical. `e34b9c6` also
  trimmed three unrelated sentences the same way -- meaning-preserving, no claim changed.

**R1-4 accepted as closed-by-decision, with one reservation.** Removing the artificial limit was the
user's instruction, and the visible-degrade path is real (achieved per-camera rate, slowest camera red
below 90 %). The residual wart is that 90 and 120 remain *presets* -- one click, not a typed custom value
-- for a VGA mode measured to collapse there. If that ever annoys an operator, the lazy fix is dropping
those two from the tracking preset list, not restoring a hard bound. Not a blocker, and nothing in the
paper, thesis or dataset depends on it.

11 of 12 R1 findings closed, 1 closed-by-decision; all three R2 findings closed. Every claim-bearing item
is re-verified against rebuilt output.

VERDICT: ACCEPT
