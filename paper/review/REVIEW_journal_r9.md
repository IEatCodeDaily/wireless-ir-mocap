# IEEE Sensors Letters — Reviewer 2 report (rev9)

**Manuscript:** "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Tracking: From Node Clocks to Rolling-Shutter Capture" (Regular Letter, EDICS APPL, 4 pp.)
**Reviewer:** R2. I wrote this report before reading any earlier internal review. The section "Issues previously raised and still open" was added afterwards.

---

## Summary of the submission

The authors build a four-node wireless infrared tracker. Each node is an ESP32-S3 with an OV5640 sensor. The node clocks are aligned by an affine fit to IEEE 802.11 FTM hardware timestamps, following the open-source Fine Time Sync project. The letter makes three claims:

1. **Clock layer.** A logic analyzer recorded a 1-Hz GPIO pulse from each node with the cameras idle. Live FTM gives a follower-to-reference SD of 0.67 µs and a maximum of 1.7 µs in one 60-s record. That SD is 32× lower than an AP-TSF baseline.
2. **Capture layer.** One paired 600-s run per arm compares the software and hardware capture paths. A GPTimer-started FREX I²C write plus an MCPWM-latched VSYNC stamp reduces the "delay-removed" cross-camera spread from 41 µs to 2.1 µs (median). This is measured in each node's own clock estimate, so it cannot see clock error.
3. **Robot arm.** A Dobot Magician test gives a 1.5 mm static tool error, and rigid inter-LED distances that hold to 0.5 mm median at sweep speeds up to 570 mm/s.

The engineering is careful, and the hedging is unusually honest. The dataset and the figure script reproduce every macro exactly. However, the letter's headline combines quantities measured on different firmware builds, different reference nodes and different dates. The one experiment that ties clock to capture on the capture build was never run, although the firmware already emits the GPIO pulse that experiment would need.

## Recommendation: **Major revision**

The individual measurements are real and reproducible. I re-ran every macro; all of them match (see the Reproduction log). The letter is not acceptable in its current form, for four reasons:

1. **No measurement of the system claim.** The central claim, cross-camera capture timing on a wireless tracker, is never measured end to end. The "bound" in §IV adds an SD/max from a provisional record on an older build to a median/p95 from a newer build. That is not a bound.
2. **Biased baselines.** The AP-TSF baseline that carries the 32×/30×/108× ratios is read through a different and noisier software path than FTM. The firmware takes a single `esp_wifi_get_tsf_time()` call for TSF, but a best-of-8, span-gated read for FTM. The ratios therefore partly measure the read path, not the time source.
3. **The robot-arm test cannot see sync error at the claimed scale.** At 570 mm/s, a 2 µs (or even 100 µs) skew moves a marker by 1 µm (57 µm). That is far below the 0.5–0.9 mm static noise of the inter-LED distances. The "consistent with the full slope" conclusion rests on two hand-picked sweeps and a 0.05 mm difference. It also contradicts the paper's own global-reset physics.
4. **Too much for one letter.** The letter staples together a clock-sync characterization, a capture-path engineering A/B, a 3-D accuracy check and a latency note. Each is under-powered (n = 1 record or 1 paired run), and the 4-page format forces dense hedges that a reader cannot audit.

All of this is fixable, and most of it without new hardware. One cheap new experiment would turn the letter into a clear single finding: a logic-analyzer capture of the existing `strobe_gpio_fire()` pulse on the capture build. It is not one of the constraints the authors have already accepted.

---

## Major concerns

### M1. The cross-camera skew "bound" is not a bound, and no experiment on the capture build measures it

**Where:** Abstract ("cross-camera skew is bounded by it plus the externally measured clock term, from a different firmware build"); §IV "Cross-camera budget"; Conclusion.

**Problem.** The clock term (record L: SD 0.89 µs, max 2.75 µs, n = 180, *provisional*, two channels with glitches) was measured on a GPIO build from 8 Sep. Its responder was node 2. The capture term (delay-removed spread 2.1/4.1 µs median/p95) was measured on firmware 68cee260 on 6 Oct, with node 0 as responder (Fig. 1 caption). The paper adds an SD/max to a median/p95. Statistics of different kinds do not add to a bound, and neither term is a worst case.

The two terms are also not independent of build. The capture build changes interrupt load: the GPTimer alarm runs at intr_priority 3, the MCPWM capture shares the core, and the FREX trigger path busy-waits on I²C completion for up to 3 ms (`hw_wait_done`, `HWTRIG_DONE_US 3000`). Record L ran at ≈50 frames/s on a different tracking path.

**Evidence checked.** `camera_frex_sync.c` lines 225–378 (capture build) call `strobe_gpio_fire()` right after each hardware-triggered write lands, with the comment "Logic-analyzer reference, after the request landed". The apparatus to measure trigger-to-trigger skew externally on the capture build therefore already exists in firmware. The current paper does not use it.

**What the authors must do.** Run one logic-analyzer capture of the four `strobe_gpio_fire()` outputs (or the VSYNC pins) on build 68cee260 in tracking mode. Report the cross-node skew of trigger landing, or better VSYNC, against the reference. This is not optical exposure, so it falls outside the accepted constraints. It replaces the composed "bound" with a measured number, and it collapses the two layers into one finding.

If this cannot be done, delete the word "bounded" everywhere and state plainly: "Cross-camera skew on the capture build was not measured; the two components were measured separately on different builds."

### M2. The AP-TSF baseline is read through a noisier software path than FTM, which inflates the headline ratios

**Where:** Abstract (32×/30×/108×); §III "Five clock sources"; Table 2; Conclusion ("32× below beacon timing").

**Problem.** The paper says "only the time mapping changes" between sources. The archived campaign firmware does not support that sentence.

**Evidence checked.** The archived campaign source is `timesync-2026-09-09/firmware/3939b066398cec36/main/strobe_gpio.c`:

- **FTM / holdover / no-sync** (lines 55–78, 281): `sample_mac_clock()` reads the MAC clock 8 times, keeps the narrowest esp_timer bracket, and *rejects the sample if the bracket exceeds 10 µs* (`if (extended < 0 || best_span > 10) return false;`).
- **TSF** (lines 266–272): exactly one `esp_wifi_get_tsf_time(WIFI_IF_STA)` call bracketed by two `esp_timer_get_time()` reads. There is no repetition and no span gate. ESP-IDF issue #7244 ("esp_wifi_get_tsf_time takes between 0 and 120 us to return") documents up to 120 µs variable latency for this exact call.

A latency of up to 120 µs taken at the bracket midpoint can produce up to about ±60 µs phase error per edge. The TSF max is 182 µs and the TSF SD is 21.3 µs. I cannot separate the read-path term from the TSF term with the archived data, and neither can the authors. That is precisely the problem.

The NTP-style baseline is likewise a deliberate straw man ("no filtering", latest-offset, unit slope). Reporting "over four orders" against it adds nothing.

**What the authors must do.** Either:

- **(a)** re-run TSF with the same best-of-N, span-gated read (no new hardware; one 60-s record per arm), or
- **(b)** recast the comparison as "FTM vs the ESP-IDF TSF API as exposed". Drop the ratio claims from the abstract and conclusion, and state the read-path asymmetry in §III.

In either case, also drop the NTP-style ratio, or give NTP the same min-RTT filtering that RFC 5905 specifies.

### M3. Live FTM vs holdover is not resolved, so the clock-layer result is "a good affine fit over 60 s", not "live alignment"

**Where:** §III, Table 2 ("Holdover was comparable to live FTM over 60 s (1.937 µs)"); Abstract ("With the clock model updated live…").

**Problem.** Holdover freezes the first valid model after source re-arm. The model is frozen only a few seconds before a 60-s record (3-s warm-up, `timesync_report.md` line 126). Pooled holdover SD is 0.702 µs against 0.672 µs live, and the max is 1.94 µs against 1.69 µs. A 60-s window therefore cannot show that live updating does anything. The abstract's emphasis on "updated live" suggests a benefit that the data do not demonstrate.

The paper also reports a failure "after ≈8 h followers reported clock-not-ready", which is a long-horizon issue. The longest FTM-timed exercise is 600 s, and it has no external reference.

**Evidence checked.** I reproduced FTM holdover n = 357, SD 0.702, max 1.937 µs and live FTM n = 180, SD 0.672, max 1.688 µs (`make_figures.py` stdout, below). The per-follower SDs of the two holdover records are 0.54–0.80 µs, the same range as live.

**What the authors must do.** Say explicitly that over 60 s live FTM and holdover are indistinguishable, so the result characterizes the fitted affine model and the output path. Either drop "updated live" from the abstract, or add one long holdover record (≥10 min) that shows divergence.

### M4. The robot-arm test cannot discriminate the timing claims, its key number is mislabelled, and its row-slope conclusion contradicts the paper's physics

**Where:** §IV "3-D check"; Fig. 3; Abstract last sentence.

**(a) Insensitivity.**

- **Sensitivity.** Marker displacement equals speed × skew. At the claimed 570 mm/s, the HW capture spread (2–4 µs) gives 1–2 µm. Even the SW-path 41 µs gives 23 µm, and record L's 2.75 µs gives 1.6 µm.
- **Noise floor.** The static inter-LED distance SD is 0.86/0.49/0.55 mm (`dynamic.json` summary).
- **Common-mode cancellation.** Inter-LED distances also cancel any skew that displaces all three LEDs equally.

So the dynamic distances (median 0.5 mm, p95 1.5 mm) are within static noise *whatever* the clock or capture timing is. The test validates calibration and detection noise, not the paper's contribution. Putting it in the abstract implies that it does.

**(b) "Within the open-loop arm's repeatability (1.2 mm)" is mislabelled.**

- **Source of the 1.2 mm.** `arm_reference.py` line 96 computes `repeat_ir_dist_median_mm`, the distance between the *tracker's own IR measurements* of the same commanded pose reached from opposite directions.
- **Why it is not the arm's figure.** That number mixes arm backlash with tracker error. It is not the arm's repeatability.
- **Manufacturer figure.** Dobot specifies ±0.2 mm position repeatability (dobot-robots.com Magician spec sheet).
- **Arithmetic.** In any case, a 1.5 mm median is not "within" 1.2 mm.

The registration (world ← robot plus tool offset, RMS 1.2 mm on 12 poses) is also fitted from the same tracker. The 1.5 mm held-out error is therefore a self-registered residual, not accuracy against an independent reference. Accepted constraint 2 (no independent 3-D reference) means the authors must not word it as accuracy.

**(c) "Consistent with the full slope" contradicts §II-C.**

- **Physics stated in §II-C.** In FREX global-reset mode, every row starts integrating at the common reset and stops at its own readout. Under continuous LED light, a row's mean instant is reset + (T₀ + y·t_row)/2, so the predicted slope is t_row/2.
- **What the full slope would imply.** A full t_row slope is what a *rolling* shutter with fixed per-row exposure gives. That would mean FREX is not acting as a global reset in the tracking path, which the title ("Rolling-Shutter Capture") seems to accept.
- **How weak the evidence is.** The full-slope conclusion rests on 0.14/0.12/0.09 mm, the mean of only two sweeps (`_fast()` uses `speed100/yaw` and `speed50/yaw` only). It has no uncertainty, and the effect is ~0.05 mm against 0.5–0.9 mm static noise.
- **Other sweeps disagree.** I recomputed per-sweep shears from `paired.json`. They are non-monotonic in several sweeps: speed15/radial 0.114/0.108/0.115; speed50/radial 0.077/0.035/0.042 (half < full); speed100/radial 0.077/0.061/0.059.

**(d) Data handling not disclosed.**

- **Exclusions.** Slots with speed ≤ 20 mm/s or ≥ 600 mm/s are excluded (102 of 1,858 in-segment slots at slope 1.0).
- **Large errors among kept slots.** Of the kept slots, 3 have an inter-LED error above 5 mm and the maximum is 187 mm (mislabelled correspondences). Neither is reported.
- **Gate in code only.** The ≥ 600 mm/s gate is justified in code as "> arm max: mislabel jumps". That is reasonable, but it must be stated in the paper.

**Evidence checked:**
```
$ python (dynamic.json, seg-speed*.json; same filters as make_figures.py)
1.0 in-seg 1858 kept 1756 excluded(speed) 102  kept med/p95/p99/max 0.45 1.47 1.85 187.21
>300 mm/s n=230 med/p95 0.49/1.57
slots with any |Δd|>5 mm: 3 of 1756; >2 mm: 21
paired.json half-diff (slope 0/0.5/1): speed100/yaw .146/.112/.087  speed50/yaw .129/.119/.085
  speed15/radial .114/.108/.115  speed50/radial .077/.035/.042
```

**What the authors must do.**

- Remove the arm result from the abstract, or reword it as "3-D self-consistency of the calibrated rig".
- Replace "open-loop arm's repeatability (1.2 mm)" with what the number actually is, and cite the 0.2 mm specification.
- Report the exclusions and the maximum.
- Either drop the slope conclusion, or give a per-sweep table with bootstrap CIs and reconcile it with the global-reset model in §II-C.
- State the sensitivity explicitly: at 570 mm/s, the minimum detectable skew given 0.5 mm noise is roughly 1 ms. This is actually a useful, honest number: the arm shows that sync is *not worse than* about a millisecond.

### M5. The capture-layer A/B changes two factors at once, and the "spread" metric is mostly stamp error

**Where:** Abstract ("a hardware-timer trigger start and a hardware-latched frame-start stamp cut … from 41 µs to 2.1 µs"); §IV; Table 3.

**Problem.**

- **Two factors switched together.** `tracking_ab.py` switches `cam hwstamp` and `cam hwtrig` together (`session()` sends both). The trigger effect and the stamp effect are confounded.
- **Lag that is mostly measurement error.** The authors' own counters show that the software stamp lagged the true VSYNC edge by 101–489 µs, varying per frame. Most of the SW-path "spread" is therefore the measurement error of the SW stamp, not a capture-timing difference.
- **What the abstract implies.** The abstract reads as if hardware timing made the cameras 20× better synchronized. What is demonstrated is that a hardware stamp measures VSYNC 20× more consistently, and that hardware triggering keeps the trigger-to-VSYNC delay consistent to about 2 µs.
- **Single run per arm.** n = 1 paired run per arm, with no repeat and no order reversal (SW always first).

**Evidence checked.** I re-ran `tracking_ab.analyse()` read-only on both MCAPs, and it reproduces the stats file exactly (Reproduction log). The node counters in `tracking/ab/tracking-hw.json` show `sw_lag_us=101..489`, `fire_us=2..68`, `done_us=97..170`.

The QVGA wrap-run A/B (`ab-base-clean`, `ab-base2`, `ab-hw3`; AP-TSF timed) has the same two-factor confound. It also shows a smaller gain: delay-removed spread 79–81 → 29 µs median. The paper does not mention that this second A/B exists.

**What the authors must do.**

- Either run the missing factorial arm (hwstamp on, hwtrig off; one 600-s run, no new hardware), or rewrite the claim as "a hardware VSYNC stamp, with a timer-started trigger, measured a trigger-to-frame-start delay that was consistent to 2 µs".
- Describe the SW-path number as dominated by stamp error.
- Report the QVGA A/B as replication of the direction of the effect.

### M6. The title, abstract and body disagree on what shutter model the system uses

**Where:**

- **Title:** "…to *Rolling-Shutter* Capture".
- **§II-C:** "global reset … rows are then read out sequentially".
- **Abstract:** "After the sensor's global-reset trigger, sequential row readout shifts marker times by 2.5–5.0 ms (median), the dominant term".
- **Host side:** timestamps markers at the full slope (rolling-shutter model, citing [24]).
- **§IV:** says the full slope is "consistent".

**Problem.** A reader cannot tell whether the OV5640 in this pipeline behaves as global-reset, with a slope of t_row/2 under continuous light, or as rolling, with slope t_row.

The "2.5–5.0 ms dominant term" is also not a measured timing error. It is y·t_row (or y·t_row/2) evaluated at the marker rows in an *older software-path* recording, and the host *corrects* it. Calling a deterministic, corrected offset "the dominant term" of an error budget is misleading. The residual after correction is the slope ambiguity: up to half the stated value, if the slope is truly unknown between ½ and 1.

The firmware also sets the FREX exposure register explicitly (`frex_sync_tuned_exposure_lines`, capped at `FREX_MAX_EXPOSURE_LINES`). The statement "exposure, whose length was not logged" is therefore recoverable from the configuration, and it determines the slope.

**What the authors must do.**

- Pick one model and use it in the title, abstract and body.
- Report the configured FREX exposure for the tracking runs.
- State the *residual* row-time uncertainty after correction, not the raw offset.
- Retitle: drop "Rolling-Shutter" if global-reset is the operating mode.

### M7. The statistics behind the headline numbers are thin and pooled in a way a referee will challenge

**Where:** Abstract; Table 2; §III.

**Problems.**

- **One record, highly correlated.** "SD 0.67 µs, max 1.7 µs" comes from one 60-s record, n = 180, which is three followers pooled. All three followers are differenced against the same reference, which the authors' own three-cornered hat shows is correlated (pairwise ρ 0.34–0.59; reference SD 0.36–0.46 µs). The effective sample size is well below 180. The pulses are also serially dependent, as the paper says.
- **Plain SD with no interval.** Ratios of SDs from one versus two records are given without any interval.
- **Inconsistent max ranges.** Table 1 and the Discussion say "max 1.7–1.9 µs". Table 2 and the Repeatability paragraph give 1.56–1.94 µs (H1 = 1.56). The abstract says "1.6–1.9".
- **Incomplete campaign.** Nine of fifteen planned records were completed, and the source order was only partially counterbalanced (`timesync_report.md` line 126). The paper mentions the 9/15 figure only in §V.
- **Quantization understated.** The quantization note ("1-µs MCPWM tick contributes 0.29 µs SD") counts one quantizer. The *difference* of two independently phased 1-µs quantizers (follower and reference) is √(2/12) = 0.41 µs. That is (0.41/0.672)² ≈ 37 % of the live-FTM variance, which strengthens the authors' explanation of the gap to [23] but is reported wrongly. It also means the 1-MHz output timer, a design choice, is a leading error term. That should be said plainly.

**What the authors must do.**

- Report the live-FTM figure as the four-record range: SD 0.60–0.67 µs, max 1.56–1.94 µs. That is already in Table 2.
- Make the max range consistent everywhere.
- Give a block-bootstrap or per-follower interval for the TSF/FTM SD ratio.
- Correct the quantization figure.
- Move "9 of 15 planned records" into §III, next to the method.

### M8. Scope: two to three letters stapled together, at the expense of auditability

**Where:** Whole paper.

**Problem.** The 4 pages carry:

- a five-source clock comparison;
- a timer-backend study;
- a fault catalogue;
- a capture-path A/B;
- a row-readout analysis;
- a 3-D static and dynamic arm test;
- a latency note;
- a long-run stability run.

Every one of them is an n = 1 or n = 2 experiment, protected by a dense parenthetical hedge ("one 60-s record; 1.6–1.9 µs over four"; "capture-delay consistency in each node's own clock estimate, blind to clock error"). The hedges are honest, but the result is a letter whose abstract a desk editor cannot parse. Its "single finding" is unclear.

**What the authors must do.** Decide the one finding. My suggestion: *"On commodity ESP32-S3 camera nodes, FTM-disciplined hardware-timed FREX triggering gives externally measured cross-camera frame-start skew of X µs."* M1 supplies X.

Then move the backend study, the fault catalogue, the latency note and the 40-min AP-TSF run to the dataset README, and keep Table 2 compact. That frees about half a column for the M1 measurement, the M4 sensitivity statement and the missing related work.

---

## Minor concerns

1. **The "No software latency" claim (§II-C) is overstated.** "Arms a hardware timer, so that no software latency sits between deadline and output": the GPTimer alarm ISR (`hw_alarm`) still starts the I²C transfer, and the counters show `fire_us = 2..68 µs` after the deadline. Reword it as "only interrupt latency (2–68 µs observed), fixed transfer time".
2. **Late writes are rejected, not delayed.** "Of 20,995–21,011 timer-started writes per node, 11–26 were late": in the code (`hw_trigger_owned`), a late slot is *not written at all* (`s_hw_st.late++; return false`). Say "skipped", and state how a skipped slot shows up in "full slots".
3. **Selective reporting of the 40-min HW run.** The text gives "0 late frames in 84,315". The same stats file has full-slot yield 83 % (91 % of logged), 12 sync-lost checks (11 on node 2), and a maximum sync age of 6.8 s. Report the yield and the sync losses, or drop the sentence. The run is timed by AP TSF, so it says nothing about FTM.
4. **Delay-removed spread definition.** The per-camera median is taken over the same run and then subtracted. That is fine, but say it is in-sample, and that across sessions the fixed delays differ: SW 1815–1837 µs vs HW 1178–1187 µs vs wrap-run 1600–1629 µs. Any deployment needs per-session delay calibration, which is itself unmeasured externally.
5. **Fig. 2 drops zeros.** Six live-FTM and 14 holdover offsets are exactly zero and cannot appear on the log axis. Use a symlog axis or a linear inset for the two FTM boxes.
6. **Record L is "provisional", yet it carries the budget.** Either clean it (re-analyse with a glitch filter declared a priori) or do not use it as the clock term (see M1).
7. **The Table 1 observables are incomparable.** That is admitted, but then the table invites ranking. The [23] figure is "jitter, project claim" and this work's is "max". Add this work's SD so the like-for-like column exists.
8. **Unarchived builds.** H1–H3, the backend build and the capture build 68cee260 have SHA prefixes only. The dataset README says "Complete buildable firmware source is not part of this dataset". The capture-layer claims depend on firmware behaviour (`hw_trigger_owned`, `vsync_stamp.c`) that a reader cannot inspect. Archive at least `camera_frex_sync.c`, `vsync_stamp.c` and `live_track.c` for 68cee260, as was done for `strobe_gpio.c`.
9. **Calibrator geometry is inconsistent across the two rigs.**
   - **Tracking session.** `tracking/rigid_bodies.json` gives the L-calibrator as 150/200/250 mm; `analyze_tracking.py` asserts this, and it set the scale for the 6 Oct tracking session.
   - **Arm rig.** `arm-reference/rigid_bodies.json` gives the same physical calibrator as 149.5/196.5/246.9 mm, and the arm session's static distances are 149.45/196.75/247.23 mm.
   - **Paper text.** §IV quotes the 6 Oct L-wand self-check (150.10/200.34/249.44 for 150/200/250) in the robot-arm paragraph, implying the same rig.
   - **Mismatch.** A 3.5 mm (1.75 %) discrepancy on the 200-mm leg is larger than every error the paper reports. State which geometry is physical, and keep the two sessions separate.
10. **Inconsistent terminology.**
    - **Clock references.** "Reference", "responder", "hub" (in code) and "shared clock" are all used.
    - **Spread.** "Spread" vs "delay-removed spread" vs "jitter" (in the macros and scripts, e.g. `jitter_fixed_removed_us`).
    - **Frame-start terms.** "Frame-start" vs "VSYNC" vs "capture timestamp".
    - **Fix.** Define each once and use it consistently. "Delay-removed spread" is a range of 4 values with 1-µs quantization: E[range] of 4 independent U(−½, ½) quantizers is about 0.6 µs, so roughly a quarter of the 2.1 µs median is quantization. Say so.
11. **Discussion: "latency … at least 32 ms … lower bounds".** This is off-topic for a sync letter and unsupported by a method description in the text. Cut it, or give one sentence on how the lower bound arises (an unknown one-way offset ≥ 0).
12. **[23] is a GitHub repository and [21] is a 2026 conference paper.** Both are acceptable, but [23] is the closest prior art and is cited as "project claim". Cite the specific commit/tag the comparison refers to.
13. **"Channel skew was not calibrated" (§III).** Saleae inter-channel skew is ns-scale and immaterial at 0.6 µs. Say so with the vendor figure, or measure it once by feeding one GPIO to all four channels.
14. **Figure 1** shows the GPIO campaign topology (node 2 responder) while the capture layer used node 0. Either draw both, or put the responder in the caption only, as now, but also in §IV.

---

## Reproduction log

All commands were run read-only on a scratch copy: `cp …/ftm-camera-timesync-dataset/paper/make_figures.py $TMPDIR/r9/ && ~/.local/paperenv/.venv/bin/python make_figures.py`. Every internal assert passed.

| # | Number in paper | Source | Check | Result |
|---|---|---|---|---|
| 1 | All `numbers.tex` macros, Table 2 (`table_records.tex`), Table 3 (`table_capture.tex`) | `make_figures.py` | `diff` of regenerated vs committed files | **Identical** (`NUMBERS_IDENTICAL`, `TABLES_IDENTICAL`) |
| 2 | Live FTM SD 0.67, p95 1.31, max 1.69 µs, n = 180 | `offsets.csv` C1 | script stdout | sd 0.672, p95 1.313, max 1.688 ✔ |
| 3 | AP TSF n = 358; 32×/30×/108× | `offsets.csv` C1 + C2 | 21.301/0.672, 39.312/1.313, 182.188/1.688 | 31.7, 29.9, 107.9 ✔ (but see M2) |
| 4 | Holdover "comparable", 1.937 | `offsets.csv` | sd 0.702, max 1.937, n = 357 | ✔ (supports M3) |
| 5 | NTP-style 55.5 ms max | `offsets.csv` | 55503.062 µs | ✔ |
| 6 | Four-record SD 0.60–0.67, max 1.56–1.94 | Table 2 | per-record rows | ✔; inconsistent with "1.7–1.9" in Table 1/§V (M7) |
| 7 | Record L SD 0.89, max 2.75 | `offsets.csv` | 0.886, 2.750 | ✔ |
| 8 | Backend 25.7/1.08/0.52 µs; 50×/24×/25× | `offsets.csv` run 20260908-170156 | script | ✔ |
| 9 | Reference SD 0.36–0.46 (three-cornered hat) | script `tch()` | asserts | ✔ |
| 10 | Quantization 0.29 µs | text | 1/√12 = 0.289; differential √(2/12) = 0.408 | arithmetic ✔, model wrong (M7) |
| 11 | SW/HW delay 1815–1837 / 1178–1187; spread 48/243 vs 9/12; delay-removed 41/236 vs 2.1/4.1; p99 5.4; yield 99.9/99.6 | `tracking/ab/*.mcap` | re-ran `tracking_ab.analyse()` on both MCAPs | sw spread 48/243, jit 40.71/236; hw spread 9/12, jit 2.14/4.14/5.43; yields 0.9987/0.9958 ✔ |
| 12 | Lag 101–489, node means 178–211; writes 20,995–21,011; late 11–26 | `tracking-hw.json` node counters | read | ✔ |
| 13 | 40-min HW run: 0 late in 84,315 | `wrap-40min-hw.jsonl.stats.json` | read | ✔; same file: yield 0.833, 12 sync-lost, max age 6.8 s, **unreported** (minor 3) |
| 14 | Row offset 2.5–5.0 ms; cross-camera 234–468 µs | `tracking/stats.json` (older SW-path, 296 s) | macros | ✔ (but derived quantity; M6) |
| 15 | Arm: 12 poses, 18 held-out, 1.5 mm median, max 2.7 mm, "repeatability 1.2 mm" | `arm-reference.json` | err_median 1.521, max 2.698; `repeat_ir_dist_median_mm` 1.236 | numbers ✔; **"arm's repeatability" mislabelled**, since it is tracker-measured; Dobot spec 0.2 mm (M4b) |
| 16 | Dynamic 0.5 mm median, p95 1.5, vmax 570 | `dynamic.json` + `seg-speed*.json` | recomputed with the same filters | 0.45/1.47 (slope 1.0) ✔; 102 slots excluded, max 187 mm unreported (M4d) |
| 17 | Shear 0.14/0.12/0.09 mm | `paired.json` | mean of speed100/yaw and speed50/yaw only | ✔ arithmetic; selection of 2 of 9 sweeps, other sweeps non-monotonic (M4c) |
| 18 | L-wand 150.10/200.34/249.44 | `tracking/stats.json` rec 1791266988742 | read | ✔; geometry conflict with arm rig 149.5/196.5/246.9 (minor 9) |
| 19 | Abstract length | `pdftotext` | `wc -w` | 224 words ✔ (150–250) |
| 20 | Page count / fonts | `pdfinfo`, `pdffonts` | 4 pages; no Type 3 fonts | ✔ |
| 21 | All 24 reference DOIs | `refs.bib` | Crossref `/works/<doi>` | 24/24 resolve, titles match ✔ |
| 22 | "Only the time mapping changes" between sources | archived `strobe_gpio.c` (3939b066) | read lines 55–78, 264–282 | **Not true for TSF**: single unfiltered API read vs best-of-8 span-gated MAC read (M2) |
| 23 | FREX mode 0x3B07 = 0x01, MCPWM capture "80 MHz", GPTimer 1 MHz | `camera_frex_sync.c`, `vsync_stamp.c` | read | ✔ (capture-timer resolution is read at runtime and only checked ≥ 1 MHz; 80 MHz is the default clock, not asserted) |

---

## Missing references (Crossref-verified DOIs)

Wi-Fi time-sync literature that the letter's framing (TSF vs hardware timestamps, 802.1AS over 802.11) should engage with:

- R. Exel, "Clock synchronization in IEEE 802.11 wireless LANs using physical layer timestamps," *Proc. ISPCS*, 2012, pp. 1–6. doi:10.1109/ISPCS.2012.6336622. PHY-level timestamping on WLAN; the direct precedent for "timestamp below the stack".
- A. Mahmood, R. Exel, T. Sauter, "Delay and jitter characterization for software-based clock synchronization over WLAN using PTP," *IEEE Trans. Ind. Informat.*, vol. 10, no. 2, pp. 1198–1206, 2014. doi:10.1109/TII.2014.2304413.
- A. Mahmood, R. Exel, T. Sauter, "Impact of hard- and software timestamping on clock synchronization performance over IEEE 802.11," *Proc. WFCS*, 2014, pp. 1–8. doi:10.1109/WFCS.2014.6837584. This is exactly the HW-vs-SW stamp comparison of M2/M5.
- A. Mahmood, R. Exel, T. Bigler, "On clock synchronization over wireless LAN using timing advertisement mechanism and TSF timers," *Proc. ISPCS*, 2014, pp. 42–46. doi:10.1109/ISPCS.2014.6948529. A properly engineered TSF baseline; relevant to M2.
- J. Haxhibeqiri et al., "Enabling TSN over IEEE 802.11: Low-overhead time synchronization for Wi-Fi clients," *Proc. ICIT*, 2021, pp. 1068–1073. doi:10.1109/ICIT46573.2021.9453686.
- M.-T. Thi et al., "IEEE 802.1 TSN time synchronization over Wi-Fi and 5G mobile networks," *Proc. VTC2022-Fall*, 2022, pp. 1–7. doi:10.1109/VTC2022-Fall57202.2022.10012852. An experimental 802.1AS-over-Wi-Fi result; the paper cites the standard [19] but no measurement of it.
- M. Schappacher et al., "Practical IEEE 802.1AS-based TSN time synchronization over Wi-Fi for bare-metal devices," *Proc. ANTS*, 2024, pp. 1–6. doi:10.1109/ANTS63515.2024.10898348. An embedded and bare-metal setting close to the ESP32 one.

Camera and sensor synchronization in the Sensors venues, which the introduction's "phone cameras" sentence should cite:

- A. Akhmetyanov, A. Kornilova, M. Faizullin, D. Pozo, G. Ferrer, "Sub-millisecond video synchronization of multiple Android smartphones," *Proc. IEEE Sensors*, 2021, pp. 1–4. doi:10.1109/SENSORS47087.2021.9639782.
- M. Faizullin, A. Kornilova, A. Akhmetyanov, G. Ferrer, "Twist-n-Sync: Software clock synchronization with microseconds accuracy using MEMS-gyroscopes," *Sensors*, vol. 21, no. 1, 68, 2021. doi:10.3390/s21010068.

Shutter model (M6):

- E. Laroche, S. Kagami, "Dynamical models for position measurement with global shutter and rolling shutter cameras," *Proc. IEEE/RSJ IROS*, 2009, pp. 5204–5209. doi:10.1109/IROS.2009.5354454.

One non-DOI pointer for M2, as evidence for the authors rather than as a citation: ESP-IDF issue #7244, "esp_wifi_get_tsf_time takes between 0 and 120 us to return".

---

## Confidential comments to the editor

- The data and scripts are exemplary: every printed number regenerates bit-identically from the public dataset. That is rare and should be credited.
- The problems are not with honesty. They are with inference. The headline compares a carefully read FTM clock to a carelessly read TSF clock. The system-level claim is assembled from measurements on different builds, and the robot-arm test is three orders of magnitude too coarse to see the effects claimed.
- One additional logic-analyzer capture on the capture build would make this a clean, publishable letter. I would be glad to see it again.

---

## Fixable within 4 pages

| Concern | Rewording only | New analysis of existing data | New experiment (no new hardware) |
|---|---|---|---|
| M1 composed "bound" | ✔ (fallback: drop "bounded", state not measured) | — | ✔ **preferred**: LA capture of `strobe_gpio_fire()`/VSYNC on 68cee260 |
| M2 TSF read path | ✔ (fallback: recast as "ESP-IDF TSF API"; drop ratios from abstract) | — | ✔ preferred: span-gated TSF read, 1–2 × 60-s records |
| M3 live vs holdover | ✔ | — | optional: ≥10-min holdover record |
| M4a arm insensitivity | ✔ (state minimum detectable skew ≈ 1 ms) | ✔ (sensitivity calc) | — |
| M4b "repeatability 1.2 mm" | ✔ | — | — |
| M4c full-slope claim | ✔ (drop) | ✔ (per-sweep bootstrap CIs) | — |
| M4d exclusions/max | ✔ | ✔ | — |
| M5 two-factor A/B | ✔ (reword claim) | ✔ (cite QVGA A/B) | optional: hwstamp-only arm, 600 s |
| M6 shutter model/title | ✔ | ✔ (read FREX exposure from config; residual uncertainty) | — |
| M7 statistics | ✔ (consistent ranges, 9/15 in §III) | ✔ (block bootstrap, quantization fix) | — |
| M8 scope | ✔ (cut backend, fault list, latency, 40-min run to README) | — | — |
| Minor 1–2, 4, 7, 10–14 | ✔ | — | — |
| Minor 3 (40-min yield) | ✔ | — | — |
| Minor 5 (Fig. 2 zeros) | — | ✔ (replot) | — |
| Minor 6 (record L) | ✔ | ✔ (a-priori glitch filter) | — |
| Minor 8 (archive sources) | ✔ (dataset change) | — | — |
| Minor 9 (calibrator geometry) | ✔ | ✔ | — |

Space: cutting M8 material (backend paragraph, fault list, latency, 40-min run) frees about 0.4 column. That is enough for the M1 result (one sentence plus one Table 3 row), the M4 sensitivity statement and 4–6 added references.

---

## Items that could plausibly cause desk rejection at IEEE Sensors Letters

1. **Scope and EDICS fit.** The contribution is a network time-synchronization characterization plus capture-path firmware engineering. The *sensor* contribution (the OV5640 node as a measurement device) is secondary. A desk editor may route it to *IEEE Sensors Journal*, or to a TII/ISPCS-type venue. Mitigation: lead the abstract with the sensing outcome (synchronized multi-camera frame-start timing on a low-cost IR tracker), not the clock layer.
2. **"Two papers stapled together" (M8).** Letters must report one concise finding. The current abstract reports a clock-layer number, a capture-layer number, a row-readout number and a robot-arm number, each with its own caveat.
3. **Abstract readability.** It is within 150–250 words (224 ✔), and abbreviations are defined (FTM, SD) ✔. However, it contains claims a desk editor cannot parse without the body: "blind to clock error", "bounded by it plus the externally measured clock term, from a different firmware build", "delay-removed". This reads like a rebuttal, not an abstract. The terms "VSYNC", "FREX" and "I²C" are avoided in the abstract ✔.
4. **Title/abstract/body contradiction on the shutter model (M6).** "Rolling-Shutter" in the title vs "global-reset" in the abstract is visible at desk review.
5. **The 4-page limit** is met (4 pages incl. references ✔; no Type 3 fonts ✔). There is no headroom, so any requested addition must be paid for by cuts (see above).
6. **Prior art proximity.** [23] (Fine Time Sync) already disciplines ESP32-S3 timers from FTM on the same chip with the same method, and the paper says "FTM synchronization on the ESP32 is therefore not new here". An editor may judge the remaining novelty (external characterization plus application) insufficient for a Letter unless the capture-build skew (M1) is shown.

---

## Issues previously raised and still open

*(Added after the independent review above; earlier reports in `paper/review/` were read only for this section.)*

Compiled after reading `REVIEW_journal_r8.md`, `REVIEW_referee.md` and `REVIEW_adversarial.md`.

- **Baselines are not equal-effort (adversarial M4; r8 M4).**
  - **What changed.** The NTP row is now labelled "naive", and the ratios now lead with SD and p95.
  - **What remains open.** The underlying fairness issue is still there.
  - **What this report adds.** A *concrete* asymmetry that earlier reviews did not identify: the TSF read path is unfiltered (single `esp_wifi_get_tsf_time()` call) against the best-of-8, ≤10 µs-gated MAC read (M2).
- **Shutter model (r8 M3).**
  - **What was addressed.** The global-reset physics and the ½–1 slope range are now described.
  - **What remains open.** The title still says "Rolling-Shutter", and the new arm paragraph concludes "consistent with the full slope", which contradicts the stated physics.
  - **Exposure length.** The FREX exposure length is still not given (r8 minor 4). It is configured in firmware, so "not logged" is not a reason (M6).
- **Capture-build sources not archived (r8 minor 12; adversarial F4).** Still open (minor 8).
- **One record per arm, no randomized replication (adversarial M3; referee 2; r8 minor 5).** Still open. The text now discloses it, but no replication was added (M5, M7).
- **Quantization model (adversarial M2).** "Up to" was changed to "under a uniform-phase model". The figure is still a single-quantizer 0.29 µs, not the differential 0.41 µs (M7).
- **Fig. 2 zeros (adversarial minor 4).** Now disclosed in the caption, but still not displayed (minor 5).
- **Record L as the only camera-running clock evidence (r8 minor 9).** Still open, and it has become *more* load-bearing, because it now carries the cross-camera "bound" (M1, minor 6).
- **Holdover model age (referee).** Still not reported. It bears directly on M3.
- **Power cost and responder scalability (r8 minors 10–11).** Now listed as "untested" in §V. That is acceptable for a letter.
- **Newly introduced in rev9 and not covered by earlier reviews:**
  - the robot-arm "repeatability" mislabel (M4b);
  - the arm's insensitivity to µs-scale timing (M4a);
  - the two-sweep selection behind the shear numbers (M4c);
  - the calibrator geometry conflict between rigs (minor 9).
