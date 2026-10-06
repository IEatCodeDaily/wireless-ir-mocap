# Adversarial review — IEEE Sensors Letters

Manuscript: *Microsecond Clock Alignment of Wireless ESP32 Tracking Cameras Using Wi-Fi Fine Timing Measurement*. Reviewed the actual four-page `main.pdf`, its extracted text and rendered pages, source, figure generators, public dataset checkout, and project ground truth. Review date: 2026-10-06.

Path shorthand: **P** = `/mnt/e/Projects/wireless-ir-mocap/paper`; **D** = `/mnt/e/Projects/ftm-camera-timesync-dataset`; **F** = `/mnt/e/Projects/wireless-ir-mocap/firmware/ftm_clocksync`; **G** = `/mnt/e/Projects/wireless-ir-mocap/docs`. Line numbers refer to the files inspected, not hypothetical revisions. Web retrieval was used for the explicitly requested literature/reference/venue checks; no hardware was operated. Only this requested report was written in either project. Scratch computations and reproduction outputs are under `/home/rpw/.hermes/cache/scratch/adversarial-review/`.

## Verdict

**REJECT.** The paper establishes an interesting short-record electrical phase measurement, not a validated camera synchronization system. Its most important inferential bridge—software capture timestamp to physical row exposure—is asserted rather than demonstrated. Closely matching, uncited ESP32 FTM implementation prior art further weakens the residual contribution.

Subjective decision forecast, not a calibrated acceptance model: **desk reject 45%; reject after review 40%; major revision 14%; minor revision/accept 1%**. These are mutually exclusive outcomes for submission as inspected. Scope and novelty could stop it before the valid arithmetic ever matters.

The strongest attack is not “the data are fabricated” or “the numbers do not reproduce.” They do reproduce. The attack is **the observations do not establish the system claims, the comparison is selectively strong, and the availability statement promises substantially more than the archive delivers**.

Do not recycle the earlier review's resolved complaints: the title now says clock alignment; the abstract explicitly excludes exposure; pooled sample independence is disclaimed; the quantile is correctly named nearest-sample; the no-sync phase is no longer an improvement denominator; the old three-orders TSF arithmetic is fixed; free-running throughput is distinguished from triggered capture; the invented reprojection/triangulation-floor figures are gone; the dataset is publicly reachable; the graphical abstract exists. The unresolved and newly introduced issues below are not those old wording complaints.

## Fatal or near-fatal issues

### F1. The rolling-shutter defense is a non sequitur, contradicted by the timestamp implementation

**Claim:** “the header carries the capture time of row 0” and expressing `t0 + y*t_row` in a shared clock “reduces the synchronization requirement to the node-clock alignment measured here” (`main.tex:67,149`).

**Evidence:** `F/main/camera_capture.c:922–926` explicitly calls the source stamp a **driver software capture-start time assigned after processing a VSYNC event**, not a hardware-latched exposure/completion timestamp. `F/main/live_track.c:562–585` converts that driver's `esp_timer` stamp into hub time. Its comment at 600 calls it row zero, but that comment is not a measurement. `main.tex:144` itself admits the triggered timestamps are software frame-start samples. The cited rolling-shutter paper actually calibrates timing with optical events and accounts for hidden rows: https://doi.org/10.5220/0006175402380245, full text https://www.scitepress.org/Papers/2017/61754/61754.pdf, Sections 3.1–3.3.

**Why near-fatal:** A precise coordinate system does not establish which physical event a coordinate denotes. Unknown per-camera delay and jitter survive every affine clock conversion. Rolling shutter adds parameters; it does not remove exposure metrology. The manuscript's key sensor argument fails on its own implementation.

**Minimal fix:** Delete the reduction claim now. Describe the timestamp as a software event. To retain a camera-system contribution, measure optical events against a hardware reference, calibrate row timing and exposure convention, and report residuals across cameras, rows, modes and load. See the dedicated attack section below.

### F2. The closest ESP32 FTM architecture is missing from the novelty discussion

**Claim:** `main.tex:37,58–62` positions FTM camera-node alignment, fixed-path external comparison and hardware event generation as the contribution; the surrounding prose says sub-microsecond Wi-Fi transfer has required a custom FPGA MAC.

**Evidence:** Alexandre Bezroutchko's **Fine Time Sync**, https://github.com/abbbe/fts, includes an explicitly dated **3 December 2025** implementation presentation: https://github.com/abbbe/fts/blob/main/docs/fts-presa-20251203.pdf. I downloaded and extracted that PDF. It describes ESP32-S3, 32-report FTM sessions every second, the same `local=t2; remote=t1+RTT/2` mapping, linear clock regression, MAC-domain conversion, counter wrap handling, inverse scheduling and MCPWM GPIO output, with oscilloscope validation. The README claims a disciplined timer with 25-ns adjustment and <100-ns jitter, but also admits fixed phase errors and manual compensation. These are claims of that project, **not independently verified accuracy figures**. Local `F/main/clock_model.h:6–7` even mentions “the fts project approach.” Earlier FTM synchronization literature includes Mohan and Sofia (2022), DOI https://doi.org/10.1109/WPMC55625.2022.10014703.

**Why near-fatal:** This is not a distant ranging citation. The architectural overlap is unusually close. Attaching idle cameras cannot establish significant sensor novelty. The uncited project also makes the sweeping FPGA-necessity phrasing indefensible.

**Minimal fix:** Cite FTS and explicitly separate reused principles from new work; compare phase accuracy, jitter, calibration, restart/wrap behavior, output resolution and camera integration. Do not substitute its <100-ns jitter claim for a like-for-like offset comparison. I did **not** locate an earlier paper proving the exact narrow claim “FTM optical camera-array alignment plus five sources on an identical output path.” Thus the narrow first claim is **not conclusively falsified**, but novelty remains unestablished and the broad narrative is misleading. No plagiarism allegation follows from this architectural overlap alone.

### F3. Sensor-venue relevance is largely prospective

**Claim:** Sensor Applications letter, tracking-camera title, trigger-cable replacement motivation (`main.tex:15–25,35,60,152`).

**Evidence:** Cameras are off for the headline (`main.tex:92`); the load record is provisional; the free-running benchmark has no markers (`144`); neither optical timing nor independent 3-D accuracy is measured (`149`). The venue explicitly excludes sensor applications without explicit system/component innovation and communications/network algorithms lacking direct sensor relevance: https://ieee-sensorsletters.org/out-of-scope-topics/.

**Why near-fatal:** The measured contribution can be reproduced after removing the image sensors. The paper's own caveats do not make the missing sensing experiment appear. Scope is not automatically violated—sensor interface timing can qualify—but the author has not demonstrated the claimed camera benefit.

**Minimal fix:** Add one meaningful optical timing result and a matched application-level comparison. Alternatively submit a much narrower embedded timing/instrumentation paper to an appropriate venue; changing only the title will not manufacture novelty.

### F4. Firmware reproducibility and “every number” availability claims are false as written

**Claim:** “the measured firmware source and images” and scripts regenerating “every figure and number” are public (`main.tex:155`; D/README.md:16,19,25).

**Evidence:** The public tracked tree contains one ELF and one application binary, under `timesync-2026-09-09/firmware/3939b066398cec36/`. Its ELF SHA-256 is correctly `507f8d74b8d34447070eb8e3cb3adc42ff55c9ffcbdf6a9f936fcac2bfae5773`, matching C1/C2. There are no archived ELF/binary/source sets for `33a74b5c18b078e9`, `e0ac899e423e2d93`, or `34e1a3df22c26af8`. Even the sole “source snapshot” is incomplete: its `main/CMakeLists.txt:3–34` names **31 source files; only 2 exist**, `simple_ntp.c` and `strobe_gpio.c`. Missing files include `clock_model.c`, `ftm_sync.c`, camera and synchronization code. The README's main-project fallback is not anonymously accessible (Git asks for credentials); it is not a public reproducibility substitute. The triggered matrix is a summary CSV, not underlying observations. The 14,840-record throughput artifact is absent from the public tracked tree.

**Why near-fatal:** Reviewers can regenerate descriptive figures but cannot reconstruct the measured system or independently rederive several camera claims. A functioning plot script does not validate the firmware/data promise.

**Minimal fix:** Archive complete buildable source, dependency lock/configuration, patches and corresponding images for each measured build; publish underlying capture/throughput observations or narrow the availability statement. Do not publish the private main repository merely to fix this; export a clean, licensed release.

### F5. The wrap “fix” remains neither accurately described nor externally established

**Claim:** all raw FTM stamps are 48-bit counters wrapping at 281.47 s; epoch extension is part of the demonstrated method (`main.tex:78,152`). A ≥30-minute record will be supplied on request.

**Evidence:** `F/main/strobe_clock.h:5–18` distinguishes local `t2/t3`, modulo the 32-bit MAC microsecond period, from remote `t1/t4`, additionally truncated to the 48-bit air field. It records a local stamp greater than `2^48` and explains the nested-modulo failure. The blanket 48-bit sentence is technically wrong. The data statement admits later wrap changes were not remeasured (`155`). No accepted record exceeds 60 s. The public commit inspected does not contain the local untracked `wrap-run/` directory; its existence is not usable submitted evidence.

**Why near-fatal:** The history already contains gross epoch failures. Four short records are not a substitute for one continuous wrap test, and a promise to supply missing central evidence only if challenged is not a result. Periodic nearest-edge matching is blind to integer-second epoch errors, as the manuscript acknowledges.

**Minimal fix:** Correct the local/remote counter model; publish the continuous record before submission with exact firmware and uptime, explicit wrap crossings and independent epoch/cycle identity. Thirty minutes tests multiple 48-bit crossings but does **not** guarantee a 71.58-minute MAC crossing; run beyond that boundary or deliberately initialize near it. The eight-hour readiness fault needs its own soak/recovery evidence. Do not claim the present data prove these repairs.

## Major issues

### M1. The new three-cornered-hat split attributes unidentified covariance to a physical node

`make_figures.py:66–78` assumes `cov(d_i,d_j)=var(reference)` and averages the three covariances. For `d_i=e_i-e_r`, the actual identity is

`cov(d_i,d_j)=cov(e_i,e_j)-cov(e_i,e_r)-cov(e_j,e_r)+var(e_r)`.

The omitted covariances are not known to vanish. Followers are actively fitted to the same responder, share radio conditions, power and acquisition hardware; their errors can therefore be correlated. This is a four-node latent-noise attribution using an independence model, not an identified measurement of the reference. The paper says “attributes” without stating the model assumptions (`main.tex:127`). H1's pair covariances range 0.11131–0.19497 µs², and H3's 0.11006–0.18652 µs². Variation alone does not statistically disprove the model at this sample size, but averaging it cannot establish the model.

**Fix:** retain directly observable follower-to-follower differences; remove physical reference/follower noise attribution or explicitly label it conditional on independence and stationarity, with uncertainty and residual diagnostics. The prior review recommended this split; that recommendation was incomplete. The revision copied its assumption into a finding.

### M2. “Up to 1/√12” is not a quantization upper bound

`main.tex:127` says the one-microsecond tick contributes “up to” 0.29 µs SD per node. `1/√12=0.288675` assumes a uniform quantization phase. A bounded interval of width 1 µs can have SD as high as 0.5 µs; deterministic phase can have zero SD with a fixed bias. Two independent uniform quantizers give relative SD `1/√6=0.408248` µs. Independence/uniformity is especially questionable for oscillators and event generators derived from related clocks.

**Fix:** say “0.29 µs under a uniform-phase model,” not “up to,” and do not subtract this model as though it were calibrated noise.

### M3. Correct dependence disclaimers do not provide replication or tail evidence

The revision rightly says the pulses are dependent. Nevertheless, one 60-s live-FTM campaign record is still the unit of evidence for the fixed-firmware comparison. Pooling its three followers yields 180 errors, not 180 independent system trials. H1–H3 differ in build/session/polling; their sign reversal is confounded with those conditions. The corrected means −0.523 to +0.302 µs are real, but the data do not identify a build effect rather than initialization, temperature, phase quantization or reference change.

The max comparison gives the other sources twice the campaign observation duration; extrema depend on exposure. Nearest-sample p95 is now correctly specified, but the number and dependence of tail observations remain weak. No confidence interval or future exceedance guarantee follows from an observed max. “Worst-case” (`102`) is less careful than “largest observed.” The unique no-missed-cycle result is descriptive, not reliability superiority. Clean versus excluded pre-repair conditions must remain explicit in any “within 2 µs” summary.

**Fix:** repeat complete randomized/counterbalanced blocks on one build, include several reboots and reference-role swaps, and report per-record/per-node metrics and cluster-aware uncertainty. Do not use pulse-level resampling as independent replication.

### M4. Same output path is necessary, not sufficient, for a fair protocol comparison

The NTP-style row is honestly labelled naive/unfiltered now. That repairs nomenclature, not experimental fairness: FTM gets many samples, robust rejection and a rate model, whereas UDP gets single exchanges and no comparable estimator. The comparison mixes timestamp layer, sampling budget and estimation quality. A 2022 ESP32 implementation already used a history, linear regression, receive-side callback and RTT filtering: https://www.lectrobox.com/projects/esp32-ntp/ (216 µs median, 801 µs p95, >100,000 observations against an Internet server). Those values are not directly comparable to this LAN experiment, but prove the baseline is not representative of what the platform can do.

The **107.93× observed-max TSF ratio is arithmetically honest**. It is not a general two-orders performance result: campaign p95 ratio is about **29.94×**, SD ratio about **31.7×**. TSF results depend on AP, API, beacon processing and servo; these are not a TSF fundamental limit. Mahmood 2017's abstract emphasizes proper offset corrections and software-supported SyncTSF, not intrinsic 182-µs coarseness. FTM additionally uses an auxiliary responder AP; make infrastructure and airtime differences explicit.

**Fix:** add a filtered/rate-fitted software exchange and a stronger beacon/RBIS baseline under equal exposure; retain the naive row as a teaching control. Benchmark FTS or justify its exclusion. Label every improvement factor by metric and tested implementation.

### M5. GPIO phase is not an upper bound on clock-transfer error, nor a complete array metric

The revision correctly replaced “upper bound” with “include.” The conclusion nevertheless says remaining timing terms are the camera path, “not the node clock” (`152`), which goes beyond that correction. Clock, bridge and output errors can cancel; the test measures their composition at one event cadence. It does not independently validate the mapping at camera timestamps or higher event rates.

Moreover follower-to-reference is not worst offset **between any nodes**. From simultaneous offsets, H1 has follower-to-follower separation **2.125 µs**, despite all follower-reference errors being below 2 µs. This does not invalidate the carefully labelled table; it invalidates an all-pairs reading of “aligned … within 2 µs” and the graphical abstract's “between nodes” wording.

**Fix:** name the exact reference-relative electrical metric everywhere; report max simultaneous all-node spread if selling an array result. Measure the camera timestamp bridge itself.

### M6. Camera-path causation and throughput are overstated

`main.tex:144` says synchronized delivery is “therefore limited by radio contention.” A yield table does not identify that cause. VGA 15 fps yields no complete slots while VGA 30 fps yields 62.5%; this non-monotonicity is not a clean bandwidth-limit curve. Sensor cadence, trigger acceptance, firmware scheduling, buffering and timestamp/slot matching are alternative explanations. The free-running FPS qualification is now correctly scoped to empty scenes; do not inflate it back into successful marker processing. The load-induced GPIO SD change likewise mixes builds/conditions and includes acquisition glitches.

**Fix:** soften the causal conclusion until packet, trigger, VSYNC and loss-stage evidence separates these mechanisms. Publish slot-level results, duration, warmup and exact builds for the matrix. Replace the provisional camera-load capture with a clean same-build paired experiment.

### M7. Table 1 compares unlike observables and overstates what its sources establish

Elson's `1.85 ± 1.28 µs`, OpenWiFiSync's envelope, Song's load-conditioned percentile, WildPose's camera/LiDAR inter-sensor skew and this paper's short-record GPIO maximum are not a common accuracy metric. The numbers themselves have support, but the layout invites a ranking it cannot sustain. WildPose's 40 ms is not GPS clock accuracy; it is system-level multimodal skew. Song supports a custom FPGA implementation, not the universal necessity of one. Gundall implements **RBIS**, not plain RBS: “RBS, beacons” loses the distinguishing protocol name. Siaw's retrieved abstract describes a smartphone red-marker tracking system; it does not by itself establish the asserted multi-stream post-hoc alignment (`main.tex:35`). Treat that attribution as unverified until full text is inspected.

**Fix:** add an observable/statistic column; distinguish intrinsic clock, GPIO and sensor timing; correct RBIS; remove “required” and source unsupported claims precisely. Reference verification ledger is below.

### M8. Missing uncertainty/operating envelope persists after the method paragraph repair

The sample interval is 62.5 ns, not calibrated channel skew or absolute timing accuracy. No loopback makes the “expected sub-sample” assumption evidence. A shared analyzer timebase does not make multiplicative scale uncertainty identically disappear, though it will usually be small for relative microsecond differences. Node spacing, LOS, channel occupancy, RSSI and warmup remain unknown; acknowledged missing conditions still prevent transfer of the result to a real camera deployment. Holdover model age/learning history is not established. The FTM pair formula also presumes sufficiently symmetric delays and compatible rate treatment of turnaround durations; internal residuals cannot establish absence of fixed timestamp asymmetry.

**Fix:** include a common-edge channel calibration, actual RF/temperature/load conditions, accepted FTM reports and age of frozen models. State the tested domain rather than claiming generic wireless-camera performance.

## Minor issues

1. **Literal abstract rule:** the official specification says 150–250 words, one paragraph, no abbreviations/footnotes/references: https://ieee-sensors.org/wp-content/uploads/2013/08/abstract-spec-2July2013.pdf. The extracted abstract has approximately **159 whitespace tokens**, comfortably compliant on length; the revision's 158-word count is tokenizer variation, not a scientific discrepancy. It still introduces and repeats **FTM**. Defining it does not satisfy the strict “without abbreviations” wording. Product identifiers are not worth treating as fatal style offenses.
2. **Four-page rule passes.** `pdfinfo` reports four letter-size pages. Render inspection found no clipping/overlap; Table 1 footnotes and references are dense but readable. There is roughly a column of references in total. Do not repeat the old oversized/illegible-figure allegation.
3. Undefined shorthand remains: UDP, NTP, PTP, GPS, RF, FPGA, GPIO and OS appear without expansion; VGA/QVGA are given dimensions, not names. Prior revision's “abbreviations done” is too broad.
4. **Figure 2's “full range” on a log axis:** campaign live FTM has **6 exact zero offsets** and holdover has **14**. Zero has no finite logarithmic coordinate. The figure cannot display the complete lower range as claimed (`main.tex:122`, `make_figures.py:129–135`). State zero counts and the positive minimum, or use an axis that represents zero.
5. Figure 3 is **C1,H1,H2,H3**, matching its caption, but that is not chronological order. Its artificial concatenation and gaps are disclosed; add record/build labels so the positive-to-negative shift is not mistaken for temporal drift. No missing-zero-line complaint: that was fixed.
6. Table 2 uses two decimals below 100 µs and integer precision above it. Reproducible, but apparent precision changes by magnitude. H2 maximum prints 1.62 from `1.6249999959`; this is floating representation/tie policy, not concealed data. Specify a consistent rounded tick/export policy if last digits matter.
7. Triggered VGA 30-fps yield is exactly **280/448 = 62.5%**, while the CSV and paper say **62%**. That is consistent with half-even integer rounding but an undisclosed, unusually lossy representation. Print 62.5% or explicitly specify the rounding convention. Other yields round as expected.
8. “A marker travels 1 cm” is a displacement calculation, not a universal 1-cm triangulation-error derivation (`35`); reconstruction error depends on geometry, velocity direction and estimator. Similarly 2 µm of travel is not validated spatial accuracy.
9. Full disclosure requires the camera-load firmware identity too; the list names campaign, H1–H3 and backend builds but not L explicitly.
10. Absence of a verified credential leak is not a clean-room certification. Public logs contain private-subnet addresses and USB serial identifiers; the former is disclosed in README, the latter should also be considered for minimization. Do not describe public author names or GitHub noreply addresses as secret leaks.

## Number audit

Independent stdlib Python used `csv`, `statistics.mean`, `statistics.pstdev` and sorted absolute offsets with `round(.95*(n-1))`. Inputs: **5,235 rows** in `D/timesync-2026-09-09/analysis/offsets.csv`. Table values below were checked against **pdftotext output from the actual PDF**, not only source assertions. All offsets are µs. Each tuple is `n / mean / population SD / p95(|offset|) / max(|offset|)`.

| Paper value / row | Recomputed (extra digits) | Match? |
|---|---|---|
| No sync C1: 179 / −75278 / 78662 / 185178 / 185234 | 179 / −75278.066721 / 78661.709708 / 185178.438 / 185233.812 | Yes, printed precision |
| No sync C2: 179 / −75548 / 78754 / 186842 / 186896 | 179 / −75548.227631 / 78754.178205 / 186842.062 / 186896.250 | Yes |
| NTP C1: 179 / −1093 / 5062 / 10203 / 39774 | 179 / −1093.414374 / 5062.080252 / 10202.750 / 39774.188 | Yes |
| NTP C2: 180 / −40.94 / 5925 / 8968 / 55503 | 180 / −40.937067 / 5924.609303 / 8968.250 / 55503.062 | Yes |
| TSF C1: 179 / −8.33 / 22.73 / 52.25 / 176 | 179 / −8.331933 / 22.733167 / 52.250 / 176.188 | Yes |
| TSF C2: 179 / −12.07 / 19.59 / 36.00 / 182 | 179 / −12.065709 / 19.587325 / 36.000 / 182.188 | Yes |
| Holdover C1: 178 / −0.06 / 0.63 / 1.25 / 1.62 | 178 / −0.056545 / 0.626278 / 1.250 / 1.624 | Yes |
| Holdover C2: 179 / +0.02 / 0.77 / 1.50 / 1.94 | 179 / +0.016732 / 0.767771 / 1.501 / 1.937 | Yes |
| Live C1: 180 / +0.20 / 0.67 / 1.31 / 1.69 | 180 / +0.199578 / 0.672443 / 1.313 / 1.688 | Yes |
| Live H1: 180 / −0.28 / 0.64 / 1.25 / 1.56 | 180 / −0.283989 / 0.636434 / 1.250 / 1.562 | Yes |
| Live H2: 180 / −0.30 / 0.60 / 1.19 / 1.62 | 180 / −0.296600 / 0.601936 / 1.188 / 1.624999996 | Yes; rounding note above |
| Live H3: 180 / −0.18 / 0.60 / 1.25 / 1.94 | 180 / −0.181550 / 0.604027 / 1.250 / 1.937 | Yes |
| Load L: 180 / +0.48 / 0.89 / 1.81 / 2.75 | 180 / +0.476689 / 0.885502 / 1.812 / 2.750 | Yes; provisional quality |
| Abstract 1.7 µs / 182 µs / 55.5 ms | 1.688 µs / 182.188 µs / 55.503062 ms | Yes |
| Live record SD 0.60–0.67; max 1.56–1.94 | 0.601936–0.672443; 1.562–1.937 | Yes |
| Per-follower mean −0.52 to +0.30; 8/9 historical negative, 3/3 C1 positive | −0.523000 to +0.301983; matching signs | Yes; causal attribution unproven |
| Reference SD 0.36–0.46 | 0.362963–0.463271 | Arithmetic yes, model not identified |
| Follower SD 0.32–0.59 | 0.315580–0.588093 | Arithmetic yes, same limitation |
| Common variance 30–60% | 31.65–58.34% across computed conditional shares | Coarse rounding yes; attribution unproven |
| Follower-pair SD 0.53–0.78 | 0.527424–0.777671 | Yes, directly observable |
| Pooled idle SD 0.66 | 0.660813 (720 differences) | Yes, heterogeneous pooling |
| Load SD 0.89 | 0.885502 | Yes |
| esp_timer SD 25.7, max 110, n=75 | 25.709729 / 110.062 / 75 | Yes |
| task SD 1.08, max 5.4, n=75 | 1.079175 / 5.375 / 75 | Yes |
| GPTimer SD 0.52, max 1.5, n=75 | 0.516137 / 1.500 / 75 | Yes |
| Fiftyfold backend SD | 49.811867× | Yes |
| Two orders TSF / over four orders NTP, maxima | 107.931280× / 32880.960900× | Yes as observed-max ratios only |
| Excluded short MCPWM max 2.375 | 2.375, 150 offsets | Yes; script assertion also passes |
| No-sync drift 0.4–6.1 µs/s | extrema round to 0.4–6.1; script assertion passes | Yes |
| 48-bit ps wrap 281.47 s | 281.474976710656 s | Arithmetic yes; not all stamps have this wrap |
| 32-bit µs wrap ≈71 min | 71.582788 min | Coarse approximation; 71.6 preferred |
| 25.75 µs/row; 12.4 ms VGA scan | 480 row periods =12.360 ms; row 0→479=12.33425 ms | Nominal arithmetic; no physical calibration |
| 1/√12≈0.29 µs “up to” | 0.288675 uniform model; general width-1 SD bound=0.5 | Number yes; upper-bound claim no |
| 2 µs at 1 m/s =2 µm; 1 ms at 1 m/s=1 mm | dimensional arithmetic agrees | Travel only, not reconstruction accuracy |
| QVGA median/p95: 28/166,43/171,32/303,30/285 | Identical in sync-matrix.csv | Summary traceable; not derivable from offsets.csv |
| QVGA yields 100/52/59/46% | 151/151=100%;117/226=51.7699%;262/447=58.6130%;361/780=46.2821% | Rounded yes |
| VGA 107/1276, no slot at15,596/1520 | Identical summary CSV | Summary traceable, raw matrix absent |
| VGA yields 32/0/62% | 48/151=31.7881%;0/226=0%;280/448=62.5% | Last is half-even integer rounding; disclose |
| Free-running 51.0–53.5 fps,14840 records,zero sequence gaps | G/TRACKING_FPS_2026-09-08.md:16–28:50.982–53.479;14840;zero | Private documentation supports; public raw evidence absent |
| Later 1.2 ppm, residual SD<4 ns | Attributed to later private status document, not this GPIO dataset | Not independently recomputable from public offsets |
| Fault biases 3.6–7.5 ms, phase jumps≈50/425/475 ms, readiness≈8h | Historical fault narrative, not selected clean-offset table | Require exact raw-run/telemetry mapping; not regenerated by figure script |
| Hardware 240 MHz,8 MB,850 nm,38-byte header;32 reports/1s,64-frame window,4-MAD;1MHz pulse timer;50ms width;16MS/s | Hardware/configuration/method claims, not statistical outputs | Cannot verify measured-build configuration fully: missing complete source/config archive |

The generated `table_records.tex` from the tracked dataset **matches the manuscript table file byte-for-byte**. No material Table 2 arithmetic mismatch was found. Hard-coded assertions cover selected statistics, not literally every number: publication metadata, hardware configuration, fault telemetry, optical-row assumptions and private throughput evidence are outside that computation. Bibliographic numbers are audited separately below.

## Prior-art search

### Queries actually run

- `"FTM" "time synchronization" ESP32 Android Intel`
- `"fine timing measurement" "synchronization" camera 2019 2026`
- `site:arxiv.org "fine timing" synchronization`
- `site:ieeexplore.ieee.org "FTM" "synchronization"`
- `site:mdpi.com "fine timing measurement" "synchronization"`
- `"Intel" "FTM" "clock synchronization"` (poor results; broadened)
- `"fine timing measurement" "Intel" "synchronization" -site:en.wikipedia.org`
- `"Android" "FTM" "time synchronization"`
- `"Fine Time Measurement" "Android" synchronization 2019 2020 2021 2022`
- `"Fine Time Measurement Based Synchronization" Mohan`
- `FTM synchronization Intel 8260 2023 Mohan hierarchical`
- `"Frequency Synchronization Utilising Wi-Fi Fine Timing Measurement"`
- `site:arxiv.org "FTM" "time synchronization"`
- `site:mdpi.com/1424-8220 "FTM" "synchronization"`
- `site:github.com/abbbe/fts synchronization` (empty; direct README/presentation retrieval succeeded)

### Substantive hits and novelty relevance

| Hit | Evidence / URL | Verdict |
|---|---|---|
| Bezroutchko, Fine Time Sync, dated presentation 2025-12-03 | https://github.com/abbbe/fts ; https://github.com/abbbe/fts/blob/main/docs/fts-presa-20251203.pdf | Closest implementation; FTM regression + ESP32-S3 + MAC conversion + MCPWM + physical pulse validation already public. Must cite. Not an independently certified <100-ns accuracy benchmark. |
| Mohan & Sofia, *Fine Time Measurement Based Synchronization for Industrial Wireless/Wired Networks*, WPMC2022,357–362 | https://doi.org/10.1109/WPMC55625.2022.10014703 ; https://researchr.org/publication/MohanS22-1 | FTM-to-PTP synchronization predates this work. Evaluation described as ns-3 with testbed-informed values, not equivalent camera hardware proof. |
| Mohan et al., multi-AP FTM synchronization,2023 | https://doi.org/10.13140/RG.2.2.32767.38569 | Research-report lead; hierarchical ns-3 work, not established here as a peer-reviewed physical implementation. Do not overstate it. |
| *Time-Sensitive Networking in IEEE802.11be: On the Way to Low-Latency WiFi7*, Sensors2021,21,4954 | https://www.mdpi.com/1424-8220/21/15/4954 ; https://doi.org/10.3390/s21154954 | Explains IEEE802.1AS-2020 FTM time synchronization. Refutes any broad “FTM only ranging until now” narrative. |
| Rádai & Kovácsházy,2026 | https://doi.org/10.1109/ICCC71363.2026.11593339 | Already cited. Frequency-drift transfer, not sufficient coverage of the earlier synchronization literature. |
| Gundall et al., OpenWiFiSync,2025 | https://arxiv.org/html/2511.14457v1 ; https://doi.org/10.1109/ETFA65518.2025.11205729 | Already cited; same-class ESP32-S3 beacon/RBIS baseline, physical observer,±30µs. Not FTM. |
| Singh et al.,2023 | https://arxiv.org/abs/2303.03766 | ESP32/other-radio FTM benchmark and security; principally ranging. “Synchronization” in abstract does not make it a camera clock-transfer demonstration. |
| Ibrahim et al., Intel8260/8265 platform,2018 | https://winlab.rutgers.edu/~hansiiii/papers/Verification_Accuracy_Evaluation_of_WiFi_Fine_Time.pdf ; https://doi.org/10.1145/3241539.3241555 | Already cited; outside requested2019–2026 window but relevant platform predecessor, predominantly ranging. |
| *A Two-Step Fusion Method of Wi-Fi FTM for Indoor Positioning*, Sensors2022 | https://www.mdpi.com/1424-8220/22/9/3593 | Android RTT/ranging; explicitly avoids needing synchronized clocks. Not a priority-killing clock-alignment paper. |
| Regev,802.1AS over Wi-Fi,2023 | https://wsts.atis.org/wp-content/uploads/2023/03/07-Alon-Regev.802.1AS-Time-synchronization-over-WiFi.pdf | Standards tutorial explaining FTM offset/rate/link-delay time transfer; supports known-principle status. |

Searches returned a vendor article repeating sub-microsecond ESP32 FTM claims. I did **not** use it as authoritative independent evidence; the underlying FTS source/presentation is stronger. Android/Intel results were dominated by ranging/security. No verified earlier Android/Intel **camera-array** implementation was found. Absence in this bounded search is not proof of priority. The defensible novelty, if any, is a rigorously qualified empirical integration/comparison—not FTM synchronization, affine fitting or hardware-timed output as new techniques.

### Reference verification ledger

Every **21 cited DOIs** was requested directly. Initial publisher-page resolution encountered ACM403 and CrossRef connection-refused/429 responses; a second pass used DOI content negotiation (`Accept: application/vnd.citationstyles.csl+json`) and successfully returned registered metadata for all21. Therefore **none is identified as a nonexistent DOI**. Most returned metadata lack abstracts. I supplemented with accessible abstracts/full text and targeted search; **this is not a claim that every full-text attribution was verified**. Specific residual limits are marked rather than invented away. Uncited Zhang2000 is not part of the21.

| Bib key / DOI | Attribution check |
|---|---|
| barral2022 —10.1109/JIOT.2022.3158701 | Registered ESP32 FTM paper; supports exposed FTM/ranging capability, not this system's timing performance. |
| ibrahim2018 —10.1145/3241539.3241555 | Metadata's main title is “Verification”; supplied subtitle matches retrieved Intel-platform paper. Hardware FTM context supported. |
| elson2002 —10.1145/844128.844143 | Registered abstract explicitly supports1.85±1.28µs. Do not compare mean±spread with a short-record max as the same statistic. Specific iPAQ/kernel/GPIO details were not independently revalidated in full text in this audit. |
| mahmood2014 —10.1109/ISPCS.2014.6948529 | Identity confirmed; cannot use its title alone to support generic TSF “coarse” claim. Full detailed attribution remains unverified. |
| mahmood2017 —10.1109/TII.2016.2521619 | TU Wien abstract says TA/SyncTSF can have similar performance with proper corrections; supports configuration dependence, not a universal TSF limit. |
| gundall2025 —10.1109/ETFA65518.2025.11205729 | arXiv full text supports±30µs and ESP32 observer experiment; protocol name is RBIS. |
| song2025 —10.1109/TII.2025.3563543 | ADS abstract https://ui.adsabs.harvard.edu/abs/2025ITII...21.5011S/abstract supports FPGA MAC and99% below200ns/1µs at50%/100% load. Table numbers are supported; universal FPGA necessity is not. |
| deng2020 —10.1109/TIM.2019.2928615 | Identity confirmed; wired-link detail not independently verified from accessible abstract. |
| aurand2017 —10.1016/j.jbiomech.2017.05.006 | Registered42/21-camera accuracy-map paper; relevant future validation, not validation of present hardware. Detailed rigid-bar protocol attribution not independently established here. |
| eichelberger2016 —10.1016/j.jbiomech.2016.05.007 | PubMed27230474 abstract supports laboratory accuracy evaluation via marker distances and static/dynamic conditions. |
| ftmfreq2026 —10.1109/ICCC71363.2026.11593339 | Registered title/pages390–395 and retrieved summary support relative frequency-drift estimation. |
| ftmsurvey2025 —10.1016/j.inffus.2025.102992 | Registered FTM survey; broad context supported, no support for camera-array priority. |
| rfc5905 —10.17487/RFC5905 | Resolves to actual RFC; four-timestamp context correct. Its algorithms are more than an unfiltered offset formula. Metadata treats Martin as editor rather than ordinary author: minor bib refinement. |
| rollingsync2017 —10.5220/0006175402380245 | Full paper supports calibrated row timing and optical-event verification, including hidden rows. Does not validate OV5640 software t0. |
| ptpwlan2009 —10.1109/ISPCS.2009.5340203 | Identity confirmed. “PTP needs hardware timestamps” is too absolute; qualify precision requirement and hardware support. Full paper's exact support for current sentence not established. |
| ieee80211 —10.1109/IEEESTD.2021.9363693 | Registered IEEE802.11-2020 standard published2021; year distinction is legitimate. SDK-exported counter encoding still needs implementation documentation. |
| siaw2023 —10.1109/LSENS.2023.3239360 | Retrieved abstract describes smartphone marker tracking; multi-stream retrospective alignment attribution unverified. |
| li2025 —10.1109/LSENS.2025.3590157 | Registered paper and retrieved abstract support asynchronous/uncalibrated multicamera trajectory reconstruction. Detailed epipolar characterization not checked in full text. |
| aakanksha2025 —10.1109/LSENS.2025.3537116 | Registered paper and retrieved abstract support two asynchronous consumer cameras. CrossRef garbles third-author components; corrected name in bibliography is not grounds for rejection. |
| maswoswere2026 —10.1109/LSENS.2026.3680398 | Retrieved IEEE/ResearchGate abstract excerpts explicitly support≤40ms GPS-disciplined **inter-sensor** skew. Not GPS clock error. |
| castillo2023 —10.1109/LSENS.2023.3300823 | Registered external-trigger camera/light-shield article; general trigger relevance clear, exact implementation details not verified from full text. |

## Reproducibility check

### Scope and public state

Anonymous command:

```sh
GIT_TERMINAL_PROMPT=0 git -c credential.helper= ls-remote \
  https://github.com/IEatCodeDaily/ftm-camera-timesync-dataset.git HEAD
```

Output:

```text
7aa166a8a82b11b4d546a9ccecf823dc9539cf2a HEAD
```

Local `git rev-parse HEAD` matched. `git status --short` showed `?? wrap-run/`; it was **excluded from the definitive public reproduction**. I first copied the working tree to scratch and ran the script successfully, then repeated from `git archive HEAD` so local untracked material could not contaminate the public-repo result. No commit, push or mutation of the source data occurred. This is a tracked local snapshot matching anonymous remote HEAD, not a claim that an independent network clone/build of the firmware succeeded.

Exact tracked-snapshot extraction executed via stdlib Python:

```python
from pathlib import Path
import subprocess, tarfile, io
B = Path('/mnt/e/Projects/ftm-camera-timesync-dataset')
C = Path('/home/rpw/.hermes/cache/scratch/adversarial-review/tracked-copy')
C.mkdir(exist_ok=True)
a = subprocess.check_output(['git', '-C', str(B), 'archive', 'HEAD'])
tarfile.open(fileobj=io.BytesIO(a)).extractall(C, filter='data')
```

Commands executed in that scratch directory:

```sh
~/.local/paperenv/.venv/bin/python paper/make_figures.py
~/.local/paperenv/.venv/bin/python timesync-2026-09-09/analyze.py
~/.local/paperenv/.venv/bin/python paper/make_graphical_abstract.py
```

All exited **0**. Actual figure-script output:

```text
No sync (local MAC)                           n= 358 mean= -75413.147 sd= 78708.073 p95=186788.875 p99=186872.187 max=186896.250
NTP-style UDP                                 n= 359 mean=   -565.710 sd=  5536.511 p95=  9477.563 p99= 22034.251 max= 55503.062
AP TSF                                        n= 358 mean=    -10.199 sd=    21.301 p95=    39.312 p99=    83.062 max=   182.188
FTM holdover                                  n= 357 mean=     -0.020 sd=     0.702 p95=     1.374 p99=     1.624 max=     1.937
Live FTM                                      n= 180 mean=     +0.200 sd=     0.672 p95=     1.313 p99=     1.626 max=     1.688
Live FTM, 3 repaired records                  n= 540 mean=     -0.254 sd=     0.616 p95=     1.250 p99=     1.562 max=     1.937
Live FTM, camera tracking load (provisional)  n= 180 mean=     +0.477 sd=     0.886 p95=     1.812 p99=     2.063 max=     2.750
Backend esp_timer callback                    n=  75 mean=     +2.522 sd=    25.710 p95=    20.562 p99=   103.188 max=   110.062
Backend FreeRTOS task                         n=  75 mean=     +0.236 sd=     1.079 p95=     1.563 p99=     5.000 max=     5.375
Backend GPTimer (HW)                          n=  75 mean=     -0.344 sd=     0.516 p95=     1.188 p99=     1.375 max=     1.500
figures -> /home/rpw/.hermes/cache/scratch/adversarial-review/tracked-copy/paper/figures
```

The raw analysis emitted a long classification JSON, retained in scratch `tracked-analyze.log`. Verification output:

```text
EXACT OFFSETS 5235 5235 True
PAPER TABLE MATCH True
```

The working-copy reproduction's `per_run_node.csv` differed in last-bit floating arithmetic for trend slopes, e.g. `0.005782672387787492` versus `0.0057826723877874905`, not in a substantive headline. No fake reproducibility failure is inferred from that.

### What is and is not actually present

- **PASS:** raw `digital.csv` for H1,H2,H3 under `historical-evidence/test-output/timing-methods/{20260908-173016,20260908-174159}/...`; backend records under `20260908-170156/`; provisional camera-load raw data under `historical-evidence/test-output/pipeline/20260908-175800-tracking/digital.csv`. Do not claim historical raw CSVs are missing.
- **PASS:** both paper figure scripts are tracked and run. Main manuscript source/PDF need not be in a dataset-only release; absence alone is not a failure of plotting reproduction.
- **FAIL:** complete measured firmware source and all listed images, as detailed in F4. A ELF is not a buildable source release, and a CMake file naming absent sources does not cure that.
- **FAIL:** “every number” promise. No public raw triggered-matrix observations or final14,840-record throughput capture were located in the676 tracked files. Asserting summary CSV literals tests consistency, not their provenance.
- **README dependency nit:** install instruction installs matplotlib; raw analysis also needs NumPy (noted parenthetically). It happened to work in the supplied environment. Explicit environment/version pinning would be cleaner, but no missing-dependency failure was observed.
- **Private fallback:** anonymous `git ls-remote` for `wireless-ir-mocap` ended `fatal: could not read Username for 'https://github.com': terminal prompts disabled`. Report this as inaccessible, not proof of a deleted repository.
- **Secrets/PII:** tracked textual-content scan found no candidate embedded passwords, private keys, GitHub tokens or email addresses. Printable-string checks of tracked ELF/bin/sal found no private-key/token/email hit. Git-history email domains were only `users.noreply.github.com`. Logs include private IPs and `usb_serial` values; `element_token` is also a JSON field name, not proof of an authentication secret. These bounded scans do not certify absence of arbitrary secrets inside compressed/native artifacts. No actual credential leak was demonstrated; do not invent one.

## Attack on the rolling-shutter deflection

**The argument is valid only as a conditional model, and the paper has not established its conditions.** A frame lacking one exposure instant does not mean its row exposure times are known. It means the unknown timing function has more structure.

A minimally honest model is

`t_effective(i,y) = C_i(t_stamp) + beta_i(mode,exposure) + y_phys*tau_i + epsilon_i(frame,y)`,

with the sign and exposure correction in `beta_i` determined by what the stamp represents. GPIO experiments constrain only part of `C_i` composed with another output path. They do not constrain `beta_i`, row-index mapping, row period or camera-event jitter.

1. **What is t0?** VSYNC edge, queued VSYNC processing, readout start, exposure start, exposure end or midpoint? The code gives a software sample after VSYNC processing. Calling it row zero does not make it exposure start.
2. **Exposure is an interval.** A moving marker centroid integrates light over that interval. Even with constant exposure, midpoint differs from start by half the exposure duration. Unequal exposure/gain/illumination can bias effective timing across cameras. No exposure-duration term appears in the paper's simple formula.
3. **FREX is not a guaranteed global shutter.** Trigger recognition, reset and first-row timing must be characterized per mode. Global-reset behavior with sequential readout can change the exposure-window model; do not apply the normal rolling-start formula without proving the actual sensor mode. Hardware event scheduling does not establish trigger-to-row0 latency.
4. **VSYNC jitter and buffering are not clock jitter.** Task/interrupt latency and stale-frame association survive common-time conversion. Conversion at send time also needs a valid relation to the historical capture stamp, not merely an accurate current model.
5. **Rows must be physical timing rows.** Binning, skipping, scaling, cropping, mirror/flip and hidden rows can break use of output-image y directly. If undistortion changes y before timestamp correction, that is the wrong temporal coordinate. The inspected live pipeline undistorts centroid coordinates before packet emission (`live_track.c:544–603`), so this coordinate distinction deserves explicit verification in the consumer; no host-code bug is asserted without that inspection.
6. **Nominal HTS arithmetic is not calibration.** Current code reads PLL/HTS, but caches the row period for a second (`camera_capture.c:1971–1974,1999–2020`). Its own comment records a prior112.5-versus135MHz stale-clock error. This is evidence that mode-specific parameter validity matters, not proof the present implementation is wrong in steady state.
7. **Error accumulates with row.** At row479, keeping the row-period contribution alone below2µs requires period error below approximately **4.18ns per row**. A coarse frame-interval consistency check cannot silently become this calibration. Nominal25.75µs/row puts row0→479 at12.33425ms; neither number identifies the exposure offset.
8. **Knowing different times is not simultaneous sampling.** Asynchronous rays must be interpolated or processed by a temporal motion model. A common clock labels a mismatch; it does not remove it. The manuscript initially says same-instant views are necessary, then treats timestamp labelling as sufficient without demonstrating the estimator.
9. **A blob is not a point sample.** A marker spans several rows, and thresholded area centroids are nonlinear under motion blur, saturation and changing brightness. The effective time need not be exactly the centroid-row time.
10. **The optical test is not optional decoration.** It validates the entire camera timing chain that justifies the venue/application. Calling it “only a row-model test” is an attempt to exclude the missing evidence from the claim being defended.

**Smallest credible experiment:** a common pulsed IR source plus photodiode/electrical timing reference observed alongside GPIO/VSYNC, with controlled/manual exposure and sensor settings; repeated pulses at varied frame phases and rows, on every camera, idle and loaded. Publish raw images and traces, estimate offset and row-period parameters on a calibration subset, evaluate held-out residuals, and report failures/dropped frames. A flash only localised to one25.75µs row does **not** establish2µs optical accuracy; the prior review's one-row test needs an explicit resolution/error budget or finer phase sweep. Add a moving target if claiming timestamp-corrected triangulation benefit.

### Graphical abstract

The image is readable, unclipped and appropriately uses a logarithmic point plot rather than misleading linear bars. Its1.7/182/55,503µs numbers reproduce. Nevertheless:

- “worst offset between nodes” is less precise than follower-to-reference GPIO offset;
- the~100× heading is an unequal-duration observed-max comparison, not typical accuracy;
- “camera nodes” is prominent, but **cameras idle** and **not exposure timing** are absent;
- NTP is called NTP-style but not explicitly unfiltered in this standalone image;
- the shared-power/ground test arrangement is omitted, so “wire-free” should mean no timing-distribution wire, not a demonstrated untethered battery-powered deployment.

**Minimal fix:** use “largest observed GPIO follower-to-reference offset; cameras idle; not exposure timing,” identify one versus two records and the naive baseline, and qualify the100× as the tested observed-max ratio. Do not claim the graphic literally depicts synchronized exposure; it does not. The problem is omission and overgeneralization.

## Top 5 fixes ranked by (acceptance gain / effort)

| Rank | Fix | Gain / effort assessment |
|---|---|---|
| 1 | Cite FTS and earlier FTM synchronization; delete FPGA-necessity overclaim; write the actual novel delta | Very high / hours. Prevents an avoidable novelty rejection. May reveal that new experimental contribution is required. |
| 2 | Publish complete measured-build archives and raw camera evidence, or narrow availability promises immediately | High / hours to a day if artifacts exist. Plot regeneration already works; fix the missing provenance rather than rebuilding tools. |
| 3 | Remove the invalid rolling-shutter reduction, conditional-noise attribution and “up to” quantization bound; label GPIO metric everywhere | High credibility gain / hours. Necessary corrections, but cannot by themselves rescue sensor scope. |
| 4 | Add held-out optical timing validation with an honest resolution budget | Highest absolute acceptance gain / several bench days. This is the central missing sensing result, not cosmetic future work. |
| 5 | Publish same-build replicated comparisons plus continuous wrap-crossing/epoch-aware traces; include a filtered baseline and clean load run | High / substantial acquisition time. ≥30min is a starting point, not sufficient for the71.58min MAC boundary or8h readiness history. |

**Bottom line:** the revised paper is more candid than the earlier version, but candor is not validation. The observed electrical offsets are real and reproducible. The claimed camera relevance, novelty boundary, noise attribution and complete reproducibility are not yet earned.
