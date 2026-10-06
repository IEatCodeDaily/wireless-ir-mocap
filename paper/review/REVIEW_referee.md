# Referee report: IEEE Sensors Letters (Sensor Applications)

**Manuscript:** "Microsecond Wireless Clock Alignment for Low-Cost Active-Infrared Tracking Cameras Using Wi-Fi Fine Timing Measurement" (R. P. Wardana, ITB)
**Files reviewed:** `paper/main.pdf` (4 pp.), `main.tex`, `refs.bib`, `make_figures.py`, `figures/table_records.tex`, `figures/stats.json`
**Ground truth checked against:** `Thesis v2/experiments/reports/timesync-2026-09-09/` (`timesync_report.md`, `evidence_review.md`, `analysis/offsets.csv`, `analysis/per_run_node.csv`), project `docs/` (TIMESYNC_*, CURRENT_STATUS, ACCURACY_TODO, TRACKING_FPS, PIPELINE_TIMESYNC), and `git log`.
**Method:** I recomputed every Table 1 row and every abstract number from `offsets.csv` with stdlib Python, using both the script's quantile rule and true nearest-rank. I also ran a three-cornered-hat split on simultaneous follower offsets. I did not edit any manuscript file.

---

## 1. Desk-screen verdict (Associate Editor)

**Verdict: borderline. It would probably be sent out, but there is a real (~40–50 %) desk-reject risk in its current form.**

Reasons it could be sent out:
- It is a clean, compact, externally measured result on commodity hardware. The 1.7 µs result is backed by a logic analyzer rather than self-reported fit residuals.
- The acceptance rules are explicit, no outliers are removed, failures are disclosed, and data and code are promised. This reads as honest.
- It is relevant to low-cost multi-camera sensing, and the author picked the "Sensor Applications" subject correctly.

Reasons an AE could desk-reject:
1. **Scope.** The measured quantity is the *GPIO output phase of four microcontrollers*. No sensor-level (optical or camera-exposure) timing is measured. A Sensors Letters AE screens for "direct relevance to sensor design/application". As written, this is a Wi-Fi clock-synchronization letter with a camera in the title. It would fit IEEE Commun. Lett., IEEE Embedded Syst. Lett., or ISPCS better. The title promises "clock alignment for … cameras". The one camera-level number in the paper (trigger spread 28 µs median, 166 µs p95) is *~100× worse* than the headline. Worse, it comes from software timestamps, not exposure.
2. **Thin evidence for a headline.** Live FTM on the common firmware is **one** 60-s record (180 pulse pairs). All live-FTM data in the paper total 4 min per follower, and no record spans even one 48-bit FTM wrap (281 s). The paper itself says this is a "finite-record extremum".
3. **Single student author** with a `% TODO: add supervisors` comment, plus a data repository that currently returns HTTP 404. Neither causes a desk rejection by itself. Both lower the AE's prior.

**What flips the screen:** one optical common-event measurement (Major issue M1). The paper then has a sensor-level result, and the GPIO data become the mechanism behind it. Page 4 is ~70 % empty, so there is room.

**Scope fit:** Acceptable for "Sensor Applications" *only if* it is framed as a camera/sensor-network timing result with at least one sensor-level measurement. As a pure clock-transfer paper, the scope fit is weak.

---

## 2. Summary of claims

1. Four ESP32-S3 + OV5640 nodes detect IR markers on-board and send centroids over Wi-Fi.
2. Clocks are aligned by an affine fit (r = a·ℓ + b) to IEEE 802.11 FTM hardware timestamps. Events are emitted by MCPWM hardware.
3. External logic-analyzer measurement, with five clock sources on one firmware image and one output path:
   - live FTM worst offset 1.688 µs (SD 0.67 µs, n = 180);
   - AP TSF 182 µs;
   - NTP-style UDP 55.5 ms;
   - no sync 187 ms.
4. Four clean live-FTM records (720 pairs): worst offset 1.937 µs, p99 1.63 µs.
5. Swapping only the edge-generation backend changes jitter 50×, so the output path must be held fixed.
6. Three implementation faults (clock domain, timestamp wrap, readiness loss) are invisible to fit residuals.
7. Frame triggering: 28 µs median spread at QVGA 10 fps. Free-running centroid streaming runs at ~52 fps per node.
8. Conclusion: alignment "within 2 µs". The clock is "no longer the limiting term".

---

## 3. Major issues

**M1. No sensor-level timing. The title and abstract imply camera synchronization that was never measured.**
- *Location:* Title; abstract sentences 1–2; Sec. IV-E; Sec. V; Conclusion.
- *Problem:* The abstract opens with "every view of a marker is exposed at the same instant. We show that commodity Wi-Fi can replace that wire". Every µs-level number is GPIO phase with **cameras off**. Exposure skew is explicitly unmeasured (Sec. V; report §6). The only camera-path number is a software frame-start timestamp spread: 28 µs median and 166 µs p95 at QVGA 10 fps. The sync matrix also shows VGA at 107–596 µs median and up to 1.52 ms p95, which the paper omits. So the actual camera-level agreement is 1–3 orders of magnitude worse than the headline. A reviewer will say the paper solves the wrong bottleneck.
- *Fix (≈0.3 page, a few days of bench work):* Add an optical common-event test. Fire one short IR LED pulse (≤ one row period, ~25 µs) from a GPIO, visible to all cameras, at known shared times. With a rolling shutter, each camera sees the flash as a bright band at row y_k, so exposure time = t0 + y_k·t_row. That is exactly the paper's own row model, measured to ~1 row (25.75 µs). Report the distribution of inter-camera exposure-time differences over ≥100 flashes. This converts the paper into a sensor paper and directly tests the row-timing model. If it cannot be done, retitle to "…Clock Alignment for Low-Cost Wireless Camera Nodes…" and remove "exposed at the same instant" from the abstract.

**M2. The firmware described is not the firmware measured. The clock-arithmetic fixes postdate the data.**
- *Location:* Sec. II-B item (ii); Table 1 footnote; Data availability.
- *Problem:* All timing data are from 8–9 Sept builds `33a74b5c…`, `e0ac899e…` and `507f8d74…`. Later evidence (CURRENT_STATUS, 10 Sept) shows a 72.842 645 s epoch error after the 32-bit MAC rollover in that era's firmware. The repo history has wrap fixes on 23–25 Sept: "Extend FTM timestamps on the MAC counter's real wrap period", "extend responder FTM stamps across the 48-bit air wrap" and "Anchor the MAC clock wrap to the local timer". Sec. II-B(ii) describes the wrap handling as done. No reported record is longer than 60 s, so none crosses a 281 s FTM wrap or a 71 min MAC wrap. The wrap handling is therefore **unvalidated by any presented measurement**, and the measured builds had a known rollover bug. The ~8 h readiness loss (fault iii) is plausibly related, and its root cause is "not established" (report §4.1).
- *Fix:* State the exact measured build hashes in the paper or in a footnote of the data statement. Either (a) re-run at least one ≥30 min live-FTM record (>6 FTM wraps) on the described firmware, or (b) describe exactly what was measured and add a sentence that wrap handling across >60 s was not externally validated. Option (a) is strongly preferred. It also answers M3.

**M3. Statistical weight is too small for the headline, and the pooling hides condition differences.**
- *Location:* Abstract ("Across four clean 60-s FTM records"); Table 1; Sec. IV-B.
- *Problem:*
  - (a) The common-firmware live-FTM comparison is n = 1 record. The FTM-vs-holdover claim rests on 1 vs 2 records.
  - (b) H1–H3 were run **under health polling of 233–239 requests per record** (report §2.1, evidence_review #6). The campaign record C1 had no deliberate polling. The paper calls all four "clean" without stating that the loads differ.
  - (c) The 720 pairs are not independent. All three followers share one reference edge (measured follower–follower correlation 0.35–0.59), and successive pulses are serially dependent. The "720 pairs" phrasing implies more replication than exists.
  - (d) Total live-FTM evidence is 240 s per follower.
- *Fix:* Say "four 60-s records (240 s per follower, three builds, two sessions)" and state the polling condition in the Table 1 footnote. Drop the pooled-n emphasis from the abstract. Add one long record (see M2). Report per-node rather than pooled statistics, or a three-cornered-hat decomposition (M7).

**M4. Exclusion rules are applied inconsistently, and "fixed before analysis" is not credible for the historical records.**
- *Location:* Sec. III "Acceptance rules, fixed before analysis"; Sec. IV-C.
- *Problem:* The rules were defined in the 9 Sept reanalysis (report §2.4) *after* the 8 Sept H1–H3 data existed. Records "shorter than 60 s" are excluded from the FTM claim. Yet the backend comparison (Sec. IV-C, abstract "fiftyfold") uses **25-s** records. Those same 25-s exclusions include MCPWM/live-FTM records (`20260908-171055/00,01-mcpwm-ftm`) with a mean bias of −0.96 to −0.98 µs and max **2.375 µs**. They would break the "within 2 µs" statement. The 25-s backend comparison also ran on build `34e1a3df…`, which **predates the epoch repair**, and used GPTimer rather than the final MCPWM path.
- *Fix:* Change "fixed before analysis" to "fixed before the final reanalysis; historical records predate it". Apply one rule. Either include the 25-s MCPWM records as a short-record sensitivity row (max 2.375 µs), or state explicitly that they were excluded and what they showed. Label the backend comparison as "25-s, pre-repair build, GPTimer final rung" in the text.

**M5. Comparison baselines are weak or uninformative, and the improvement factors are overstated.**
- *Location:* Abstract; Sec. IV-A ("five orders of magnitude"); Conclusion ("three orders … better than beacon timing and four better than a naive software exchange").
- *Problem:*
  - (a) **The "three orders of magnitude better than beacon timing" claim is wrong.** Worst-case 182/1.69 = 108× and SD 21.3/0.70 = 30×, which is about two orders and 1.5 orders respectively.
  - (b) The no-sync figure (187 ms) is an arbitrary boot-epoch phase. The paper's own Fig. 2 caption says so. The source report says verbatim: "An improvement factor using that arbitrary baseline would be misleading". The abstract and the "five orders" sentence still use it as a comparator.
  - (c) The NTP-style baseline is the latest single sample, with no min-delay filter and no servo. That is a strawman. Reviewers will ask for a min-RTT-filtered estimate, which is cheap to add offline if the per-exchange logs exist, or for SNTP/chrony.
  - (d) There is no comparison to the closest prior art on the same chip (Gundall 2025, RBS on ESP32, ±30 µs).
- *Fix:* Correct "three orders" to "two orders" (worst case). Drop the no-sync number from the abstract and from the "five orders" sentence; report its *drift/jitter* instead. Either add a min-RTT-filtered NTP-style row computed from logged exchanges or relabel it "unfiltered single-exchange baseline". Add one sentence placing 1.7 µs against the ±30 µs RBS result in [8].

**M6. Missing method details that a reviewer needs to judge or reproduce the FTM result.**
- *Location:* Sec. II-B, II-C.
- *Problem:* There is no formula for how (ℓ, r) pairs are formed from t1–t4 (offset = ((t2−t1)−(t4−t3))/2?). Also missing:
  - FTM burst configuration (frames per burst, burst period, bandwidth), channel, and exchange rate;
  - fit window length and weighting, outlier rejection, model update rate;
  - the measured rate ratio (docs: ~1.2 ppm) and fit residual (σ < 4 ns);
  - node spacing and environment (LOS, distance, other traffic), and whether the hotspot carried camera traffic;
  - MCPWM timer resolution and how the deadline is quantized;
  - how the "coarse UDP epoch announcement" is protected against its own latency.

  "Holdover freezes the first valid model" omits the model's age at the start of the record, which decides whether the holdover result means anything.
- *Fix:* Add a 6–8-line parameter paragraph or a small inline table. Space is available on p. 4.

**M7. Reference-node jitter is folded into "follower" error, and the bias statement is false.**
- *Location:* Sec. IV-B: "means per follower range from −0.52 to +0.20 µs, so there is no fixed inter-node bias above the analyzer's resolution."
- *Problem:* (a) Analyzer resolution is 62.5 ns. Per-follower means of up to |0.52| µs are **8× above resolution**, so the conclusion contradicts the numbers. (b) Recomputed per-follower per-record means span **−0.523 to +0.302 µs**, not up to +0.20 (+0.20 is C1's pooled mean). The bias also changes sign between sessions: H1–H3 are all negative, C1 all positive. That looks like a session/build-dependent offset of a few hundred ns, which is worth stating rather than denying. (c) My three-cornered-hat analysis of simultaneous offsets gives a reference-node SD of ~0.3–0.5 µs per record and a per-follower SD of ~0.3–0.6 µs. A large part of the reported 0.6–0.67 µs SD is common-mode reference jitter.
- *Fix:* Replace the sentence with: "per-follower means ranged from −0.52 to +0.30 µs and changed sign between sessions, indicating a build/session-dependent bias of a few hundred nanoseconds". Add follower-to-follower SD, or a three-cornered-hat split, as one sentence: it attributes the jitter and strengthens the paper.

**M8. The free-running versus triggered distinction is hidden, and the usable synchronized frame rate is 10 fps.**
- *Location:* Abstract last sentence; Sec. IV-E.
- *Problem:* "~52 frames/s per node" is **free-running** (unsynchronized) streaming at QVGA with no markers in view. Triggered (synchronized) capture achieved 100 % yield only at QVGA 10 fps. At 15/30/60 fps yield was 52/59/46 %. At VGA it was 32 %, 0 % and 62 %, with medians of 107–596 µs. The 15 fps and VGA rows are omitted. A reader of the abstract will assume synchronized 52 fps.
- *Fix:* State "free-running" in the abstract, or drop the 52 fps sentence. Report the full sync matrix in one compact line, or as a 3-row table at the end of Table 1. Say plainly that synchronized delivery above 10 fps is currently limited by radio contention.

**M9. The 3-D error-budget argument is unsupported.**
- *Location:* Sec. V: "the ≈0.3-mm triangulation floor expected from 0.3-px centroid noise at 1 m range".
- *Problem:* Neither 0.3 px centroid noise nor 0.3 mm is measured or derived. With the calibrated focal length (~540 px), 0.3 px at 1 m is ~0.56 mm lateral per ray before geometry. Separately, if the camera path (166 µs p95 trigger spread, 12.4 ms rolling shutter) dominates, the relevant comparison is that path, not 2 µs. The "clock is no longer the limiting term" conclusion is true but trivially so, and it undercuts the motivation for chasing microseconds.
- *Fix:* Either show the one-line derivation with the stated f, baseline and noise source, or delete the number. Reframe the motivation honestly: µs clock transfer makes the *camera path* the only remaining timing error, and M1's measurement quantifies that path.

**M10. Unverifiable number: reprojection error 0.16–0.42 px.**
- *Location:* Sec. IV-E, last sentence.
- *Problem:* I found no artifact in the provided ground-truth folders or docs that reports this number. "Single-frame reprojection error" is not a standard calibration figure of merit (RMS over N views is). It is also irrelevant to the timing claim.
- *Fix:* Delete it. That saves a line and removes an untraceable number. Otherwise cite the artifact and give RMS over N views.

---

## 4. Minor issues

**Wording and claims**
- Abstract: "Live FTM *held* the worst … offset to 1.688 µs" implies a bound. Use "the largest observed offset was".
- Contribution 1, "time-aligned purely by FTM": a UDP epoch announcement is also required. Write "FTM-based, with a coarse UDP epoch hint".
- Sec. III: "Analyzer timebase and channel skew … both are common-mode or sub-sample". Timebase error is common-mode; channel skew is not, and it was not measured (the report says so). Fix: one 60-s loopback record with all four probes on one GPIO, which takes 10 minutes and removes the doubt. Otherwise write "not calibrated; expected sub-sample".
- Sec. IV-F fault (iii): "Each was found only by the external pulse measurement" is false for (iii). The readiness loss was found by preflight health telemetry (report §4.1).
- Sec. IV-A: "Live FTM was also the only source with no missed or late cycle": the claim is true, but FTM had one record and the others had two, so exposure is halved. Add "in its single record".
- Conclusion: "to within 2 µs" is contradicted by the camera-load record (2.75 µs). Write "within 2 µs with cameras idle (2.75 µs under provisional camera load)".
- Sec. V: "upper-bound the clock-transfer error". Only true if the error terms do not cancel. Use "include".
- Sec. IV-B: "consistent with added radio and memory contention" is speculative; no mechanism was measured. Use "possibly due to".

**Figures**
- Fig. 1: label text is 5.6 pt, below the IEEE minimum (~8 pt), and the dashed FTM arrows cross the GPIO arrows. Node 2 is drawn with an OV5640 while Sec. IV-E says "all three cameras" (and docs show node 2 as camera-less in later configs). Make the camera count consistent across abstract ("four-camera"), Fig. 1 and Sec. IV-E.
- Fig. 2: tick labels split awkwardly ("NTP-\nstyle"), and the "1 ms" label is crammed at the right edge. Consider marking the FTM boxes' worst values. Whiskers at 0–100 % are fine; the caption states it.
- Fig. 3: records are concatenated at a 65-s pitch while the axis says "60 s records". Add a zero line. Overplotting hides per-node means, so either use per-node offsets in the legend or add per-record mean ticks. Say "follower minus node 2" in the caption.
- No figure or table shows the backend comparison (the "fiftyfold" claim), which is text only. That is acceptable, but if space allows, add 3 rows to Table 1.

**Table 1**
- The caption says "nearest-rank p95". `make_figures.py` uses `round(p·(n−1))`, which is the nearest-sample/NumPy-"nearest" rule, **not** nearest-rank (⌈p·n⌉). Four rows differ under true nearest-rank (see §5). Fix the wording, not the numbers.
- The abstract quotes p99 (1.63 µs) but the table has no p99 column. Add it or drop the p99 from the abstract.
- The magnitudes mix µs and hundreds of ms with thin-space grouping. Acceptable, but consider ms for the no-sync and NTP rows.
- The "L" row is provisional (glitches). Put it in italics or move it to text so it does not read as clean.
- The footnote says H1–H3 came after "one reference restart". Also say "under 5 Hz health polling".

**References**
- `\IEEEtriggeratref{11}` yields unbalanced columns on p. 4. Tune it or use `\balance`.
- Use IEEE abbreviated journal names (IEEE Internet Things J., IEEE Trans. Ind. Informat., IEEE Trans. Pattern Anal. Mach. Intell.) and drop the "[Online]. Available: https://doi.org/…" lines. Sensors Letters style accepts the DOI alone, which saves ~8 lines.
- Missing: the ESP-IDF Wi-Fi/FTM documentation (MAC clock API, FTM procedure); IEEE 802.11-2020 itself for FTM/TSF; PTP-over-WLAN work (`ptpwlan2009` is already in refs.bib but uncited); at least one low-cost/wireless mocap system paper to justify the application (e.g., `deng2020` is in refs.bib but uncited).
- [9] (ICCC 2026) and [8] (ETFA 2025): check that the final page numbers are not placeholders ("pp. 1–4").
- [3] RFC 5905 is typed as `@book` with institution. Use `@techreport`/`@misc` with "RFC 5905, IETF".

**Notation and abbreviations**
- Define on first use: MCPWM, GPTimer, TSF (written as "beacon timing (TSF)" without expansion), PSRAM, MAC, AP, SD, p95/p99, VGA/QVGA.
- t1–t4 are introduced but never used in an equation. Either give the offset equation or drop them.
- ℓ is used both as a timestamp and as "local MAC time"; ℓ* is the deadline. That is fine, but state the units (µs, MAC domain).
- "frames/s" vs "fps": consistent, good. "60-s record" vs "60 s records" in the Fig. 3 axis: make them consistent.

**IEEE style and administrative**
- Remove the TODO comments. Add supervisors and an IEEE membership mark if any.
- The data repository URL currently returns **HTTP 404**. A broken availability statement is a credibility hit at screening. Make it public or add a Zenodo DOI before submitting.
- Sensors Letters requires a graphical abstract on submission (README checklist).
- Abstract is 189 words; it fits the limit but is dense with numbers. Trim per M5 and M8.

---

## 5. Number audit (recomputed from `analysis/offsets.csv`)

Script rule = `round(p·(n−1))` on sorted |offset| (as in `make_figures.py`). NR = true nearest-rank `ceil(p·n)`.

### Table 1

| Row | Paper (n / mean / SD / p95 / max) | Recomputed | Status |
|---|---|---|---|
| No sync C1 | 179 / −75 278 / 78 662 / 185 178 / 185 234 | 179 / −75 278.1 / 78 661.7 / 185 178.4 (NR 185 185.4) / 185 233.8 | match (p95 rule-dependent) |
| No sync C2 | 179 / −75 548 / 78 754 / 186 842 / 186 896 | 179 / −75 548.2 / 78 754.2 / 186 842.1 (NR 186 847.1) / 186 896.3 | match |
| NTP-style C1 | 179 / −1 093 / 5 062 / 10 203 / 39 774 | 179 / −1 093.4 / 5 062.1 / 10 202.8 (**NR 10 279.4**) / 39 774.2 | match under script rule; **mismatch if "nearest-rank"** |
| NTP-style C2 | 180 / −40.94 / 5 925 / 8 968 / 55 503 | 180 / −40.94 / 5 924.6 / 8 968.3 / 55 503.1 | match |
| AP TSF C1 | 179 / −8.33 / 22.73 / 52.25 / 176 | 179 / −8.33 / 22.73 / 52.25 (**NR 60.19**) / 176.19 | **p95 differs under nearest-rank** |
| AP TSF C2 | 179 / −12.07 / 19.59 / 36.00 / 182 | 179 / −12.07 / 19.59 / 36.00 (**NR 39.31**) / 182.19 | **p95 differs under nearest-rank** |
| FTM holdover C1 | 178 / −0.06 / 0.63 / 1.25 / 1.62 | 178 / −0.057 / 0.626 / 1.250 / 1.624 | match |
| FTM holdover C2 | 179 / +0.02 / 0.77 / 1.50 / 1.94 | 179 / +0.017 / 0.768 / 1.501 (**NR 1.562**) / 1.937 | **p95 differs under nearest-rank** |
| Live FTM C1 | 180 / +0.20 / 0.67 / 1.31 / 1.69 | 180 / +0.200 / 0.672 / 1.313 / 1.688 | match |
| Live FTM H1 | 180 / −0.28 / 0.64 / 1.25 / 1.56 | 180 / −0.284 / 0.636 / 1.250 / 1.562 | match |
| Live FTM H2 | 180 / −0.30 / 0.60 / 1.19 / 1.62 | 180 / −0.297 / 0.602 / 1.188 / 1.625 | match (1.625 shown as 1.62: half-even rounding; 1.63 elsewhere would be inconsistent) |
| Live FTM H3 | 180 / −0.18 / 0.60 / 1.25 / 1.94 | 180 / −0.182 / 0.604 / 1.250 / 1.937 | match |
| Camera load L | 180 / +0.48 / 0.89 / 1.81 / 2.75 | 180 / +0.477 / 0.886 / 1.812 / 2.750 | match |

**Conclusion:** every Table 1 value reproduces exactly under the script's rule. The caption/method claim of "nearest-rank" percentiles is wrong. Four p95 cells (NTP C1, TSF C1, TSF C2, holdover C2) change under true nearest-rank. Fix the wording ("nearest-sample quantile, index round(p(n−1))"), which matches the source report's "NumPy nearest-sample rule".

### Abstract and text numbers

| Claim | Recomputed | Status |
|---|---|---|
| Live FTM worst 1.688 µs, SD 0.67 µs, 180 pairs | 1.688 / 0.672 / 180 | match |
| AP TSF 182 µs | max over C1, C2 = 182.19 | match |
| NTP-style 55.5 ms | 55 503.06 µs | match |
| Unsynchronized 187 ms | 186 896.25 µs | match (but meaningless; see M5) |
| Four records, 720 pairs, worst 1.937 µs | 720 / 1.937 | match |
| p99 1.63 µs (four records) | 1.625 (both rules) | match (rounding up; H2 max 1.625 is shown as 1.62, so rounding is inconsistent) |
| "fiftyfold" (esp_timer SD 25.7 vs GPTimer 0.52) | 25.710 / 0.516 = 49.8× | match. Note: 25-s, pre-repair build `34e1a3df…`, GPTimer, not MCPWM |
| esp_timer max 110; task SD 1.08, max 5.4; GPTimer SD 0.52, max 1.5 | 110.06; 1.079, 5.375; 0.516, 1.500 | match |
| Per-record SD 0.60–0.67; worst 1.56–1.94 | 0.602–0.672; 1.562–1.937 | match |
| "means per follower range from −0.52 to +0.20 µs" | per-follower per-record means −0.523 … **+0.302** (C1 node 1) | **MISMATCH** (+0.20 is C1's pooled mean) |
| "SD rose from 0.66 to 0.89, worst 2.75" | pooled four-record SD 0.661; load 0.886; 2.750 | match |
| Holdover vs live worst 1.937 vs 1.688 | 1.937 / 1.688 | match |
| Fault (i) biases 3.6–7.5 ms | pair means 3.579 / 3.960 / 7.539 ms (TIMESYNC_MEASUREMENT) | match |
| Fault (ii) 50 / 425 / 475 ms | 50.044 / 424.9 / ~474.96 ms | match |
| Trigger spread 28 µs median, 166 µs p95, 151 triggers, QVGA 10 fps | sync-matrix.csv row qvga/10 | match |
| "at 30 and 60 fps … 30–32 µs median, yield 46–59 %" | 30 fps: 32 µs / 59 %; 60 fps: 30 µs / 46 % | match, but **omits 15 fps (43 µs, 52 %) and all VGA rows** |
| 51.0–53.5 fps, 14 840 records, zero gaps | 50.982–53.479, 14 840, 0 (TRACKING_FPS) | match (QVGA and free-running are not stated) |
| Nine of fifteen planned records | report §4.2 | match |
| Rolling shutter 12.4 ms at VGA | 480 × 25.75 µs = 12.36 ms | match |
| "three orders of magnitude better than beacon timing" | 182/1.688 = 108×; SD 21.3/0.70 = 30× | **WRONG**: two orders |
| "no fixed inter-node bias above the analyzer's resolution" | bias up to 0.52 µs vs 0.0625 µs resolution | **FALSE** |
| Reprojection 0.16–0.42 px | no source artifact found | **UNVERIFIED** |

Extra: three-cornered-hat on simultaneous follower offsets gives reference-node SD ≈ 0.28–0.53 µs and per-follower SD ≈ 0.29–0.61 µs per record. Follower–follower correlation is 0.35–0.59, so a large common-mode share comes from the reference.

---

## 6. Overclaims and unsupported statements

1. "Optical motion-capture cameras normally share a wired trigger so that every view of a marker is exposed at the same instant. We show that commodity Wi-Fi can replace that wire on low-cost microcontroller cameras." The exposure instant was never measured; the camera-level trigger spread is 28–166 µs at QVGA and up to 1.5 ms at VGA.
2. "Live FTM held the worst follower-to-reference offset to 1.688 µs". One record; this is an observed extremum, not a bound.
3. "The four-camera system streams centroids at about 52 frames/s per node." Free-running, unsynchronized, QVGA, no markers in view.
4. "…an external measurement, with acceptance rules fixed before analysis…". The H1–H3 data predate the rules.
5. "…so there is no fixed inter-node bias above the analyzer's resolution." Contradicted by the paper's own means.
6. "Analyzer timebase and channel skew were not calibrated; both are common-mode or sub-sample for relative phase." Channel skew was not measured.
7. "Each was found only by the external pulse measurement…". False for fault (iii).
8. "…which suggests that the fitted rate a is stable over a minute and that the residual is dominated by edge generation and reference jitter rather than model age." The second half is not shown; only one edge path was tested in the campaign. The reference-jitter part is supportable via M7.
9. "The clock model was identical, so a 50× change in SD came purely from software latency between deadline and edge." Plausible, but n = 25 per node, one build, pre-repair; "purely" is too strong.
10. "…align low-cost Wi-Fi camera nodes to within 2 µs without a trigger wire, three orders of magnitude better than beacon timing and four better than a naive software exchange." "Camera nodes" refers to GPIO with cameras off; 2.75 µs under camera load; "three orders" is arithmetically wrong.
11. "The dominant remaining errors in a low-cost wireless tracker are now the rolling shutter, frame delivery over a shared radio, and calibration, not the clock." No tracker-level error budget is measured.
12. "…two orders of magnitude below the ≈0.3-mm triangulation floor expected from 0.3-px centroid noise at 1 m range, so the clock is no longer the limiting term." Neither input is measured or derived.
13. "(ii) … both are epoch-extended before fitting…". As measured, the firmware did not correctly handle the MAC rollover (72.84 s error found after the measurements; fixes committed 23–25 Sept). No record crosses a wrap.
14. "FTM has not, to our knowledge, been used to time-align a wireless camera array". Acceptably hedged, but needs a targeted search (FTM-based time sync on Android/Intel for multi-device capture). Reviewers will check.
15. "Firmware, host software, the analysis script and raw logic-analyzer CSVs are available at …". The URL returns 404 today.

---

## 7. Likely reviewer questions (pre-empt in the text)

1. **"What is the exposure-time skew between cameras?"** This is the first question every reviewer will ask. Pre-empt with M1's LED-band measurement, or retitle.
2. **"How long does it hold?"** Pre-empt with a ≥30 min record across FTM and MAC wraps, plus time-to-ready after boot and after a responder restart (M2).
3. **"Why not PTP over WLAN, or a filtered NTP/SNTP?"** One sentence on why (no hardware timestamping in the ESP32 Wi-Fi path, except via FTM) and a filtered baseline (M5).
4. **"How does it compare to [8] (RBS on ESP32, ±30 µs) and [10] (FPGA MAC, sub-µs)?"** Add a one-line comparison.
5. **"What are the FTM parameters, and how robust is the fit to NLOS, distance, channel load and camera traffic on the same channel?"** Give the parameters (M6). At minimum state test distance and LOS. The camera-load record (+33 % SD) is the only load evidence; say so.
6. **"How much of the 0.67 µs SD is the reference node?"** Three-cornered hat (M7).
7. **"What does the responder's own MCPWM jitter contribute, and is MCPWM edge latency deterministic?"** Report MCPWM timer resolution and loopback skew.
8. **"Does the system scale beyond four nodes?"** FTM is pairwise with one responder. Give the per-initiator airtime and the responder session limit (ESP-IDF limits concurrent FTM sessions).
9. **"Why is synchronized yield only 46–59 % above 10 fps, and is triggered capture usable for tracking?"** M8.
10. **"Is the 1-PPS GPIO representative of the frame-trigger path?"** Explain whether frame triggers (FREX) use the same MCPWM path. If not, the 1.7 µs does not transfer.
11. **"Statistics: are 720 pairs independent?"** State the dependence explicitly (the source report already does).
12. **"Power consumption with power save disabled?"** One number (mA) pre-empts it. Disabling PS is a real cost for battery nodes.

---

## 8. Recommendation

**Major revision** (as submitted, a reject-and-resubmit from a strict reviewer is plausible).

The core engineering result holds and is honestly measured: µs-level external GPIO alignment from ESP32 FTM, compared against TSF and software exchange on a fixed output path, with failures disclosed. Every Table 1 number reproduces from the raw offsets. Several problems block acceptance in a sensors venue:
- the headline is about cameras while no camera/exposure timing is measured, and the one camera-path number is ~100× worse than the headline;
- the decisive live-FTM comparison is a single 60-s record, no record crosses a wrap, and the firmware that was measured had a rollover defect fixed only afterwards;
- the text has one arithmetic overclaim ("three orders" vs TSF) and two internal contradictions (the "no bias above resolution" claim, and the +0.20 mean that is actually +0.30);
- the method claims are inconsistent: "fixed before analysis", "nearest-rank", and the 60-s exclusion rule versus the 25-s backend evidence.

All of this fits within the four pages: p. 4 is ~70 % empty, and trimming the reference URLs frees more space. The most valuable additions are one optical common-event measurement (M1) and one ≥30-min wrap-crossing record on the described firmware (M2). The other fixes are wording and accounting changes that take less than a day.
