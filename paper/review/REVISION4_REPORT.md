# Revision 4 report: two-layer restructure (clock layer → capture layer)

Date: 2026-10-06. Pre-revision copies: `review/main.pre-revision4.tex` (already present), `review/make_figures.pre-revision4.py`, `review/make_graphical_abstract.pre-revision4.py`, `review/refs.pre-revision4.bib` (refs.bib unchanged).

## Build

`make_figures.py` and `make_graphical_abstract.py` pass every assertion. tectonic compiles with no errors and no overfull boxes. **Pages: 4** (pdfinfo). There are no Type 3 fonts (pdffonts).

**`main.pdf` is locked.** As the brief warned, `tectonic -X compile main.tex` ends with "error: Permission denied (os error 13)", so `paper/main.pdf` is still the **old 12:32 build**. The revised PDF was compiled with `-o ~/.hermes/cache/scratch/rev4out` and copied to **`review/main.rev4.pdf`** (md5 matches the scratch copy; pdftotext finds the new title). To refresh it, close the viewer and run `cp review/main.rev4.pdf main.pdf`.

Nothing was committed or pushed, nothing outside `paper/` was edited, and no subagents were used.

## New structure

- **Title** (14 words): "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Tracking: From Node Clocks to Rolling-Shutter Capture".
- **Abstract**: 206 words, no references. FTM is defined once. Clock-layer and capture-layer results each appear with their caveats: software stamps, not exposure; no independent 3-D reference. Index terms: "rolling shutter" replaces "wireless sensor networks".
- **I. Introduction**: wired triggers; low-cost wireless nodes; the prior wireless time-transfer landscape (fts, mohan2022, gundall2025, song2025 and others); the honest novelty sentence ("FTM synchronization on the ESP32 is therefore not new here"); then the two contributions, (1) the clock layer incl. the backend study and five-source comparison, and (2) the capture layer inside a working rolling-shutter tracking system. Table 1 (prior work) is trimmed to 5 rows: the elson2002 and maswoswere2026 rows were dropped; both are still cited in the text.
- **II. System**: A. Camera node. B. FTM clock model (follows fts; three essential details kept, with the 32-bit MAC 71.6-min and 48-bit 281.47-s wraps). C. Scheduling and FREX-triggered capture: the trigger fires at slot kP on the shared clock, so frame start is common; the OV5640 is rolling-shutter, not global (25.75 µs/row, 12.36 ms at VGA); the FREX shutter-length registers are inert in rolling mode (datasheet Sec. 4.10.2, register read-back), so exposure length is sensor-fixed; t = t0 + y·t_row per marker, and the host groups on that time. Fig. 1 is unchanged.
- **III. Clock Layer: GPIO Output Phase**: Method (condensed); Five clock sources (Table 2, Fig. 2); Repeatability (Fig. 3, height shrunk from 2.2 to 1.55 in); Timer backends; Faults invisible to fit residuals (short).
- **IV. Capture Layer in the Tracking System**: **new Table 3** (Capture-Layer Timing; tracking vs 40-min run); (a) trigger-to-capture-timestamp delay and jitter; (b) long run; (c) rolling-shutter magnitude; (d) tracking performance, including 2-D/3-D, both wand recordings, and replay quorum.
- **V. Discussion and Limitations**: what each layer establishes. The clock is no longer the dominant term; the capture path is (the I²C FREX trigger and the software stamp). A global-shutter sensor or a hardware FREX pin would remove most of it. Limitations: no optical exposure timing; no independent 3-D accuracy; 3-D from 2 cameras; the 71.6-min MAC wrap was not crossed; the per-row model is not validated against a moving reference.
- **VI. Conclusion**.
- **Data and Code Availability**: adds `tracking/` and `wrap-run/`, and adds the `8dc05893b49ecfab` prefix to the backend comparison.
- **Removed:** the old Sec. IV-E sync-matrix paragraph (the QVGA/VGA yield matrix) and its `% WRAPRUN` placeholder. Both are superseded by Sec. IV, and the sync-matrix assertions were dropped from make_figures.py with them. The free-running 51–53.5 frames/s throughput remark was only ever in a comment, and that comment is gone too.

## Every new number → source

All capture-layer numbers are read in `make_figures.py` from `tracking/stats.json` (TS) or `wrap-run/wrap-40min.jsonl.stats.json` (WR). They are asserted against the brief's values, emitted as `\macros` into `figures/numbers.tex`, or emitted as rows of `figures/table_capture.tex`. None is typed into main.tex. Below, R4 is the TS recording `tracking-1791273844728…` (15:04, 296 s); R15b is `…1791274143423` (15:09); R04, R09 and R11 are the 13:04, 13:09 and 13:11 recordings.

| Printed | Macro | Source key |
|---|---|---|
| 296 s, 35 frames/s, 4 cams, VGA | TrkDur, TrkFps | R4 `duration_s`, `inferred_fps`, `cameras`, `resolution` (asserted) |
| 25.75 µs/row, 12.36 ms | RowUs, RowSpanMs | R4 `row_period_ns`, `C_full_frame_row_span_us` |
| 99.8 % (10,354 of 10,376) | TrkSlots, TrkSlotsN, TrkSlotsAll | R4 `frac_slots_all_paced_cams`, `slots_all_paced_cams`, `slots_spanned` |
| delay 1761–1801 µs | DelayLo/Hi | R4 `B_trigger_to_capture_us_median` min/max |
| raw spread 53/242 µs | RawMed/RawPn | R4 `B_capture_spread_raw_us` median/p95 |
| jitter 33/233 µs | JitMed/JitPn | R4 `B_capture_spread_after_fixed_offset_us` median/p95 |
| row offset 5.0/6.1 ms | RowMedMs/RowPnMs | R4 `C_marker_row_time_us` median/p95 |
| cross-cam row-time diff 468/871 µs | XrowMed/XrowPn | R4 `C_cross_camera_row_time_diff_us` median/p95 |
| 14× (vs jitter), 197× (vs 2.375 µs) | XrowOverJit, XrowOverClk | computed; 197 asserted equal to TS `C_vs_F_clock_err_ratio_median` |
| ~20× / 40× clock error | JitOverClkLo/Hi | 33 / 1.688 and 67 / 1.688 (live-FTM max from offsets.csv) |
| detection 0.11–0.13 ms | DetLo/DetHi | `per_camera.*.detection_us_median` of R4 + R15b (the 15:xx firmware) |
| 2-D centroid SD 0.007–0.029 px, 134 windows | CentLo/CentHi, CentWin | R4 `D_static_2d` cams 2,3 `sd_{x,y}_px_median`, `windows` |
| 3-D SD 0.27 mm, 3 windows | SDthreeD, SDthreeDwin | R04 `E_3d.static_3d.sd_3d_mm_median`, `windows` |
| wand 150.10/200.34/249.44 mm, SD 0.96–1.34, 877 frames, residual 0.15 px | Lnine* | R09 `E_3d.L_calibrator` `median_mm`, `sd_mm`, `frames`, `reproj_residual_px.median` |
| 2nd wand 152.12/201.64/252.02 mm, SD 5.6–23.2, IQR 1.8–4.6, 1,232 frames | Lelev* | R11 `E_3d.L_calibrator` (same keys + `iqr_mm`) |
| quorum yield 0.999 | Quorum | TS `G_replay` entry for 1791273844728 `quorum_yield` |
| earlier-session delay 3.3–3.6 ms | OldDelayLo/Hi | R04/R09/R11 `B_trigger_to_capture_us_median` (cams 0/1) |
| 40 min, 2398.8 s | WrMin, WrDurS | WR `duration_s` |
| 8 FTM wraps | WrWraps | WR `ftm_wraps_crossed` |
| 71.6 min, MAC wrap not crossed | MacWrapMin | WR `mac_wrap_s`; `duration_s < mac_wrap_s` asserted |
| delay 2161–2215 µs | WrDelayLo/Hi | WR `per_node_median_delay_us` |
| 1-min median range 25–38 µs | WrStepLo/Hi | WR `per_node_1min_median_range_us` |
| spread 85/228/344/650 µs | WrSp* | WR `spread_us` median/p95/p99/max |
| jitter 67/208 µs | WrJitMed/Pn | WR `jitter_spread_us` median/p95 |
| 0 sync losses / 1,239 checks | WrLost, WrChecks | WR `sync_lost_checks`, `sync_checks` |
| 53 late / 70,535 frames | WrLate, WrFrames | WR `late_frames`, `frames` (late = >10 ms, `LATE_US` in analyze_wrap.py) |
| 91 % (logged), 69 % (all slots), 97 errors | WrYieldLogged, WrYield, WrErr | WR `full_yield_of_logged`, `full_slot_yield`, `logger_errors` |
| 320×240, 10 frames/s, 4 nodes | — | WR `period_us`==100000 and `nodes`==[0,1,2,3] asserted; QVGA from wrap_run.py `mode udp 10 qvga sync` |
| MCPWM 0.714 / 2.375 µs vs GPTimer pair 0.977 / 2.124 µs | McSD, GpSD, McMax, GpMax | recomputed from offsets.csv (`20260908-171055`, worst per-node pstdev and max\|offset\| over both repeats); asserted == TRACKING_RESULTS.md Sec. F; asserted that neither wins both metrics |
| backends 25.7 / 1.08 / 0.52 µs | — | existing `stats["Backend …"]`, now asserted (25.7, 1.08, 0.52) |
| Fig. 2 zero counts 6/14 | ZeroLive, ZeroHold | offsets.csv (unchanged, asserted) |

The backend wording follows TRACKING_RESULTS.md Sec. F: software paths 25.7 / 1.08 µs SD, hardware GPTimer 0.52 µs (build 34e1a3df). On build 8dc05893, MCPWM has the lower worst SD and the GPTimer pair the lower largest offset, n = 2 records each, "not ranked". Nothing says MCPWM is better or worse.

The graphical abstract recomputes 55.5 ms / 182 µs / 1.7 µs from offsets.csv and 33 µs / 67 µs / 5.0 ms (R4 jitter median, WR jitter median, R4 row-offset median) from the JSON, all asserted. It also asserts 8 wraps and 0 sync losses.

**Statements taken from text evidence rather than JSON.**
- "FREX shutter-length registers inert in rolling mode, datasheet 4.10.2, register read-back": `mocap/studio/evidence/synchronized-exposure-limitation.md` and TRACKING_RESULTS.md "What these numbers do NOT show".
- "The FREX trigger is a register write over I²C": from the author's direction (0x3B08 FREX register write).
- The capture stamp being a driver software stamp after VSYNC: TRACKING_RESULTS.md Sec. B.

## Wand-selection disclosure

Sec. IV(d) reports **both** L-calibrator recordings. The 13:09 recording (877 frames, median residual 0.15 px) gave 150.10/200.34/249.44 mm with SD 0.96–1.34 mm. The 13:11 recording gave 152.12/201.64/252.02 mm with SD 5.6–23.2 mm and IQR 1.8–4.6 mm. The text explains that a minority of frames drive the larger spread (wand motion or wrong correspondences, which the data cannot separate) and states "we report both". The scale was set by the same wand, so the result is labelled *self-consistency*, not accuracy.

## Vision QA (pdftoppm -r 80, final build = review/main.rev4.pdf)

| Page | Verdict |
|---|---|
| 1 | **PASS.** New title and abstract; Table 1 has 5 rows and its footnotes fit; Eq. (1) is fine. No overlap, clipping or "??". |
| 2 | **PASS.** Fig. 1, Sec. II-C (FREX/rolling-shutter text), Sec. III method, Table 2 and Fig. 2 are clean. |
| 3 | **PASS.** The shrunk Fig. 3 is legible with its legend above the axes. The new Table 3 fits the column (the first build was 15 pt overfull; fixed by shortening the row labels). Sec. IV and Sec. V are clean. |
| 4 | **PASS.** Conclusion, data availability and references are fine. **Column balance:** `\IEEEtriggeratref{9}` left the columns about 66 pt apart. I swept 7–13 and measured with pdftotext bbox; **8** gives 589.8 vs 598.2 pt. A pixel scan of the 80-dpi render confirms the column bottoms at 652 vs 662 px (about one line). The vision model claimed the columns were "6–7 lines" unbalanced at N = 8, but that contradicts both direct measurements, so I treat it as a misreading. |
| Graphical abstract | **PASS.** Two panels. "1 Clock layer (GPIO, logic analyzer)": live FTM 1.7 µs, AP TSF 182 µs, NTP-style 55.5 ms, captioned "largest observed follower-to-reference GPIO offset, 60-s records, cameras idle; not exposure timing". "2 Capture layer (4-camera tracking)": capture-stamp jitter 33 µs (tracking) and 67 µs (40-min run), rolling-shutter row offset 5.0 ms, captioned "software capture timestamps, fixed per-camera delay removed; not optical exposure. 40-min run: 8 FTM wraps, 0 sync losses". No overlap or clipping. |

## Could not fit / not done

- **Dropped for space:** the replay `late` counts; the per-recording slot table; the 13:04 3-camera recording's delays (only the 3.3–3.6 ms earlier-session note is kept); the 15:09 recording apart from its detection medians; the "Acceptance rules" detail on the H1–H3 timing and the 2.375-µs short-record note (2.375 now appears as the MCPWM 8dc05893 max); the dependence detail on per-follower sign patterns (condensed to one clause).
- **Table 1:** the elson2002 (RBS) and maswoswere2026 (GPS) rows were removed; both remain cited in the Introduction.
- The 40-min run has no figure, only the Table 3 column plus text. A per-node delay-over-time plot would cost about 1/4 column, and there was no space.
- **Dataset `README.md` is stale** and is read-only for me: it still carries the old paper title and "No record is longer than 60 s, so timestamp-wrap handling … is not covered". The orchestrator should update it when committing `tracking/` and `wrap-run/`.
- `paper/main.pdf` is still the old build (locked file; see Build).
