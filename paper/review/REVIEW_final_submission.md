# REVIEW_final_submission — final pre-submission referee pass

Manuscript: `paper/main.tex` (203 lines) → `/home/rpw/.hermes/cache/scratch/paper-out/main.pdf`
(4 pages, letter, built 2026-10-19 13:36). Macros: `paper/figures/numbers.tex`. Data:
`ftm-camera-timesync-dataset/campaign-2026-10-17/*.stats.json`. Earlier rounds read:
`REVIEW_rev12_R1/R2/R4/R5`, `REVIEW_ARMSPLIT(_R2)`, `REVIEW_ARMLEN`, `REVIEW_WALK`,
`REVIEW_fpsceil(_R2)`. Items closed there are not re-raised unless the PDF still shows them.

Every replacement below is **equal or shorter** than the text it replaces (character count given).

---

## BLOCKERS

### 1. BLOCKER — Conclusion states the capture result as a bare cross-camera fact, contradicting §IV and Limitations

**Location:** §VI Conclusion (`main.tex:189`), PDF p. 4 col. 1.

> Current: `and a timer-started trigger with a latched frame-start stamp brought the cross-camera trigger-to-frame-start spread to \HwJitMed\us{}.`

§IV says `they measure delay consistency, not cross-camera alignment` and `cross-camera skew was not
measured`, and §V repeats it. The abstract carries the qualifier (`in each camera's own clock
estimate`). The conclusion does not, so the paper's last word on the capture layer is the one claim
the data cannot support. This exact defect was raised as R1/E1 and recorded CLOSED in
`REVIEW_rev12_R5.md` with the qualifier restored — it has since been lost in a rewrite. A referee who
reads only the abstract and conclusion sees an unmeasured cross-camera number.

**Replacement (134 → 128 chars):**

```
and a timer-started trigger with a latched stamp held the delay-removed capture spread to \HwJitMed\us{}, each in its own clock.
```

### 2. BLOCKER — Undefined abbreviation `RMS` in the abstract (IEEE Sensors Letters abstract rule)

**Location:** Abstract (`main.tex:31`), PDF p. 1.

> Current: `Lengths inside one robot arm's reach were measured to \LenRms\,mm RMS against its encoders. On a robot arm, a moving marker's shape held to \DynHiPn\,mm (95th percentile) above 500\,mm/s.`

The abstract must contain no undefined abbreviations. `RMS` is never expanded anywhere in the paper
(it also appears bare at `main.tex:181` and `:189`). Secondary defect in the same two sentences:
`one robot arm's reach` and `On a robot arm` name the same Dobot twice, which costs words the page
budget needs. Expanding on first use here also licenses the bare `RMS` later in §IV and §VI.

**Replacement (187 → 176 chars):**

```
Lengths inside one robot arm's reach matched its encoders to \LenRms\,mm root mean square (RMS). Above 500\,mm/s a moving marker's shape held to \DynHiPn\,mm (95th percentile).
```

---

## SHOULD

### 3. SHOULD — `MCPWM` first appears in the Table 2 title, one column before it is defined

**Location:** Table 2 caption (`main.tex:89`), PDF p. 2 col. 0 top; the expansion
`motor-control pulse-width modulator (MCPWM)` sits in §II-D, PDF p. 2 col. 1.

> Current: `Follower-Minus-Reference GPIO Offset per 60-s Record (MCPWM Output, Three Followers Pooled, No Outliers Removed), in \textmu s`

In PDF reading order the table title is first. The table title does not need the peripheral's name —
§III already says `All run from one firmware image through the same MCPWM output (1-MHz timer)`,
which is where the fact belongs.

**Replacement (126 → 124 chars):**

```
Follower-Minus-Reference GPIO Offset per 60-s Record (One Timer Output, Three Followers Pooled, No Outliers Removed), \textmu s
```

### 4. SHOULD — `WLAN` is never defined

**Location:** §I Introduction (`main.tex:43`), PDF p. 1 col. 0.

> Current: `is a \mbox{1-\us{}} beacon counter used by several WLAN schemes \cite{ieee80211,mahmood2017,mahmood2017survey}.`

`WLAN` appears only this once in body text, so expanding it costs nothing and defining it as an
acronym would be waste.

**Replacement (63 → 63 chars, for the quoted span):**

```
is a \mbox{1-\us{}} beacon counter used by wireless LAN schemes
```

### 5. SHOULD — `initiator` and `follower` are never linked, so Table 2 and the abstract use an undefined term

**Location:** §II-B FTM clock model (`main.tex:79`), PDF p. 1 col. 1.

> Current: `One node is the FTM responder and opens a radio-only auxiliary AP on the hotspot's channel. The other nodes are initiators.`

`follower` carries the paper's headline statistic (abstract, Table 1, Table 2 title, §III, §VI) but
is introduced nowhere. `initiator` is used once, here. One clause joins them.

**Replacement (123 → 121 chars):**

```
One node is the FTM responder, the reference, on a radio-only auxiliary AP. The other three are initiators, or followers.
```

### 6. SHOULD — §V opens with a three-way `and` that reads as two items, not three

**Location:** §V Limitations (`main.tex:186`), PDF p. 4 col. 1.

> Current: `Exposure timing and length and cross-camera skew on the capture build were not measured.`

`Exposure timing and length` parses as one noun phrase joined to the skew item, so a reader counts
two limitations where there are three. `exposure timing` is also vaguer than the actual gap, which
§II-E names precisely (`set by the exposure (not recorded per run)`).

**Replacement (88 → 86 chars):**

```
Exposure start and length, and cross-camera skew on the capture build, are unmeasured.
```

### 7. SHOULD — dangling participle in the walked-calibrator sentence

**Location:** §IV, 3-D length accuracy (`main.tex:181`), PDF p. 4 col. 0.

> Current: `This frame sets the scale, so walked along \WalkSpan\,m it only shows spread, its sides held to \WalkRms\,mm RMS (\WalkIn\,mm near the path middle).`

`walked along 1.4–1.5 m it only shows spread` attaches the participle to `it` (the frame) through a
clause that has no subject for it, so the sentence reads as if the spread was walked. The
spread-only framing itself is correct and must stay.

**Replacement (148 → 133 chars):**

```
This frame sets the scale, so walking it along \WalkSpan\,m shows spread only, its sides held to \WalkRms\,mm (\WalkIn\,mm mid-path).
```

### 8. SHOULD — dangling modifier in the Motion paragraph

**Location:** §IV, Motion (`main.tex:183`), PDF p. 4 col. 0.

> Current: `In sweeps up to \DynVmax\,mm/s, reconstructed offline from the recorded centroids, the six inter-LED`

The participle sits next to `sweeps`, so it reads as if the sweeps were reconstructed. The
tracks were.

**Replacement (100 → 96 chars, for the quoted span):**

```
In sweeps up to \DynVmax\,mm/s, reconstructed offline from recorded centroids, the six inter-LED
```

### 9. SHOULD — "Rate ceiling" opens with its caveat instead of its point

**Location:** §IV, Rate ceiling (`main.tex:172`), PDF p. 4 col. 1.

> Current: `In one 60-s run per rate, all cameras ran at $\geq$\CeilCamLo{} frames/s at \CeilFps{} frames/s`

Every other bolded paragraph in §III and §IV opens with its result. This one opens with `In one
60-s run per rate`, which is the sample-size disclaimer. Moving it to the parenthesis keeps the
disclaimer visible and restores the house pattern.

**Replacement (95 → 85 chars, for the quoted span; append `, one 60-s run per rate` inside the existing closing parenthesis):**

```
All cameras ran at $\geq$\CeilCamLo{} frames/s at \CeilFps{} frames/s in one 60-s run
```

### 10. SHOULD — `\HwDelayRange` is printed to one decimal beside the integer it explains

**Location:** §IV, Hardware vs software path (`main.tex:159`), PDF p. 4 col. 0.

> Current: `The raw hardware spread of \HwSpMed\us{} is almost all the fixed delay difference between cameras (\HwDelayRange\us{}), which followed their exposure settings.`

`\HwSpMed` renders `538` and `\HwDelayRange` renders `538.0` — the same quantity printed to two
different precisions one clause apart, which reads as two measurements that nearly agree. They are
not nearly equal, they are the same number (max−min of the per-camera medians, 1178.857−640.857 µs).
`which followed` also overstates: the delays are *ordered by* exposure, which is what
`make_figures.py` asserts, not a functional dependence.

**Replacement (159 → 123 chars):**

```
The raw hardware spread of \HwSpMed\us{} is the fixed delay difference between cameras, ordered by their exposure settings.
```

---

## NIT

### 11. NIT — `PSRAM` and `IR` undefined

**Location:** §II-A Camera node (`main.tex:76`), PDF p. 1 col. 1.

> Current: `Each node is an ESP32-S3 (240\,MHz, 8\,MB PSRAM) with an OV5640 sensor behind an 850-nm IR-pass filter.`

Neither acronym is expanded anywhere. The exact memory technology carries no weight in a timing
letter, and the paper otherwise spells `infrared` (title, abstract, §VI).

**Replacement (103 → 98 chars):**

```
Each node is an ESP32-S3 (240\,MHz, 8\,MB of RAM) with an OV5640 behind an 850-nm infrared filter.
```

### 12. NIT — `CAD` undefined in the Fig. 5 caption

**Location:** Fig. 5 caption (`main.tex:177`), PDF p. 3 col. 1.

> Current: `(b) Marker (CAD) and calibrator, top view to scale, LEDs red.`

**Replacement (61 → 55 chars):**

```
(b) Marker and calibrator, top view to scale, LEDs red.
```

### 13. NIT — `SD` used in Table 1 before §III defines it

**Location:** Table 1, last row (`main.tex:62`), PDF p. 1 col. 1; definition at `main.tex:127`
(`standard deviation (SD)`), PDF p. 2 col. 1.

The table row reads `SD 0.60--0.67 µs`. Cheapest repair is in the Table 1 footnote, which already
carries the glossary and has room on its last line. Append to the existing `$^d$` note
(`+13 chars` inside a footnote that is not at a line boundary — verify the PDF still breaks at four
lines after the edit; if it does not, drop finding 13 rather than spending a line on it).

**Replacement for the `$^d$` note tail (`1-\textmu s output ticks.` → `1-\textmu s ticks. SD = standard deviation.`), net +18 chars inside a scriptsize parbox:**

```
$^d$Cameras idle, earlier firmware, 1-\textmu s ticks. SD = standard deviation.
```

### 14. NIT — `node` and `camera` name the same clock estimate in adjacent places

**Location:** Table 3 caption (`main.tex:141`) says `Each Node's Own FTM Clock Estimate`; the
abstract (`main.tex:31`) says `in each camera's own clock estimate`; §IV says `each in its own clock
estimate`. The device is one thing. The paper's own convention is `node` for the ESP32-S3 and
`camera` for the imaging path, so the clock estimate is the node's. Lowest-cost fix is the abstract.

**Replacement (within `main.tex:31`, 38 → 36 chars):**

```
in each node's own clock estimate
```

### 15. NIT — `Live FTM and FTM holdover gave offsets far below the software-stamped sources`

**Location:** §III, Five clock sources (`main.tex:129`). `sources` repeats the paragraph's own
bolded lead-in two words earlier. Minor.

**Replacement (77 → 74 chars):**

```
Live FTM and FTM holdover gave offsets far below the software-stamped ones
```

---

## Verified OK

**Numbers (macro ↔ dataset ↔ abstract ↔ body ↔ caption ↔ table), all re-derived from the JSON, not from earlier reviews:**

- Clock layer. `\LiveFourSdLo/Hi` 0.60/0.67 and `\LiveFourMaxLo/Hi` 1.56/1.94 agree across the
  abstract, Table 1 last row, §III Repeatability, and the four Live-FTM rows of
  `figures/table_records.tex` (C1 0.67/1.69, H1 0.64/1.56, H2 0.60/1.62, H3 0.60/1.94).
  `\HoldSdLo/Hi` 0.63/0.77 and `\HoldMax` 1.94 match the two holdover rows. `\LoadSD` 0.89 and
  `\LoadMax` 2.75 match row L. `\LiveN` 180 and `\TsfN` 358 (179+179) match the table's `n` column.
- `\QuantDiffSd` 0.41 = √(2/12) = 0.4082, correct to two places. `\MacWrapMin` 71.6 =
  4294.967296 s / 60. The 48-bit picosecond wrap of 281.47 s = 2⁴⁸ ps. All three are right.
- Capture layer. `tracking_ab.stats.json`: hw `jitter_fixed_removed_us` median 1.4286 → `\HwJitMed`
  1.4, p95 2.857 → 2.9; sw 13.714 → 14, p95 197.75 → 198; hw `spread_us` median 538.0 / p95 540.0,
  sw 540.0 / 573.0; `per_camera_offset_from_slot_us` hw 640.86–1178.86 → 641–1179, sw
  1228.43–1766.57 → 1228–1767; `full_yield` 1.0 / 0.99556 → 100.0 / 99.6. Table 3, §IV and the
  abstract all carry these unchanged.
- Row readout. `capture.stats.json` hw: `row_period_ns` 25750 → 25.75 µs, `C_full_frame_row_span_us`
  12360 → 12.36 ms, `C_marker_row_time_us` median 3196.2 → 3.2 ms, half of it → 1.6 ms,
  `duration_s` 111.907 → 112 s. Abstract's 1.6 ms matches §IV's 1.6 ms.
- Latency. `campaign.stats.json` latency/35: e2e median 29.121 → 29.1 ms (`\EeHostMed`), p95 60.616;
  +0.1 ms solve → pose 29.2 / 60.7 ms, which is what §IV and Fig. 4's caption print. Frame period
  28.6 ms matches 1/35 s. The `about one frame period` claim holds.
- 3-D. `arm-length.stats.json`: rms 2.3321 → 2.3 mm, rel 1.3308 → 1.3 %, scale −0.0447±0.2561 →
  −0.04±0.26 %, poses 45 of 84 attempted, lengths 19.57–469.35 → 20–469 mm, 990 pairs. Marker
  73–203 mm, 4 LEDs. Dynamic 0.5/1.6 mm overall and 0.4/1.6 mm above 500 mm/s with max 4.5 mm.
  Abstract's 1.6 mm = `\DynHiPn`, correctly the high-speed p95 and not the overall one.
- Rate ceiling 39.5 / 40 / 98.4 % / 80 % at 44 frames/s, all guarded by a live assert in
  `make_figures.py:567`.
- Units are consistent throughout: µs for both timing layers, ms for row offset and latency, mm and
  mm/s for 3-D. No unit appears without its quantity.

**Claims within data:**

- No optical exposure alignment claim anywhere. §II-E states the slope is bounded by `t_row/2` to
  `t_row` and `not recorded per run`, and §V lists exposure as unmeasured.
- No MCPWM-versus-GPTimer ranking. The backend paragraph compares `esp_timer` / FreeRTOS / GPTimer
  on one build with only the backend changed, and closes with the right lesson (`A source comparison
  must therefore fix the output path`). The clock records all use the one MCPWM output, so the two
  are never put in competition.
- Accuracy is bounded to the Dobot only. §IV names the encoders as the reference and §V says
  `The arm reference rests on the arm's own kinematic accuracy`.
- Calibrator walk is spread-only (`it only shows spread`, with the reason — the frame sets the
  scale — stated immediately before it).
- Cross-camera skew on the capture build is denied three times (§IV twice, §V once). Only the
  conclusion breaks this, which is finding 1.
- The A/B is labelled a single paired run in Table 3's note, in §IV's opening, and in §V.
- The wrap fault is described as a fixed bug (`a since-fixed counter-wrap bug`).
- No prices, no cost figures, no vendor economics. `low-cost` appears in the title and intro as a
  system class, not as a number.
- §III's ratio paragraph self-limits correctly (`The read paths differ, so these ratios are not the
  time source alone`) and the holdover-vs-live comparison refuses the easy win (`this does not show
  the gain of live updating`).
- §IV's Motion paragraph refuses the sync claim (`A common time shift leaves distances unchanged, so
  this does not bound synchronization error`).

**IEEE Sensors Letters compliance:**

- 4 pages including references (`pdfinfo` Pages: 4). Column 0 of p. 4 ends at y 749.2 of 792, so the
  budget is genuinely full — every replacement above is sized accordingly.
- Abstract 211 words (150–250 ✓), no citations, single paragraph.
- Figure and table order verified mechanically: `python3 check_float_order.py main.pdf` → `float
  order OK`. Every float's caption precedes its first mention in reading order (Fig. 1 p1y676 before
  p2; Fig. 2 p2c0y414 before p2c1y718; Fig. 3 p2c1y140 before y294; Fig. 4 p3c1y173 before y586;
  Fig. 5 p3c1y375 before y730; Table 1 p1c1y342 before y541; Table 2 p2c0y64 before p2c1y718;
  Table 3 p3c0y64 before y706). Numbering is sequential in both series.
- All 27 `refs.bib` entries carry a DOI (in `note`, which IEEEtran prints), a venue, and a year;
  pages are present on all but `rfc5905`, `ieee80211`, `ieee8021as` and `fts`, where a page range
  does not exist (RFC, two standards, a GitHub repository). `fts` correctly pins commit `5d6ea2b`
  and an access date. The rendered reference list on p. 4 shows every DOI.
- Figure fonts: `make_figures.py` sets `font.size` 8 and `FSMIN = 7.1`, and every figure PDF is
  exactly 252 pt wide, which equals `\columnwidth` (21 pc), so the graphics are placed at 1:1 with
  no down-scaling. Minimum rendered size is 7.1 pt ≥ 7 pt. Fonts are embedded and subsetted
  (STIXGeneral, Type 42) in all five figures.
- Author block, both affiliations, corresponding-author `\thanks`, `\IEEELSENSarticlesubject{Sensor
  Applications}` and the `IEEEkeywords` index-terms block are all present and render on p. 1.
- Acronyms defined at first use: FTM, GPS, NTP, UDP, AP, TSF, PTP, MAC, FPGA, OS, FREX, I²C, VSYNC,
  MCPWM, VGA, SD, p95, GPIO, LA, RBIS, SW/HW, n.s. The exceptions are findings 3, 4, 11, 12 and 13.

**Style:**

- Zero semicolons in prose (the two in the file are inside `%` comments).
- Colons in prose: three, all structural (the title, the §III heading, `arrows: optical axes` in a
  caption). Near-zero, as required.
- Paragraph openers carry their point in every bolded paragraph except `Rate ceiling` (finding 9).
- Good-before-bad order holds: §IV opens with the hardware-path win before the caveats, §VI gives
  the four measured results then the two unmeasured ones, and the last sentence is the
  measured-before-missing close.
- The conclusion covers all three result families — clock timing (0.60–0.67 µs SD), capture timing
  (1.4 µs delay-removed spread), latency (29.2 ms to pose) and 3-D length (2.3 mm RMS over
  20–469 mm) — and ends on what remains to be measured.
- Hyphenation is consistent: `frame-start`, `cross-camera`, `delay-removed`, `trigger-to-frame-start`,
  `follower-to-reference`, `time-outs`, `on-board`, `low-cost`. No mixed forms found.
- No dangling `\ref`, no undefined macro, no `??` in the PDF.

---

Findings 1 and 2 are the only ones that must land before submission. 3–10 are cheap and all fit the
page. 11–15 are discretionary.

VERDICT: FIX (2 blockers)
