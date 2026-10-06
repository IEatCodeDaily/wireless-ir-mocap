# Revision report: IEEE Sensors Letters manuscript

This report covers the text and analysis revision against `REVIEW_referee.md` and `REVIEW_venue_patterns.md`.

- Changed files: `main.tex`, `refs.bib`, `make_figures.py` and the regenerated `figures/`.
- Untouched: everything outside `paper/` (it was only read), and git (no commit).
- Pre-revision copies: `review/*.pre-revision.*`.

Build used:
- `~/.local/paperenv/.venv/bin/python make_figures.py`
- `~/.local/paperenv/tectonic -X compile main.tex`

The scratch venv and tectonic binary had been pruned, so I reinstalled them under `~/.local/paperenv` (matplotlib 3.11.2, tectonic 0.15.0). The final build has no overfull boxes and no undefined references.

## 1. Item status

### Referee major issues

| Item | Status | Where in main.tex |
|---|---|---|
| M1 No sensor-level timing | PARTIAL. Title no longer implies exposure sync. The abstract drops "exposed at the same instant" and ends with "covers node clocks, not optical exposure". **The optical LED test needs bench data.** | Title; abstract; Sec. IV-E; Sec. V; Conclusion |
| M2 Firmware measured vs. described | PARTIAL. The measured build hashes are in the data statement. One sentence says wrap handling across >60 s was not externally validated, and the data statement says later firmware revised wrap handling. **The ≥30-min record needs bench data.** | Data and Code Availability; Sec. V "What is not yet measured" |
| M3 Statistical weight and pooling | DONE (text). "720 pairs" is replaced by "four 60-s records (240 s per follower, three builds, two sessions)", with a dependence sentence. The ~5 Hz polling for H1–H3 is in the Table 2 footnote. Pooled n is dropped from the abstract. Per-follower statistics and a three-cornered-hat split are added. | Sec. IV-B; Table 2 footnote; abstract |
| M4 Exclusion rules | DONE. Wording is now "fixed before the final reanalysis; records H1–H3 predate it". The 25-s backend comparison is labelled "25-s, a build that predates the epoch repair, GPTimer best rung". The excluded 25-s MCPWM records (max 2.375 µs) are given as a short-record sensitivity note. | Sec. III Acceptance rules; Sec. IV-C |
| M5 Improvement factors and baselines | DONE (text). "Three orders" becomes "about two orders" (worst case, 182/1.688 = 108×). The 187 ms figure is removed from the abstract and from the old "five orders" sentence. The no-sync drift (0.4–6.1 µs/s) is reported instead. The NTP-style baseline is labelled "unfiltered". RBS ±30 µs [12] is placed in Table 1. A min-RTT-filtered NTP row is NOT DONE (needs per-exchange logs or a re-run). | Abstract; Sec. IV-A; Conclusion; Table 1 |
| M6 Method parameters | PARTIAL. See the bullets after this table. | Sec. II-B, II-C, III |
| M7 Bias statement and reference jitter | DONE. The false "no fixed bias" sentence is replaced with the per-follower mean range −0.52…+0.30 µs and the sign change between sessions. A three-cornered-hat split and the follower-to-follower SD are added. | Sec. IV-B |
| M8 Free-running vs. triggered | DONE. 52 fps is removed from the abstract. The body says "free-running (untriggered) QVGA". The full triggered sync matrix is given inline, including the 15-fps and VGA rows, plus "Synchronized delivery above QVGA 10 frames/s is therefore limited by radio contention". | Sec. IV-E |
| M9 0.3-mm triangulation floor | DONE (deleted). Replaced by the honest statement that the camera-path spread is the larger timing term. | Sec. V |
| M10 Reprojection 0.16–0.42 px | DONE (deleted). The `zhang2000` citation was removed; the entry stays in the bib, uncited. | Sec. IV-E |

M6 detail:
- Added, with sources:
  - offset/pair formula from t1–t4 (`ftm_sync.c`);
  - 32 FTM frames per session, 1 s session interval, on the hotspot channel;
  - OLS over the latest 64 frames, with RTT-MAD rejection at k = 4 (`sdkconfig`, `clock_model.c`; LaTeX comment cites the paths);
  - rate ratio ~1.2 ppm and residual SD < 4 ns, flagged as "on a later build" and "internal" (`docs/tracking-performance-status.md`);
  - MCPWM 1-MHz timer, so deadlines are quantized to 1 µs (archived `firmware/3939b066398cec36/main/strobe_gpio.c`);
  - single USB supply.
- Omitted (not documented anywhere I found): node spacing, line of sight, burst bandwidth, and whether the hotspot carried camera traffic during C1. The text says "node spacing and line-of-sight conditions are not documented."
- The channel number (6) appears only in the current `sdkconfig`. It is not in the measured-build archive, so it is not stated.

### Referee minor issues

| Minor item | Status | Where |
|---|---|---|
| "held" → "largest observed" | DONE | Abstract |
| "purely by FTM" → "by FTM (with a coarse UDP epoch hint)" | DONE | Contribution 1 |
| Channel skew wording | DONE: "timebase error is common-mode; channel skew was not calibrated and is expected to be sub-sample" | Sec. III Acquisition |
| Fault (iii) found by health telemetry | DONE | Sec. IV-D |
| "only source with no missed cycle" → "in its single record" | DONE | Sec. IV-A |
| "within 2 µs" → "(2.75 µs under provisional camera load)" | DONE | Conclusion |
| "upper-bound" → "include" | DONE (sentence now reads "They include …") | Sec. V |
| "consistent with contention" → "possibly due to" | DONE | Sec. IV-B |
| "purely from software latency" → "mainly" | DONE | Sec. IV-C |
| Fig. 1: label font ≥ 8 pt, no crossing arrows, camera count | DONE. Bus layout, every label at 8 pt, no line crosses text (vision-checked at 200 dpi). The caption states every node has an OV5640. | `make_figures.py` Fig. 1; caption |
| Fig. 2 tick label "NTP-\nstyle", crammed "1 ms" | DONE. Tick is now "NTP\nstyle"; "1 ms" is 8 pt and moved inward. | `make_figures.py` |
| Fig. 3: zero line, "follower minus node 2", 60-s wording | DONE. Zero line added, caption updated, axis reads "four 60-s records concatenated". | `make_figures.py`; caption |
| Table 2 "nearest-rank" | DONE. Now "nearest-sample quantile (index round(p(n−1)))"; numbers are unchanged. The script comment is fixed too. | Sec. III; `make_figures.py` `summ()` |
| p99 in abstract without a column | DONE (p99 dropped from abstract) | Abstract |
| L row provisional | DONE (italic row) | `make_figures.py` table emitter |
| Footnote polling | DONE: C1/C2 "no deliberate polling"; H1–H3 "≈5 Hz health polling" | Table 2 footnote |
| Column balance | DONE: `\IEEEtriggeratref{9}`; both columns end at ~66 % of page 4 (vision) | End of main.tex |
| Abbreviated journal names; drop "[Online]. Available" | DONE: all entries use abbreviations and `note={doi: …}`, no url field; 0 "[Online]" in the PDF | refs.bib |
| Missing refs (802.11 std, ptpwlan2009, deng2020) | DONE (IEEE Std 802.11-2020 added; both uncited refs now cited). ESP-IDF docs: NOT DONE (no DOI, and space is tight). | Sec. I |
| [8]/[9] placeholder pages | Checked. CrossRef/OpenAlex give 1–4 (ETFA) and 390–395 (ICCC) as the registered pages. Kept. | refs.bib |
| RFC 5905 typed as `@book` | DONE (`@misc`, "IETF RFC 5905") | refs.bib |
| Abbreviations defined on first use | DONE: TSF, AP, MAC, PSRAM (as pseudo-static RAM), GPTimer, MCPWM, SD, p95, QVGA (320×240), VGA (640×480) | Sec. I–IV |
| t1–t4 unused | DONE (now used in the pair formula) | Sec. II-B |
| TODOs, supervisors, repo 404, graphical abstract | NOT DONE (author/admin; outside a text-only revision) | Front matter; README checklist |
| Loopback channel-skew record, min-RTT NTP, power draw | NOT DONE (needs bench data) | — |

### Venue items

| Venue item | Status | Where |
|---|---|---|
| R1 Comparison table | DONE: Table 1 "Comparison With Prior Wireless Time Alignment" (Work, Platform, Method/stamp layer, External, Error); see the row details after this table | Sec. I, Table 1 |
| R2 Abstract | DONE: 158 words, 7 numerals, uses "In this letter, we show", no refs; FTM is defined; ESP32-S3/OV5640 are product names | Abstract |
| R3 References ~18–22, with 3–5 Sensors Letters papers | DONE: 21 cited, 5 of them LSENS | refs.bib, Sec. I |
| R4 Title 11–13 words | DONE: "Microsecond Clock Alignment of Wireless ESP32 Tracking Cameras Using Wi-Fi Fine Timing Measurement" (13 words); no "Low-Cost" | Title |
| R5 Figure strategy | PARTIAL: 3 figures plus 2 tables; no photo (none available) | — |
| R6 Keywords | DONE: "wireless sensor networks" (replaced "low-cost instrumentation") | Index terms |
| R7 Authorship | NOT DONE (author decision) | — |

R1 row details. Each number was verified against the cited paper text:
- Elson [11]: 1.85 ± 1.28 µs, kernel stamps, GPIO + logic analyzer. Taken from the OSDI'02 PDF.
- Gundall [12]: ±30 µs, GPIO with a third ESP32 as observer. Taken from the arXiv 2511.14457 text.
- Song [18]: 99 % < 1 µs at 100 % load (< 200 ns at 50 %). Taken from the abstract; the external measurement method is "n.s." (not stated in the abstract).
- WildPose v2 [6]: ≤ 40 ms. Taken from the abstract.

TSF and NTP rows were omitted; they already appear as measured baselines in Table 2.

## 2. New numbers computed, and how

Everything here comes from `analysis/offsets.csv` with stdlib Python inside `make_figures.py`, and every value has an `assert` there. A failing assert stops the build. Values are also dumped to `figures/stats.json`.

The four live-FTM records are C1 = `065110-campaign/00-00-mcpwm-ftm`, H1/H2 = `173016/00,01`, and H3 = `174159/00`.

| Number in text | Value | Method |
|---|---|---|
| Per-follower mean range | −0.523 … +0.302 µs (text: −0.52 … +0.30) | Mean of each follower's offsets in each of the 4 records (12 means) |
| Sign pattern | C1: 3/3 positive; H1–H3: 8/9 negative | Same 12 means |
| Reference-node SD (three-cornered hat) | 0.36–0.46 µs | For each record: join offsets d_i = f_i − ref at the same second (60 complete triples). Then var(ref) = mean of the three pairwise cov(d_i, d_j). |
| Follower SD (three-cornered hat) | 0.32–0.59 µs | sqrt(var(d_i) − var(ref)) |
| Common-mode share | 30–60 % of each follower's variance | var(ref)/var(d_i) |
| Follower-to-follower SD | 0.53–0.78 µs | pstdev(d_i − d_j) per pair, per record |
| Follower–follower correlation | 0.34–0.59 | Pearson on the same triples (not quoted in text) |
| MCPWM quantization SD | 1/√12 ≈ 0.29 µs | 1-µs tick (`resolution_hz=1000000`, archived `strobe_gpio.c`), uniform rounding |
| Excluded 25-s MCPWM records, max | 2.375 µs (n = 150) | `20260908-171055/{00,01}-mcpwm-ftm`, max \|offset\| |
| No-sync follower drift | 0.4–6.1 µs/s | OLS slope of offset vs. time per follower, both campaign MAC records |
| Worst-case factors | TSF/FTM = 108× (two orders); NTP/FTM = 3.3×10⁴ | 182.188 / 1.688 and 55 503.062 / 1.688 |
| Pooled 4-record SD | 0.66 µs, n = 720, max 1.937 | Recomputed (was already in text) |
| Trigger sync matrix | QVGA 10/15/30/60 and VGA 10/15/30 rows | `test-output/sync-matrix.csv`, asserted cell by cell |

No existing measured number changed. Every Table 2 cell and every previously quoted value is identical to the pre-revision build.

## 3. References added (all fetched from CrossRef by DOI, titles and authors checked against OpenAlex)

| Key | DOI |
|---|---|
| siaw2023 (LSENS) | 10.1109/LSENS.2023.3239360 |
| li2025 (LSENS) | 10.1109/LSENS.2025.3590157 |
| aakanksha2025 (LSENS) | 10.1109/LSENS.2025.3537116 |
| maswoswere2026 (LSENS) | 10.1109/LSENS.2026.3680398 |
| castillo2023 (LSENS) | 10.1109/LSENS.2023.3300823 |
| ieee80211 (IEEE Std 802.11-2020) | 10.1109/IEEESTD.2021.9363693 |

Notes on these entries:
- Previously present but uncited, now cited: ptpwlan2009 (10.1109/ISPCS.2009.5340203) and deng2020 (10.1109/TIM.2019.2928615).
- Removed from the cited set: zhang2000, along with the deleted reprojection sentence.
- hartley2004, alexander1991, wand2024, ftmbroadcast2023: dropped from the bib, since they were never cited.
- Aakanksha: CrossRef garbles the third author's name (given "Rajagopalan A.", family "N."). Written as "A. N. Rajagopalan" per OpenAlex, with a comment in the bib.
- Not added: LSENS.2022.3233577 (FTM site survey). It is not relevant to time alignment.

## 4. Final metrics

| Metric | Value |
|---|---|
| Page count (`pdfinfo`) | **4** |
| Abstract words | 158 |
| Abstract numerals | 7 tokens by regex (802.11, "32" and "3" inside ESP32-S3, "5640" inside OV5640, 1.7, 182, 55.5); only 3 are measured values |
| Cited references | 21 (5 of them IEEE Sensors Letters) |
| Title words | 13 |
| Overfull boxes | 0 |

## 5. Vision QA (pdftoppm, 80 dpi; Fig. 1 also at 200 dpi)

| Page | Verdict | Notes |
|---|---|---|
| 1 | PASS | Title, abstract, keywords and Table 1 are clean. Table 1 is tight but within the column. Footnote order was fixed (a, b in reading order). Vision misread "40 ms" as "40 ns" at 80 dpi; `pdftotext` confirms "40 ms". |
| 2 | PASS (after fix) | The first pass FAILED: the host arrow crossed the Wi-Fi label. I moved the label and arrow, re-rendered at 200 dpi, and the recheck passed with no line through any text and 8-pt labels comparable to the caption. |
| 3 | PASS | Table 2, Fig. 2 and Fig. 3 (with the zero line) are legible with no collisions. |
| 4 | PASS | Columns are balanced (both end at ~66 %) with `\IEEEtriggeratref{9}`. No overflow. |

Non-blocking points from QA, left as is:
- Fig. 3 uses a 65-s pitch, so the x-axis runs to about 255 s. The separators sit in the gaps.
- Fig. 2 no-sync top whisker is near the axis top.
- "1.7–1.9 µs" in Sec. V refers to the worst offsets of the C1 and H3 records; per-record worst values range 1.56–1.94.

## Needs bench work

- **M1: optical common-event test.** Fire a single short IR LED flash (≤ 1 row period, ~25 µs) from a GPIO at known shared times, seen by all cameras. Then measure each camera's band row y_k, compute exposure time t0 + y_k·t_row, and report inter-camera exposure differences over ≥100 flashes. This is the only way to support any exposure-sync claim, and it is what turns the letter into a sensor-level result.
- **M2: ≥30-min live-FTM record on the current (wrap-fixed) firmware.** The record should cross more than 6 FTM 48-bit wraps (281.47 s), and ideally the 32-bit MAC wrap (~71 min). It should also report time-to-ready after boot and after a responder restart, and address the ~8 h readiness loss (fault iii).
- **Common-firmware live-FTM repetitions.** The source comparison has n = 1 live-FTM record; complete the planned three blocks.
- **Min-RTT-filtered NTP-style baseline.** Needs per-exchange logs or a re-run (M5c).
- **Analyzer channel-skew loopback.** Put all four probes on one GPIO for 60 s.
- **Camera-load timing record without glitches.** This would replace the provisional L row and its 2.75 µs worst offset.
- **Undocumented test conditions.** Node spacing, line of sight, channel occupancy, and an FTM-on-same-channel camera traffic test. Without these, the M6 parameter set cannot be completed.
- **Power draw with Wi-Fi power save disabled** (reviewer question 12).
- **Triggered-capture yield above QVGA 10 fps.** This is a firmware and radio scheduling problem; any improvement must be re-measured.
- **Photo of the bench setup** for R5, if a combined Fig. 1(b) is wanted.
