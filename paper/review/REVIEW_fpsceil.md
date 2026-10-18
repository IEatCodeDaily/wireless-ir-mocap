# Review — VGA tracking fps cap removal, data, paper, thesis

Scope: `a3fb683`, `bb0fc2a`, `29a8d07`, dataset `campaign-2026-10-17/fps-ceiling/`, thesis `~/thesis/book/chapters*`.
Nothing was modified except this file.

## Findings

1. **paper/main.tex:167 — claim stronger than the data ("held 40 frames/s on all four cameras").** BLOCKER.
   The measured per-camera rates in `nocap/fps_ceiling.stats.json` at target 40 are 39.57 / 39.87 / 39.98 / 39.98.
   No camera reached 40.0, so "held \CeilFps{} frames/s on all four cameras" is an over-claim, and `\CeilCamLo`
   (39.6) — the macro computed and asserted for exactly this qualifier — is defined in
   `paper/figures/numbers.tex:210` but never used in the manuscript.
   Fix: replace the appended sentence with
   `The mode ran at \CeilFps{} frames/s with every camera at \CeilCamLo{} frames/s or more (\CeilFull\,\% complete slots, one 60\,s run, four cameras), and \CeilOverFull\,\% of slots were complete at \CeilOverFps{} frames/s, so \AbFps{} frames/s remains the reported operating point.`

2. **~/thesis/book/chapters/48_bab_batasan.txt:6 and :45 — the ceiling is attributed to the sensor period, which this campaign's own data rules out.** BLOCKER.
   The text says "With the FREX trigger the measured ceiling sits at the same place" (i.e. the
   {{HSensorFpsMax}} = 39.5 fps free-running period), and Table VII.1 row 45 names the limitation "Sensor period".
   `fps-ceiling/README.md` ("VTS ... shortened live on node .31") measured VTS 984 / 800 / 720 / 640 at 45 fps and
   got 40.2 / 41.4 / 42.1 / 41.9 fps with ~20 skips per 10 s at *every* VTS, and concludes verbatim:
   "Shortening the frame did not move the cliff, so the sensor frame (25.3 ms at VTS 984) is not the binding limit."
   The README attributes the binding term to the ~18.2 ms frame-ready time (exposure + readout + driver).
   Keeping "sits at the same place" turns a coincidence into a causal claim the data refuses.
   Fix: in :6 replace "With the FREX trigger the measured ceiling sits at the same place." with
   "The measured ceiling with the FREX trigger falls close to this value, but it is not set by it: shortening VTS
   live (984 to 640 rows) did not move the cliff, so the binding term is the frame-ready time ({{FtFReady}} ms),
   not the free-running period." In Table VII.1:45 rename the limitation from "Sensor period" to
   "Frame-ready time (exposure, DVP readout, driver)".

3. **~/thesis/book/chapters_id/48_bab_batasan.txt:6 — stale Indonesian text states the opposite of the new result.** MAJOR.
   Current: "Inilah alasan laju pelacakan berhenti pada 35 bingkai per detik: slot 40 bingkai per detik
   ({{HSensorFps40SlotMs}} ms) lebih pendek dari periode sensor, sehingga setiap slot terlewat dan laju jatuh ke
   subharmonik." The 40 fps slot does not miss every slot — 98.4 % of slots are complete.
   (`build.py:280,597` builds only `chapters/`, so this does not break the docx, but it is a published source copy
   that now contradicts Chapter VII.)
   Fix: port the English :6 sentence, or mark the Indonesian chapter set explicitly out of date in `chapters_id/00_meta.txt`.

4. **mocap/studio/frontend/src/app/tracking/page.tsx:347 + components/cadence.ts:6 — dropping `maximum` left VGA tracking with no usable presets and five unusable ones.** MAJOR.
   `CADENCE_PRESETS = [5, 10, 15, 20, 25, 30, 50, 60, 90, 100, 120]`. With `maximum={38}` the list was filtered to
   ≤ 30 plus the sweep-verified value. Unbounded, the VGA tracking dropdown now offers 50, 60, 90, 100 and 120 —
   every one of which the campaign shows collapsing (50 → "every other slot", ~25 fps) — while 35 and 40, the two
   rates that actually work, appear only if a sweep happens to have measured them. The removal was meant to stop
   refusing 40, not to promote 120.
   Fix: keep the prop, raise the bound, e.g. `maximum={resolution === "vga" ? 50 : undefined}`, and add the measured
   tracking rates to the preset list (`35, 38, 40`) so the operator can pick the rate the data supports.

5. **mocap/studio/server/src/main.rs:5793 — Studio no longer clamps the requested rate, firmware does, and the two grids then disagree.** MAJOR.
   `let fps = fps_override.unwrap_or_else(...).max(1); estimator.slot_period_ps = 1_000_000_000_000 / u64::from(fps);`
   accepts any `u32`, while `live_track.c:801` clamps `if (target_fps > 1000) target_fps = 1000;`. An API call with
   `fps: 5000` now reaches VGA (it could not while the cap existed): the node runs a 1 ms slot grid and the estimator
   groups on a 0.2 ms grid, so trigger-identity grouping — the mechanism the comment at :5786 says prevents
   cross-trigger triangulation — silently stops matching. This is a degraded-silently path, not a graceful degrade.
   Fix: mirror the firmware clamp in one place: `let fps = fps_override.unwrap_or_else(...).clamp(1, 1000);`
   (and use the same value for the `mode live` string at :5863, which currently re-reads the unclamped override).

6. **mocap/studio/server/src/main.rs:647-656 — the comment block above the new paragraph still asserts the cap-era cliff.** MINOR.
   ":654 `VGA target 35 -> 34.7 fps, 3 skipped (40 falls back to 19.9, 297 skipped)`" and
   ":656 `Each sits just under its cliff: one step higher and the loop misses slots and halves.`" are now contradicted
   three lines further down by the 2026-10-18 measurement. A reader reaches the stale claim first.
   Fix: keep the historical ladder but date it — prefix :650 with "Before `vskip 4` + `lowlat` (pre-842af0eb):" and
   drop the "Each sits just under its cliff" sentence, which the new paragraph replaces.

7. **docs/tracking-performance-status.md:136,147,153-157 — stale ceiling document.** MAJOR.
   Heading ":136 `## 4. The 34 fps ceiling, explained`", ":147 Requesting 40 fps is a 25.0 ms slot, which falls
   *under* it -- every slot is missed and the loop collapses to a ~20 fps subharmonic", and the sweep table rows
   `| 38 | 24.91 | 295 |`, `| 40 | 19.69 | 454 |`. All four cameras now run 40 fps at 98.4 % complete slots.
   Fix: add a dated banner at the top of section 4 ("Superseded 2026-10-18 by campaign-2026-10-17/fps-ceiling: with
   `vskip 4` + `lowlat` the rig holds 40 fps at 98.4 % complete slots; the numbers below are the pre-optimization
   build") rather than deleting the measurement.

8. **paper/main.tex:167 — missing unit and missing run count on the appended clause.** MINOR.
   "`and \CeilOverFull\,\% at \CeilOverFps.`" prints "80 % at 44." with no unit, where every other rate in the
   paragraph carries "frames/s", and the sentence does not say the ceiling rests on a single run per rate.
   Fixed by the replacement sentence in finding 1 ("one 60 s run, four cameras", "\CeilOverFps{} frames/s").

9. **paper/main.tex:167 — the rate-ceiling claim is parked in the delivery-latency paragraph.** MINOR (Mukhlish style).
   The paragraph opens "A slot's last packet reached the host about one frame period after capture" and the appended
   sentence is about sustainable rate, not delivery. It is the only sentence in the paragraph that does not support
   the opening point.
   Fix: move the sentence to the end of the preceding capture-timing paragraph, or give it its own short
   `\textbf{Rate ceiling.}` run-in, which also makes the 60 s / four-camera scope read as its own claim.

10. **~/thesis/book/chapters/48_bab_batasan.txt:6 — "the highest rate that the same build sustains" is untested between 40 and 42.** MINOR.
    Only 40, 42 and 44 were run. 42 gave 91.7 % complete slots, so nothing shows 41 fails.
    Fix: "{{CeilFps}} frames per second is the highest rate tested that keeps nearly every slot complete."

11. **~/thesis/book/chapters_id/35_bab_sistem.txt:65 — pre-existing stale Indonesian claim in the same subject area.** MINOR.
    "Mode *cam lowlat* ... mode ini hanya berguna pada laju 30 bingkai per detik atau kurang (Bab VI)" contradicts the
    English `chapters/35_bab_sistem.txt:102` ("With the shorter readout of *cam vskip 4* it also works at 35 frames per
    second, and the two together are the final configuration"). Same root cause as finding 3 — the Indonesian set was
    not carried forward. Fix with finding 3.

12. **fps-ceiling/README.md, "Studio cap removed (nocap/ ... Studio build after bb0fc2a)" — wrong commit named.** MINOR.
    `bb0fc2a` only raised the constant 38 → 40; the 42 and 44 runs in `nocap/` require the cap to be gone, which is
    `a3fb683`. The claim is literally true (a3fb683 is after bb0fc2a) but names the wrong change.
    Fix: "Studio build at a3fb683 (cap removed)".

## Verified OK

- `MAX_VGA_TRACKING_FPS` has no remaining references anywhere in the tree (ripgrep over the repo, excluding
  `node_modules`/`target`), and no literal `38` fps bound survives in the frontend. The only "tops out" hits are
  unrelated (`frame_recorder.rs:3`, `camera_capture.c:117`, `reach-pad.tsx:16`, `calibration/guided.tsx:64`).
  `maximum=` survives only as the generic `CadenceSelect` prop, still used by the camera page (`page.tsx:1021`), which
  is correct — that path has its own network-bound limit.
- Over-ask degrades rather than errors on the firmware side: `live_track.c:153 wait_next_slot()` recomputes
  `slot_index = now_hub_ps / period_ps + 1` every iteration, counts the gap into `stats->cadence_skipped` (:179) and
  continues, so an unreachable rate settles on a subharmonic instead of failing. Studio reports the achieved rate per
  camera (`tracking/page.tsx:293-294,334`, "Slowest camera" turns red below 90 % of the request), which is what the new
  comment at `main.rs:658-663` promises. `paced_override` (`main.rs:6283`) filters `fps == 0`, `serde` rejects negatives
  on `Option<u32>`, and `.max(1)` guards the `1e12 / fps` division — no divide-by-zero path. The only gap is the upper
  end, finding 5.
- Every number in `fps-ceiling/README.md` matches the JSON exactly: base run 35 → 35.03 ×4, `full_slot_yield` 1.0000,
  frame-ready median 18.2 ms, 27.5 / 44.9 ms; 38 → 37.93–38.00, 0.9956, 27.9 / 61.4 ms; 40/42/45/50 are genuine
  `HTTPError 400` entries, consistent with the cap being live for that run. `studio40/` → 38: 38.00 / 37.97 / 38.00 /
  38.02, 0.9978, 27.9 / 52.1 ms; 40: 39.43 / 39.78 / 40.02 / 39.95, 0.9783, 27.0 / 46.5 ms; 40 repeat: 39.38 / 39.67 /
  40.00 / 39.85, 0.9767, 28.5 / 100.9 ms; detect block `pose_hz 40.0`, `quorum_yield 0.998381`, `late_observations 0`.
  `nocap/` → 40: 39.57 / 39.87 / 39.98 / 39.98, 0.98375, 30.5 / 67.3 ms; 42: 41.08 / 40.38 / 41.47 / 41.37, 0.9171,
  30.3 / 61.7 ms; 44: 42.18 / 39.70 / 42.32 / 41.83, 0.80038, 30.4 / 67.4 ms. Run length checks out as ~60 s
  (9560 packets / 4 cameras / 40 fps = 59.8 s).
- Both commit messages quote the dataset correctly (`a3fb683`: 40 → 98.4 %, 42 → 91.7 %, 44 → 80.0 %).
- Every `Ceil*` macro is computed from the dataset, not typed: `make_figures.py:486-489` reads
  `fps-ceiling/nocap/fps_ceiling.stats.json` and derives `CeilFull` 98.4, `CeilCamLo` 39.6, `CeilOverFull` 80 — all
  reproduce exactly from the JSON. The gate at :490 is a real gate (`CeilFull > 95 > CeilOverFull and CeilCamLo > 39`),
  and `CEIL[40]` / `CEIL[44]` raise `KeyError` if the rates ever disappear from the dataset. `numbers.tex:208-212` and
  `figures/stats.json` agree with it.
- Thesis macro plumbing is sound: `build.py:38,41` loads the paper's `numbers.tex`, and :305 hard-fails on an
  unresolved `{{...}}`, so all five `Ceil*` uses (`48_bab_batasan.txt:6,45`, `50_bab_kesimpulan.txt:14`) resolve.
- `chapters/35_bab_sistem.txt:38` ("Studio does not cap the requested rate: a rate the nodes cannot hold degrades to
  fewer frames per camera, and the achieved rate of every camera is shown") is an accurate description of the code
  after `a3fb683`, and its forward reference to Chapter VII lands on the right paragraph.
- No contradiction introduced elsewhere in the English thesis: `AbFps` stays 35 in the abstract (`01_front.txt:12`),
  Chapter VI (`45_bab_optimasi.txt:41,51,76`) argues about reaching 35, never that 35 is the ceiling, and
  `50_bab_kesimpulan.txt:14` cites `{{CeilFps}}` as the VGA ceiling, consistent with Chapter VII.
  `45_bab_optimasi.txt:22` (60 fps → 19.82 fps, 644 skipped) is a pre-optimization pacing illustration and does not
  conflict with 40 fps holding today.

VERDICT: FIX
