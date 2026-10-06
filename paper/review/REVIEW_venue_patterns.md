# IEEE Sensors Letters: patterns in published letters, compared with our manuscript

Date: 2026-10-03. Manuscript: *Microsecond Wireless Clock Alignment for Low-Cost Active-Infrared Tracking Cameras Using Wi-Fi Fine Timing Measurement*.

## 1. Corpus and limits

| Layer | Source | n | Contents |
|---|---|---|---|
| A. Bulk metadata | OpenAlex, ISSN 2475-1472, `type:article`, published from 2023-01-01 | **1,829** letters (2023: 455, 2024: 509, 2025: 456, 2026: 409). Editorials, corrections and reviewer lists are removed. | Title, reconstructed abstract (1,620 have one), reference count, author count, citations, topic and keywords |
| B. Topical subset | Regex over title and abstract for sync, clock, timestamp, FTM, Wi-Fi, UWB, multi-camera, motion capture, ESP32, localization/ranging and WSN | 203 (56 under the narrow sync, clock, Wi-Fi, camera and ESP32 regex) | Abstracts read closely |
| C. Full text | arXiv e-prints of letters marked accepted or published in IEEE Sensors Letters (journal-ref or comment) | **20** parsed LaTeX sources. 13 use the official `IEEE_lsens` class. 7 more were PDF-only and were dropped. | Counts of figures, tables, equations, bibliography entries and words (text outside floats), section titles, and whether any table cites prior work |

Files:
- `corpus.json`: layer A, all 1,829 records including abstracts.
- `corpus_fulltext_sample.json`: layer C.
- Scripts: `~/.hermes/cache/scratch/sl/{fetch,analyze,ep}.py`.

Limits:
- Layer A is the full population of indexed letters since 2023, not a sample. Some fields are imperfect:
  - 94 letters have `referenced_works_count=0`, which is an indexing gap; they are excluded from reference statistics.
  - On 9 letters cross-checked against their LaTeX `.bbl`, OpenAlex counts were within about ±7. Two showed 0 against 22–28 real references.
  - 209 letters, mostly late 2026, have no abstract.
- Layer C is small (n=20). It is biased toward arXiv-posting groups (signal processing and ML), spans 2019–2026, and some entries are accepted versions rather than final typeset versions. Treat its numbers as indicative only.
- "Accepted" means published. Rejected manuscripts are unseen, so this report describes what got in, not what causes acceptance.
- Citation counts for 2025–2026 papers are too young to use. Citation comparisons below are restricted to 2023–2024 letters (n=964).
- The keyword tests are regex-based and approximate. Word counts are approximate as well (LaTeX stripped, floats excluded).

## 2. Findings

### 2.1 Titles (n=1,829)
- Length: median **12 words** (IQR 10–14, P90 16). Ours has **14 words**, at the 75th percentile; 31% of letters reach 14 or more.
- Style:
  - 60% contain "using", "based", "via" or "with". "Using" alone appears in 22%, "-Based" in 31%.
  - 52% contain "for <application>".
  - 41% contain an acronym. 13.6% contain a number.
  - Colon titles are uncommon at 11.5%. "Novel" appears in 3.3%, "Toward" in 1.4%.
- The dominant template is **[Method/device] (Based/Using) [technique] for [application]**. Our title already follows it.
- "Low-cost" appears in only 1.7% of titles but in 7.6% of title+abstract text (139 letters).

### 2.2 Abstracts (n=1,620 with text)
- Length: median **157 words** (IQR 131–185, P90 213). By year: 2023: 152, 2024: 159, 2025: 160, 2026: 154.5. Ours has **189 words**, longer than 79% of published abstracts.
- Structure:
  - 67% open with a background or problem sentence that contains no "we/this letter/propose". Ours does this.
  - 78.5% then use an explicit contribution phrase ("this letter/we propose/present/report"). 47.5% literally say "this letter".
  - 27% close with an application or implication sentence ("enables", "suitable for", "potential").
- Quantitative content:
  - 62% state at least one number with a unit, and 37% a percentage.
  - 47% contain 4 or more numbers. Only **12.6% contain 10 or more**.
  - Ours contains **16 numerals**, putting it in the top ~10% for density.
- 27% make an explicit comparison ("outperforms", "compared with", "than conventional"). Ours makes a strong one (FTM versus three baselines), which is a strength.

### 2.3 References and authors
- Reference count (OpenAlex, n=1,735 with >0): median **16** (IQR 13–21, P10 10, P90 25). The median falls slightly each year: 2023: 18, 2024: 17, 2025: 16, 2026: 15.
- In the full-text sample (`.bbl`), the median is **20** (IQR 17–23, range 10–32).
- 35.9% of letters have 14 or fewer references. Ours has **14 cited references**, in the lower third of the venue.
- Topical subset (n=203): median 15 references, median abstract 155.5 words, median 4 authors.
- Authors: median **4** (IQR 3–5, P10 2). The letter's single author is at the venue's bottom ~3%. A TODO in the source already notes this.

### 2.4 Full-text structure (n=20 arXiv sources)
- Figures: median **4** (IQR 3–5, range 1–8). Tables: median **1** (IQR 0–3). Equations: median 3 (IQR 2–7).
- Body words (outside floats): median **~2,540** (IQR 2,300–2,740). Ours is **~1,870** by the same counter.
- Sections:
  - All 20 have 4–6 numbered sections in the pattern Introduction → Method/System → Experiments/Results → Conclusion.
  - Only 3 of 20 have a separate Related Work/Background section; related work lives inside the Introduction.
  - 5 of 20 have a section titled "Discussion" (usually "Results and Discussion").
- 10 of 20 use the words "contribution(s)", often as an itemized list at the end of the Introduction.
- **9 of 20 (45%) have a table that cites prior work**, typically titled "Comparison with existing/SOTA methods" or "Comparison with recent [device class] (2020–2025)". These are concentrated in method and hardware letters (HW-NAS, FBG interrogator, NFC tag, heartbeat estimation, anomalous-sound detection). Simulation and DOA letters do not have one.

### 2.5 Topics and keyword prevalence (titles+abstracts, n=1,829)
- Dominant OpenAlex subfields:
  - Electrical & Electronic Engineering: 405
  - Biomedical Engineering: 385
  - Aerospace: 102
  - Computer Networks: 76
  - Computer Vision: 61
- Top topics:
  - Sensor/energy-harvesting materials: 117
  - Gas sensing: 60
  - Vital-sign monitoring: 56
  - MEMS: 47
  - Indoor/outdoor localization: 38
- Term counts:

| Term | Title | Title+abstract |
|---|---|---|
| ML/deep learning/neural | 132 | 340 (18.6%) |
| camera/vision/image | 91 | 260 |
| wearable | 55 | 153 |
| low-cost | 29 | 139 (7.6%) |
| microcontroller/embedded | 16 | 97 |
| IoT | 36 | 92 |
| tracking | 34 | 80 |
| WSN | 14 | 27 |
| synchroni* | 3 | 23 (1.3%) |
| clock/timestamp/timing | 1 | 20 |
| UWB | 12 | 16 |
| Wi-Fi/802.11 | 8 | 12 |
| motion capture | 3 | 7 |
| ESP32 | 1 | 6 (0.3%) |
| FTM | 0 | 6 |

- No 2023–2026 letter does wireless clock synchronization for camera or sensor nodes. The nearest are:
  - FTM used for fingerprint site surveys (2023, 9 cites).
  - UWB two-way ranging "avoiding the need for synchronization" (2024, 15 cites).
  - Frequency/phase alignment of distributed arrays (2024).
  - Camera–LED trigger synchronization (2023).
  - Asynchronous multi-camera tracking that syncs in software (2025).
  - WildPose v2, which reports GPS-disciplined inter-sensor skew of ≤40 ms (2026).
- Our niche is novel for the venue but thinly populated, so reviewers may come from localization or WSN.

### 2.6 Citations (2023–2024 letters, n=964; median 5, P90 15)
- ML-flavoured letters: median 8 versus 4 for the rest.
- Quantitative abstracts versus not: median 5 and 5. No difference.
- "Low-cost" in the abstract: median 4 versus 5.
- 20 or more references: median 5 versus 5, mean 7.9 versus 6.4.
- Most-cited topical neighbours: ECG signal-quality CNN (34), UAV path for WSN data collection (28), TinyML low-cost air-quality device (27), multi-UWB-radar gesture recognition (22), hybrid TOA/AOA localization (20), UAV RSSI vs AoA comparison (20), 5G single-gNB positioning (20), stereo depth + SLAM (19), UWB TWR anchor selection (15), **Low-Cost Marker-Based Optical Motion Capture to Validate IMUs (14; directly relevant)**.
- Pattern among these: an explicit experimental comparison of alternatives (RSSI vs AoA, anchor policies) and a named low-cost platform.

## 3. Our manuscript compared with the venue

| Metric | Venue (median, IQR) | Ours | Status |
|---|---|---|---|
| Title words | 12 (10–14) | 14 | high edge |
| Abstract words | 157 (131–185) | 189 | above P75 |
| Numerals in abstract | ≥10 in only 12.6% | 16 | top ~10% |
| References | 16 OpenAlex / 20 full-text (IQR 17–23) | 14 | below median |
| Authors | 4 (3–5) | 1 | bottom ~3% |
| Figures | 4 (3–5) | 3 | slightly low |
| Tables | 1 (0–3) | 1 | typical |
| Equations | 3 (2–7) | 1 | low (fine for an applications letter) |
| SOTA comparison table citing prior work | 45% of full-text sample | none (prior figures only in Intro prose) | gap |
| Sections | 4–6, related work inside Intro | 6 (Intro, System, Method, Results, Discussion & Limitations, Conclusion) | typical |
| Contribution list | ~50% | yes, 3 items | typical |
| Body words | ~2,540 (2,300–2,740) | ~1,870 | low; floats take the space |

## 4. Recommendations (in priority order)

**R1. Add a compact comparison-with-prior-work table, and merge or trim to make room. (High priority.)**
- Evidence: 45% of full-text letters (9/20) have a table citing prior work, and nearly all of them are hardware or method letters like ours. The top-cited topical neighbours are explicit comparisons (UAV RSSI vs AoA, 20 cites; UWB anchor policies, 15). We currently put prior numbers ($\pm30$ µs RBS on ESP32, FPGA sub-µs) only in prose.
- Proposed columns: Work | Platform | Sync method | Timestamp layer | Measured how (external/internal) | Reported error | Extra hardware/cost.
- Proposed rows:
  - RBS on ESP32 [gundall2025], ±30 µs
  - FTM frequency transfer [ftmfreq2026]
  - FPGA Wi-Fi MAC [song2025], sub-µs, custom hardware
  - TSF/beacon [mahmood2014/2017]
  - NTP/RFC 5905 software
  - WildPose v2, GPS ≤40 ms (LSENS 2026)
  - This work: 1.7–1.9 µs worst, external LA, ESP32-S3 COTS
- This also makes the "external measurement" contribution visible at a glance.
- To stay within 4 pages, make Table I (per-record stats) narrower: drop the p95 column or the H1–H3 rows, or move them to the repository. Alternatively, fold the Fig. 2 box plot's information into the new table.

**R2. Cut the abstract to ~150–170 words and 6–8 numbers. (High priority.)**
- Evidence: the median is 157 words; ours (189) exceeds 79% of letters. Ours has 16 numerals against ≥10 in only 12.6% of abstracts. Quantitative abstracts get no citation advantage (median 5 vs 5).
- Keep the venue's dominant structure: problem (1 sentence) → "In this letter, we…" (47.5% use it) → method (1–2) → headline result with three baselines (1) → takeaway/application (1).
- Drop:
  - The 720-pair/99th-percentile sentence; keep the result in the body.
  - "180 pulse pairs" and the SD.
  - The 52 frames/s throughput, or reduce it to "while streaming centroids at ~50 frames/s".
- Keep 1.7 µs versus 182 µs / 55 ms / 187 ms, and the 50× output-path finding.

**R3. Raise the reference count from 14 to ~18–22, including 3–5 IEEE Sensors Letters papers. (High priority.)**
- Evidence: the venue median is 16 (OpenAlex) or 20 (full text, IQR 17–23); ours is in the bottom 36%. Citing in-venue neighbours also helps editors pick reviewers.
- Candidates from the corpus:
  - *A Low-Cost Marker-Based Optical Motion Capture System to Validate IMUs* (10.1109/LSENS.2023.3239360; 14 cites)
  - *Point Cloud-Based 3-D Tracking for Asynchronous and Uncalibrated Multicamera Systems* (10.1109/LSENS.2025.3590157)
  - *Ball Trajectory and Spin Analysis From Asynchronous Videos* (10.1109/LSENS.2025.3537116; syncs consumer cameras via epipolar geometry)
  - *WildPose v2* (10.1109/LSENS.2026.3680398; GPS time-stamping ≤40 ms skew)
  - *Synchronization of a New Light-Flashing Shield With an External-Triggered Camera* (10.1109/LSENS.2023.3300823; wired trigger baseline)
  - *Automated Site Survey… FTM* (10.1109/LSENS.2022.3233577)
- These also strengthen the gap statement: the venue's multi-camera work syncs in software, by GPS, or by wire.
- Cost: references are ~8 pt in two columns, so ~6 references take about 0.15 column. Pay for them with R2 and R5.

**R4. Title: shorten to 11–13 words and keep the device/method/metric template. (Medium priority.)**
- Evidence: the median is 12 words, and ours is at P75. 60% of titles use "Using/Based/via", 52% use "for [application]", and 41% contain an acronym. "Low-cost" is in only 1.7% of titles, so it is not a venue keyword. "Microsecond" is a strong metric word.
- Options:
  1. *Wi-Fi Fine Timing Measurement Synchronizes Low-Cost Infrared Tracking Cameras to Within 2 µs* (13 words; result-in-title, number present, as in 13.6% of titles)
  2. *Microsecond Clock Alignment of Wireless ESP32 Tracking Cameras Using Wi-Fi Fine Timing Measurement* (13 words)
  3. *Wireless Microsecond Synchronization of Low-Cost Infrared Tracking Cameras via IEEE 802.11 FTM* (12 words)
- Option 2 names the device, which almost no venue title does (ESP32 appears in 1 title), and matches the dominant "[X] Using [Y]" template. Option 1 is the most quantitative.
- Keep the current title if page space is the only concern; this item is low-risk either way.

**R5. Figure strategy: keep 3 figures plus 1–2 tables, and make every figure carry data. (Medium priority.)**
- Evidence: the median is 4 figures (IQR 3–5) and 1 table (IQR 0–3). We are at 3+1. Adding R1 gives 3+2, which is typical.
- Rather than add a fourth figure:
  - Turn Fig. 1 (system/setup schematic) into a combined panel (a) schematic and (b) photo of node + analyzer setup. Hardware letters in the sample routinely show the physical prototype, and a photo is the cheapest credibility gain for a "low-cost" claim.
  - If space is tight, Fig. 2 (source box plot) and Table I overlap. Keep the box plot and shrink Table I (see R1).
- Our body text (~1,870 words) is ~25% below the sample median (~2,540) because floats take space. Do not add prose; spend freed space on R1 and R3.

**R6. Name the contributions in the venue's own vocabulary. (Low priority.)**
- Evidence: "low-cost" appears in 139 abstracts, "microcontroller/embedded" in 97 and IoT in 92, while sync/clock appears in only ~40. The likely reviewer pools are localization (38 topic hits), WSN (27) and vision/camera (260).
- Use the term the reviewer pool searches for in the abstract or keywords: "wireless sensor network" or "IoT nodes" once, alongside "motion capture".
- Our keywords already include ESP32 and low-cost instrumentation; consider adding "wireless sensor networks", which is the 9th most frequent keyword at 25.

**R7. Fix the authorship field before submission. (Low priority.)**
- Evidence: the median is 4 authors and the P10 is 2. A single-author letter is rare (bottom ~3%).
- The existing TODO already flags adding supervisors. This is not a quality signal in itself, but it is unusual for the venue.

## 5. What does NOT need changing
- Section structure: our sections match the 4–6 section norm, related work sits inside the Introduction (17/20 do this), and the itemized contributions are there.
- A dedicated "Discussion & Limitations" section appears in only 5/20 but is defensible because it scopes the claims. Merging it into Results would save ~2 lines if needed.
- Our abstract already opens with the problem (as 67% do) and makes an explicit quantitative comparison (as only 27% do). Both are strengths; R2 trims the abstract without restructuring it.
