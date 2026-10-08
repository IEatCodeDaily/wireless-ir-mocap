# Review — IEEE Sensors Letters, Regular Letter (EDICS APPL)

**Manuscript:** "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Tracking: From Node Clocks to Rolling-Shutter Capture" (Wardana, Budi)
**Reviewer:** 2
**Material examined:** `paper/main.pdf` (4 pp.), `main.tex`, `figures/numbers.tex`, `make_figures.py`; public dataset `ftm-camera-timesync-dataset` (commit 3985159); firmware sources `firmware/ftm_clocksync/main/` (plus `sync_capture.c`, `strobe_clock.h`, `patches/`, and `git show aa63951:` for the capture-timing commit). All reruns were read-only, on scratch copies in `$TMPDIR/r8`.

---

## Summary of the submission

The letter reports a four-node ESP32-S3/OV5640 infrared-marker tracker whose node clocks are aligned by an affine fit to IEEE 802.11 FTM timestamps. It has two parts. (1) **Clock layer.** A logic analyzer records a 1-Hz GPIO pulse from every node, with cameras idle. Five clock sources share one MCPWM output path. Live FTM has the largest observed offset (1.69 µs over one 60-s record; 1.56–1.94 µs over four records), against 182 µs for AP TSF and 55.5 ms for an unfiltered NTP-style exchange. Swapping the edge generator changes the SD about 50×. (2) **Capture layer.** In tracking, each camera is FREX-triggered at common slots. A GPTimer-started I²C trigger plus an MCPWM-latched VSYNC stamp cuts the cross-camera timestamp spread from 48/243 µs to 9/12 µs (median/p95, 600 s each, same session). A 40-min run is said to cross 8 FTM wraps with no step. The authors argue that rolling-shutter row time (ms) now dominates. Data and analysis scripts are public, and every printed number is generated from them.

## Recommendation: **Major revision** (close to reject-and-resubmit)

The clock-layer measurement is careful, honestly bounded and fully reproducible. As an external characterisation of ESP32 FTM time transfer it could support a letter. The capture layer, which is the part that makes this a *sensor* letter and not an embedded-timing note, has three problems. (a) The 40-min "wrap" runs, quoted in the abstract, Table 3 and the conclusion as evidence for the FTM clock, were made in a firmware mode (`mode udp … sync` → `sync_capture.c`) that schedules the trigger and stamps the frame from the **AP TSF**, not from the FTM model (Major 1). (b) Every capture-layer timing metric is computed in each node's *own* model of the shared clock. A clock-model error moves the trigger and the stamp together and cancels, so these metrics cannot observe clock error or wrap faults. That makes the comparison "within a few microseconds of the clock error" circular (Major 2). (c) The per-row rolling-shutter model ($y\,t_\text{row}$), which the letter calls the dominant timing term, does not match the FREX global-reset mode the firmware actually configures (Major 3). Points (a) and (b) need reanalysis and rewording. A new experiment is needed only if the authors want to keep a wrap-robustness claim. The letter also carries two papers' worth of results in four pages (Major 6).

---

## Major concerns

### M1. The 40-min "wrap" runs were not timed by FTM. They ran on the AP TSF.

**Where:** Abstract ("A 40-min hardware-path run crossed 8 timestamp wraps with no step in capture delay and no late frame"); §IV "Long run"; Table 3 right half; §VI Conclusion ("the same clock held through 8 timestamp wraps in 40 min").

**Evidence.** The logger `wrap-run/wrap_run.py` starts capture with `mode udp 10 qvga sync --nomesh`. That path is `mode_ctrl.c:179–183` → `sync_capture_start_udp()` → the loop in `sync_capture.c`. In that loop the shared clock is:

```c
// sync_capture.c:233-242 (identical at aa63951, the hwstamp/hwtrig commit, and at HEAD)
static bool sample_shared_clock(int64_t *shared_us, int64_t *local_us) {
    int64_t tsf = esp_wifi_get_tsf_time(WIFI_IF_STA);   // AP beacon TSF
    ...
```

`next_shared_us` (the slot), `next_local_us` (the trigger deadline passed to `frex_sync_trigger_at`) and the frame stamp `cap_us = cap_shared_now - (cap_local_now - cap_us)` (line 537) all derive from `sample_shared_clock`. The source comments say so: "tick_us is the shared hotspot TSF cadence instant". `clock_model_get()` is not called anywhere in that loop (`grep -n clock_model_get sync_capture.c` → no match). FTM only appears in the separately polled health flags. The tracking path (`live_track.c`, used for the 600-s A/B) *does* use the FTM model (`tracking_clock_model()`, `strobe_capture_timer_to_hub_us`).

The data agree. In the HW 40-min run, node 2 reported sync loss 11 times, with sync age up to 6.8 s (`wrap-40min-hw.jsonl`: `(2,'NODE',False)` × 11; max `sync_age_ms` 6779). Its delay still "stayed at 1599–1602 µs per 5-min bin". That is what you would expect if FTM is not in the timing path. The letter presents it as robustness of the FTM clock.

This also probably answers the letter's open question ("The QVGA spread fell less, to 35/69 µs; we have not identified why"). The trigger and the stamp use two *different* TSF reads, so TSF read noise does not cancel. The campaign's own AP-TSF records give per-follower SD 13.8–28.7 µs (recomputed from `offsets.csv`). Simulating four nodes with that noise gives an expected median range of ≈28 µs, against the observed 30 µs delay-removed QVGA jitter. This is a consistency check, not a proof.

**Required:** Remove the 40-min runs as evidence for FTM wrap handling: abstract, §IV "Long run", Table 3 caption and columns, conclusion. If they stay, label them as AP-TSF-timed FREX capture and move them out of the FTM argument. A wrap-robustness claim for the FTM path needs a long *tracking-mode* run (`live_track.c`) observed by something independent of the node models (M2). The letter should also state the capture firmware's clock source for every capture-layer dataset.

### M2. The capture-layer timing metrics cannot see clock error, so "within a few µs of the clock error" is circular.

**Where:** Abstract ("…to 9 µs (12 µs), within a few microseconds of the clock error"); §IV "Hardware path"; §VI.

**Argument, checked against the code.** In tracking, node *i* arms its trigger at local $\ell^*=(T-b_i)/a_i$ (`wait_next_slot` → `strobe_hub_to_timer_us`). It stamps VSYNC at local $\ell^*+d_i$ and maps that stamp back with **the same** model (`strobe_capture_timer_to_hub_us`). The reported capture time is therefore $T + a_i d_i$, *independent of the model's offset error* $e_i$. Clock error, a stepped model or a mis-extended wrap shifts both the trigger and its stamp and drops out of `capture_us − kP`. The spread and "jitter" in Table 3 therefore measure only per-node trigger-to-VSYNC latency variation, not cross-camera simultaneity. Removing each camera's median ("delay removed") also removes any constant inter-node clock bias. The clock layer shows such a bias directly: per-follower means of −0.52 to +0.30 µs.

The same logic means "no step in capture delay" across wraps is not a test of wrap handling. `wrap_run.py`'s docstring is wrong when it says "a wrap-handling fault … shows up as a step in spread". It does not, because each node's tick and capture move together. The only independent timebase in these logs is host arrival time. I checked it per 1-min bin as min(host − capture) relative to node 0 (command below). Its resolution is milliseconds: ranges of −18 to +10 ms in the SW run and −7.7 to +2.1 ms in the HW run. That cannot bound µs-scale or even sub-10-ms errors.

```
python - <<EOF  # per-node 1-min min(host_t*1e6 - cap) relative to node 0
wrap-40min.jsonl     node1 -18.2..2.1  node2 -4.2..10.5  node3 -46.8..4.5 ms
wrap-40min-hw.jsonl  node1 -7.7..-0.5  node2 -6.4..2.0   node3 -6.8..2.1 ms
EOF
```

**Required:** State plainly that the capture-layer numbers measure *capture-path latency consistency in each node's own clock estimate*, not alignment. Drop "within a few microseconds of the clock error", or support it with an external observation on the capture firmware. The cheapest option uses existing hardware: `hw_trigger_owned()` already calls `strobe_gpio_fire()` after each request lands, so a logic-analyzer capture of that GPIO and/or the VSYNC pins on all four nodes during tracking would give a model-independent cross-camera trigger/VSYNC skew. Without it, the clock layer (build 507f8d74, cameras off) and the capture layer (build 68cee260) are joined only by assertion. No GPIO measurement exists on the capture build.

### M3. The per-row timing model does not match the FREX global-reset mode the firmware uses.

**Where:** §II-C, §IV "Rolling-shutter magnitude", §V ("only a global-shutter sensor removes it"), abstract last sentence.

**Evidence.** `camera_frex_sync.c` sets FREX mode `0x3B07 = 0x01`. Its own comment calls this the "pseudo-global-shutter behaviour": a global reset of all rows at the request, then a sequential rolling readout. The bench note in the same file reports 16× less smear on a fan. Under a global reset, row *y* integrates from the common reset to its own readout. Its effective (mid-exposure) instant therefore moves by about **½ t_row per row**, and lower rows integrate longer, so marker brightness falls off from bottom to top. Under a true rolling shutter it would move by **t_row per row**. The letter, `analyze_tracking.py` (`rowt = y*rp_ns`) and the host estimator (`capture_us + y*row_period`) all use the rolling-shutter slope. The 5.0-ms median row offset, the 468-µs cross-camera row-time difference, and the "14×"/"197×" ratios are therefore likely about 2× too large, and the correction the system applies is mis-scaled. The term may still dominate, but its size is wrong as stated.

The letter also never tells the reader that FREX is a global-reset mode. "Rolling-shutter" and "FREX-triggered" sit side by side without explanation.

**Required:** Describe what FREX mode 0x01 does (global reset, rolling readout). Derive the effective per-row instant for that mode, including the exposure length, which the letter never gives. Recompute the row-time magnitude with it, or justify $y\,t_\text{row}$. "Only a global-shutter sensor removes it" needs the same correction. A short IR strobe fired at the global reset would also remove it, and the hardware trigger path already makes that feasible.

### M4. Headline ratios use extremes and one-record samples.

**Where:** Abstract ("1.7 µs, against 182 µs … and 55.5 ms"; "changed jitter fiftyfold"); §III ("108× below AP TSF", "over four orders"); §VI ("108× below beacon timing").

**Evidence (rerun of `make_figures.py`, figures/stats.json):**

| Ratio | max | SD | p95 |
|---|---|---|---|
| AP TSF / Live FTM (campaign) | **107.9** | 31.7 | 29.9 |

Live FTM on the common firmware is **one** 60-s record (C1; 180 pairs, serially dependent). AP TSF has two. The 108× comes from the ratio of two sample maxima with unequal n. The robust ratios are about 30×. The 50× backend figure (25.7/0.516 µs SD) is the ratio of an outlier-driven SD (esp_timer path: IQR 16.0 µs, MAD-SD 11.8 µs, max 110 µs) to the GPTimer SD. With robust spread the ratio is about 23×. The *other* software path (FreeRTOS task, SD 1.08 µs) is only 2× worse than hardware. So "the choice of software or hardware edge generator changed jitter fiftyfold" generalises one software path to all of them.

**Required:** Lead with SD/p95 ratios (≈30×) and give the maximum ratio as secondary. Say "one esp_timer-callback path", not "software". Give the n for every ratio. Report the backend comparison with a robust spread (IQR or MAD) as well as SD.

### M5. Novelty relative to Fine Time Sync and to IEEE 802.1AS-2020.

**Where:** §I, Table 1.

The clock-layer method (FTM t1–t4, affine regression, timer-disciplined output on ESP32-S3) is that of [20]. The letter says so. The remaining clock-layer novelty is the external, five-source characterisation. That is useful, but two gaps weaken it. (i) The letter does not cite **IEEE 802.1AS-2020**, which standardises gPTP time transfer over 802.11 using FTM timestamps, or the Cavalcanti et al. overview of FTM-based time distribution over Wi-Fi. Without them a reader cannot place "FTM-to-PTP in simulation [17]" against the standard. (ii) Table 1 lists [20]'s "<100 ns jitter" claim beside this letter's 0.6–0.7 µs SD on the same SoC family. That is roughly 6× worse, and the letter never discusses why. The 1-µs MCPWM tick (0.29 µs quantisation SD), reference-node jitter (three-cornered hat 0.36–0.46 µs) and a different observable are all candidate explanations, and the authors have the numbers. On the camera side, prior wireless camera synchronisation work is missing: Ansari et al. (ICCP 2019, sub-ms software sync of phone cameras over Wi-Fi), Šmíd & Matas (rolling-shutter sync), and Faizullin et al. (Sensors 2021; IEEE Sensors J. 2022, sub-ms smartphone camera sync, which is in-venue).

**Required:** Add these references (DOIs below). Add one sentence each on what 802.1AS-over-FTM implies and why the measured SD is above [20]'s claim.

### M6. Scope: two papers in four pages, and the sensor contribution rests on the weakest evidence.

The clock layer is a complete embedded-timing study. The capture layer adds a timer-trigger/latched-stamp A/B, a 40-min run (M1), a rolling-shutter magnitude from a *different, earlier, software-path* recording (§IV uses `tracking/stats.json`, 296 s, software path), static 2-D/3-D precision and wand self-consistency from yet other earlier recordings (2 solved cameras), and a latency budget from another session, placed in the Discussion. The density costs precision. Many sentences carry three or four macro values from different sessions. A desk editor reading the abstract sees 12 numbers from at least five datasets.

**Required:** Pick one finding. The defensible letter is: *FTM-disciplined hardware triggering and hardware frame stamping on a commodity camera node, with external cross-camera skew measured on the capture firmware.* Cut the 3-D/wand paragraph and the latency paragraph, or reduce each to one sentence, and spend the space on M2/M3.

### M7. Latency claims: one favourable session reported, and the cause is misattributed.

**Where:** §V "Latency"; §VI ("end-to-end latency (32 ms median) is set by sensor frame completion, not the radio").

**Evidence:** `tracking/latency/latency.stats.json`, the dedicated 35-fps latency run on the same day and firmware family, gives capture-to-last-camera **median 41.7 ms, p95 415.7 ms**. The paper quotes only the A/B session (32/49 ms). The same file shows the node hand-off following the **slot period**, not a sensor constant: frame_ready median 27.9 ms at 35 fps, 49.1 ms at 20 fps, 65.5 ms at 10 fps. `tracking/lowlat/` shows the firmware can hand over at ≈26 ms at 20 and 30 fps (`cam lowlat on`). The node term is therefore set by the loop's pipelining (grab at the next slot) at least as much as by sensor readout. "Not the radio" also conflicts with a p95 of 416 ms in the other session.

**Required:** Report every latency session, or the pooled distribution, and say the totals are lower bounds (an unknown one-way offset ≥ 0). Attribute the hand-off delay correctly. If space is short, drop the paragraph (see M6).

---

## Minor concerns

1. **Responder identity.** Fig. 1 and §III have node 2 as the FTM responder. In both 40-min logs the health records show **node 0** as `RESPONDER` (442/445 polls) and node 2 as an initiator. That is consistent with "11 from node 2 during transient FTM gaps". State the responder for each dataset and fix Fig. 1's claim that it represents the system.
2. **"Jitter" means two things.** In the abstract and §III it is a GPIO-offset SD. In §IV it is the per-slot range after removing each camera's median. Use "SD" for the first and "delay-removed spread" for the second. Also, the hardware "spread" median (9 µs) is almost entirely the fixed per-camera delay difference (per-camera medians 1177.6–1187.0 µs, a 9.4-µs range). Say so; the 9 µs is not jitter.
3. **Wrap counts are arithmetic.** `analyze_wrap.py` computes `ftm_wraps_crossed = int(dur_s // 281.47)`. Nothing observes a wrap event. The 32-bit MAC wrap (71.6 min) is *not* crossed by either 40-min run. `make_figures.py` asserts this, but the letter mentions the MAC wrap only in §II-B. State it.
4. **Exposure time is never given.** FREX exposure (`0x3B04/05`, in Tlines) sets the VSYNC-to-exposure relation, the row-time model (M3) and the 1.2–2.2-ms "delay". Give the value.
5. **SW/HW 40-min runs are separate runs**, and so are the tracking A/B sessions (≈10 min apart, `t0` 1791304687 vs 1791305319). Neither is order-counterbalanced and each has n=1 per arm. Call the improvement a single paired observation. It is large enough to be convincing, but it is still one pair.
6. **"Delay" row in Table 3** mixes VGA tracking (1.2–1.8 ms) with QVGA (1.6–2.2 ms) across two different clock sources (M1). Readers will compare across columns. Footnote the clock source.
7. **Abstract wording.** "With the clock model updated live, the largest observed follower-to-reference offset was 1.7 µs" rests on one record. Add "(one 60-s record; 1.6–1.9 µs over four)".
8. **§III "Repeatability".** "Three builds, two sessions" mixes pre- and post-campaign builds. Only C1 uses the archived image. Say the H records are not reproducible from released firmware, as the data statement already concedes.
9. **Camera-load row L** is the only clock-layer evidence with cameras running, and it is marked provisional because of glitches. Since the paper's thesis is clock alignment *inside* a tracker, this is the weakest point of the clock layer. Say so in §V.
10. **The power cost of disabling Wi-Fi power save** (§II-B iii) is not quantified. One number (mA) would answer the obvious question for battery nodes.
11. **Scalability.** FTM is pairwise with one responder. Give per-initiator airtime (32 frames/s) and the responder's concurrent-session limit, or state the limit as untested.
12. **Data statement.** The capture-path build `68cee2605ffadeb1` that produced Table 3 is "identified by prefix only (no image or source archived)". The firmware behaviour that M1–M3 turn on cannot be checked by readers. Archive at least the capture-path sources (`sync_capture.c`, `live_track.c`, `camera_frex_sync.c`, `vsync_stamp.c`, `strobe_clock.h`, and the two `esp32-camera-*vsync*` patches).
13. **Table 1** puts "max 1.7–1.9 µs" (this work) beside "<100 ns jitter" ([20]) and "±30 µs" ([12]) in one column, while the footnote says the rows are not a ranking. Add an "observable/statistic" column, or drop the numeric column.
14. **Typos/format.** In the data statement "34e1a3df22c26af8 8dc05893b49ecfab" needs a separator. "8 48-bit FTM wraps" should be "eight 48-bit". Superscript a in Table 3 is attached to "91" in both columns; check this is intended.

---

## Reproduction log

All commands were read-only, on scratch copies. Python: `~/.local/paperenv/.venv/bin/python`.

| # | Number (paper) | Source | Command / check | Result |
|---|---|---|---|---|
| 1 | All macros in `numbers.tex`, `table_capture.tex`, `table_records.tex` | `make_figures.py` | copied to `$TMPDIR/r8`, ran, `diff` against `paper/figures/*` | **Identical**; all internal asserts pass |
| 2 | Live FTM max 1.688 µs, n=180; NTP 55 503 µs; TSF 182.188 µs | `offsets.csv` | same run, `stats.json` | Match |
| 3 | 108× | max TSF / max FTM | 182.188/1.688 | 107.9: match. SD ratio 31.7, p95 ratio 29.9 (M4) |
| 4 | Backend SD 25.7 / 1.08 / 0.52 µs; max 110 / 5.4 / 1.5 | `offsets.csv`, run 20260908-170156 | numpy recompute | Match. esp_timer IQR 16.0, MAD-SD 11.8 µs (M4) |
| 5 | MCPWM vs GPTimer pair 0.714/0.977 SD, 2.375/2.124 max | `make_figures.py` asserts | rerun | Match |
| 6 | Tracking A/B spread 48/243 → 9/12 µs; jitter 41/236 → 2.1/4.1 (p99 5.4); yields 99.9/99.6 % | `tracking/ab/*.mcap` | re-executed `analyse()` from `tracking_ab.py` on both MCAPs | **Byte-identical** to `tracking_ab.stats.json`. p95 identical under numpy linear and nearest (243/12) |
| 7 | Per-camera delay 1815–1837 (SW), 1178–1187 (HW) µs | same | same | Match (HW per-cam 1177.6–1187.0) |
| 8 | HW per-camera stability | same | 1-min median range per camera | 0.1–1.1 µs (HW), 1.0–7.7 µs (SW). But see M2: blind to clock error |
| 9 | Lag 101–489 µs, means 178–211; 20 995–21 011 writes; 11–26 late; 0 misses/NACK | `tracking-hw.json` node_stats | read | Match |
| 10 | 40-min SW: delay 2161–2215, spread 85/228, jitter 67/208, 53/70 535 late, 0/1 239 losses | `wrap-40min.jsonl` | reran `analyze_wrap.py` on a copy, diffed JSON | **Identical**. But TSF-timed (M1) |
| 11 | 40-min HW: delay 1600–1629, spread 35/69, jitter 30/68, 0/84 315 late, 12/1 335 losses (11 node 2), age 6.8 s, wraps 8 | `wrap-40min-hw.jsonl` | same | **Identical**. Duration 2399.9 s; wraps = ⌊2399.9/281.47⌋ = 8 (arithmetic) |
| 12 | Responder = node 2 | Fig. 1, §III | health records in both 40-min logs | **Mismatch for capture runs**: node 0 is `RESPONDER` (Minor 1) |
| 13 | Clock source of 40-min runs | implied FTM | `sync_capture.c:233–242, 449–466, 537` at aa63951 and HEAD | **AP TSF** (`esp_wifi_get_tsf_time`) (M1) |
| 14 | QVGA residual "unexplained" | §IV | campaign TSF per-follower SD 13.8–28.7 µs → Monte Carlo median 4-node range | ≈28 µs vs observed 30 µs (consistent with M1; not proof) |
| 15 | Row offset 5.0 ms; cross-cam 468 µs; 14×; 197× | `tracking/stats.json` | read | Values match. The model slope is questioned (M3) |
| 16 | 3-D SD 0.27 mm | `tracking/stats.json` rec. 1791266693622 | read | Match (3 windows, cameras [0,1,2] online, 2 solved) |
| 17 | Latency 28.3 ms send; Wi-Fi 2/12/43 ms; total 32/49 ms | `tracking/ab/latency_ab.stats.json` (hw) | read | Match. Other session `tracking/latency/` 35 fps: **41.7/415.7 ms** (M7) |
| 18 | "frame completes ~one period after start" | `latency.stats.json`, `lowlat/*.stats.json` | read | frame_ready 27.9/49.1/65.5 ms at 35/20/10 fps follows the slot. lowlat 26.0–26.4 ms (M7) |
| 19 | Page count | `pdfinfo` | — | 4 pages: OK |

---

## Missing references (DOIs resolved via doi.org on 2026-10-08)

1. IEEE Std 802.1AS-2020, *Timing and Synchronization for Time-Sensitive Applications*. doi:10.1109/IEEESTD.2020.9121845
2. D. Cavalcanti, J. Perez-Ramirez, M. M. Rashid, J. Fang, M. Galeev, K. B. Stanton, "Extending Accurate Time Distribution and Timeliness Capabilities Over the Air to Enable Future Wireless Industrial Automation Systems," *Proc. IEEE*, 107(6), 2019. doi:10.1109/JPROC.2019.2903414
3. A. Mahmood, R. Exel, H. Trsek, T. Sauter, "Clock Synchronization Over IEEE 802.11—A Survey of Methodologies and Protocols," *IEEE Trans. Ind. Informat.*, 13(2):907–922, 2017. doi:10.1109/TII.2016.2629669
4. S. Ansari, N. Wadhwa, R. Garg, J. Chen, "Wireless Software Synchronization of Multiple Distributed Cameras," *Proc. IEEE ICCP*, 2019. doi:10.1109/ICCPHOT.2019.8747340
5. M. Šmíd, J. Matas, "Rolling Shutter Camera Synchronization with Sub-millisecond Accuracy," *Proc. VISAPP*, 2017, pp. 238–245. doi:10.5220/0006175402380245
6. M. Faizullin, A. Kornilova, A. Akhmetyanov, G. Ferrer, "Twist-n-Sync: Software Clock Synchronization with Microseconds Accuracy Using MEMS-Gyroscopes," *Sensors*, 21(1):68, 2021. doi:10.3390/s21010068
7. M. Faizullin et al., "SmartDepthSync: Open Source Synchronized Video Recording System of Smartphone RGB and Depth Camera Range Image Frames With Sub-Millisecond Precision," *IEEE Sensors J.*, 2022. doi:10.1109/JSEN.2022.3150973

---

## Confidential comments to the editor

The clock-layer work is solid, unusually transparent, and every number reproduces exactly from the public data. The problem is interpretation, not fabrication. The 40-min "FTM wrap" evidence was produced in a firmware mode that times capture from the AP beacon clock, and the capture-layer metrics are structurally blind to clock error. Both were found by reading the authors' own source, so I expect them to accept the points. With the capture claims recast (or one external skew measurement on the capture firmware added) and the scope narrowed, this becomes a publishable letter. As submitted, its central "wireless clock inside a working tracker" claim is not supported.

---

## Fixable within 4 pages

| Concern | Rewording only | New analysis of existing data | New experiment |
|---|---|---|---|
| M1 TSF-timed 40-min runs | ✔ relabel or remove from FTM argument | optional: show TSF-noise consistency | only to keep an FTM-wrap claim (long `live_track` run) |
| M2 capture metrics blind to clock error | ✔ restate what is measured; drop "within a few µs of clock error" | — | to claim cross-camera alignment: LA on trigger/VSYNC GPIO during tracking on the capture build |
| M3 FREX global-reset row model | ✔ describe FREX mode | ✔ recompute row-time magnitude with ½ t_row slope + exposure | validation against a moving reference (already listed as limitation) |
| M4 ratio statistics | ✔ | ✔ SD/p95/robust ratios (trivial, in `make_figures.py`) | — |
| M5 novelty / refs | ✔ add 7 refs; one sentence on 802.1AS and on SD vs [20] | ✔ cite existing TCH + quantisation numbers | — |
| M6 scope | ✔ cut 3-D/wand and latency paragraphs | — | — |
| M7 latency | ✔ or drop | ✔ report all sessions | — |
| Minor 1, 2, 3, 4, 6, 7, 8, 9, 13, 14 | ✔ | (1: read health logs; 4: read config) | — |
| Minor 5 | ✔ call it n=1 per arm | — | repeat counterbalanced A/B for a stronger claim |
| Minor 10, 11 | ✔ state as untested | — | power: one current measurement |
| Minor 12 | — (archive action, no page cost) | — | — |

---

## Issues previously raised and still open

Written after the review above. Sources: `REVIEW_referee.md`, `REVIEW_adversarial.md`.

- **Referee M1 / adversarial F3: no sensor-level timing.** The authors accept this as a limitation. M2 above sharpens it: even the capture-layer *electrical* timing is not externally observed on the capture build.
- **Referee M3: one live-FTM campaign record carries the headline.** Still true (C1 only). M4 above.
- **Adversarial F5: wrap handling not externally established.** It *looks* addressed by the new 40-min runs, but is not (M1, M2). The MAC 71.6-min wrap is still not crossed.
- **Adversarial F4: firmware reproducibility.** Still open for the capture build `68cee260` (Minor 12).
- **Referee Q8 (scalability) and Q12 (power with power save off).** Still unaddressed (Minor 10, 11).
- **Referee M5 (overstated improvement factors).** Partly addressed ("observed-max ratios over unequal record counts" is now stated), but the 108× still leads the abstract and the conclusion (M4).
