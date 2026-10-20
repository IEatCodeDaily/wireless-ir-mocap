# REVIEW_final_submission_R2 — round-2 referee pass (submission day)

Scope: (1) status of each of the 15 round-1 findings against the built PDF, (2) regression check on
every applied edit, (3) whole-PDF skim for submission-day embarrassment.

Artifacts read: `paper/main.tex` (current) vs `main.pre-final.tex` (pre-fix, `diff -u`),
`/home/rpw/.hermes/cache/scratch/paper-out/main.pdf` (4 pages, letter, built 2026-10-20 08:32),
`log.txt`, `figures/numbers.tex`, `make_figures.py`, and the dataset at
`/mnt/e/Projects/ftm-camera-timesync-dataset/campaign-2026-10-17/`.

Page budget confirmed full: p. 4 col. 0 ends at y 742.9, col. 1 at y 749.2 of 792. **Every
replacement below is equal or shorter than what it replaces** (character counts given, macros counted
as source text).

---

## 1. Round-1 findings: CLOSED / OPEN

| # | Sev (R1) | Status | Evidence in the PDF |
|---|---|---|---|
| 1 | BLOCKER | **CLOSED** | p. 4 col. 0, §VI: "a timer-started trigger with a latched stamp held the delay-removed capture spread to 1.4 µs, each in its own clock." The bare cross-camera claim is gone; the qualifier is back. See 2.1 for a wording nit. |
| 2 | BLOCKER | **CLOSED** | p. 1 abstract: "matched its encoders to 2.3 mm root mean square (RMS)." RMS is now defined at first use, which licenses the bare `RMS` at §IV and §VI. Abstract is 208 words (150–250 ✓), still one paragraph, no citations. |
| 3 | SHOULD | **CLOSED** | p. 2 Table 2 title: "(One Timer Output, Three Followers Pooled, No Outliers Removed)". MCPWM no longer precedes its §II-D definition. Consistent with §III "the same MCPWM output (1-MHz timer)" and Table 1 note *d* "1-µs output ticks". |
| 4 | SHOULD | **OPEN (partially applied)** | The edit fixed only the first of two occurrences. p. 1 col. 0 still reads "needs timestamps that **WLAN** hardware rarely provides [14]", two sentences after "used by wireless LAN schemes". WLAN is still undefined in the PDF. See finding B1. |
| 5 | SHOULD | **CLOSED, with a fact lost** | p. 2 col. 0: "One node is the FTM responder, the reference, on a radio-only auxiliary AP. The other three are initiators, or followers." initiator↔follower is now linked. But the edit silently deleted "on the hotspot's channel". See finding M1. |
| 6 | SHOULD | **CLOSED** | p. 4 col. 0, §V: "Exposure start and length, and cross-camera skew on the capture build, are unmeasured." Three items now parse as three. |
| 7 | SHOULD | **CLOSED** | p. 4 col. 0: "so walking it along 1.4–1.5 m shows spread only, its sides held to 2.4 mm RMS (1.4 mm mid-path)." Participle now attaches to a real subject. The spread-only framing survives. |
| 8 | SHOULD | **CLOSED** | p. 4 col. 0: "In sweeps up to 712 mm/s, reconstructed offline from recorded centroids". |
| 9 | SHOULD | **CLOSED** | p. 3 col. 1: "All cameras ran at ≥39.5 frames/s at 40 frames/s (98.4 % of slots complete, 80 % at 44 frames/s, one 60-s run per rate)." Result first, disclaimer retained inside the parenthesis. House pattern restored. |
| 10 | SHOULD | **CLOSED** | p. 3 col. 1: "The raw hardware spread of 538 µs is the fixed delay difference between cameras, ordered by their exposure settings." The 538/538.0 double precision is gone and "ordered by" matches what `make_figures.py` actually asserts (the `EXPO` ordering check against `tune-before.txt`). `\HwDelayRange` is now an unused macro — harmless, no warning, no action needed. |
| 11 | NIT | **OPEN (applied, but introduces an error, and IR survives elsewhere)** | p. 1 col. 1: "an OV5640 behind an 850-nm **infrared filter**". This is now ambiguous in the wrong direction (see blocker B2). Separately, `IR` is still undefined at p. 4 col. 0, "three sanded 5-mm **IR** LEDs", so the acronym the finding targeted is still bare in the PDF. |
| 12 | NIT | **CLOSED** | p. 3 Fig. 5 caption: "(b) Marker and calibrator, top view to scale, LEDs red." |
| 13 | NIT | **OPEN — correctly dropped, accept as-is** | Table 1 note *d* still reads "1-µs output ticks" with no SD gloss, so `SD 0.60–0.67 µs` in Table 1 (p. 1) precedes the definition in §III (p. 2). The orchestrator's reason is sound and I verify the constraint: the note is a 4-line `scriptsize parbox` and the addition pushed Fig. 5 to p. 5. I found no equal-or-shorter variant that adds the gloss without deleting the 1-µs quantization fact, which is load-bearing for §III Repeatability. **Leave it.** SD is near-universal, is defined on the next page, and no Sensors Letters reviewer will stop on it. Trading Fig. 5's placement for it would be a bad deal. |
| 14 | NIT | **CLOSED** | p. 1 abstract: "was 1.4 µs in each node's own clock estimate". Now agrees with Table 3's caption "Each Node's Own FTM Clock Estimate". |
| 15 | NIT | **CLOSED** | p. 2 col. 1: "gave offsets far below the software-stamped ones". |

**Tally: 11 closed, 1 closed-with-collateral (5), 2 open from partial application (4, 11), 1 open by
justified decision (13).**

---

## 2. Regression check on the applied edits

Every changed line was re-read in the PDF for grammar, meaning drift, over-claim, and
newly-orphaned abbreviations. Compile is clean: **0 overfull boxes**, no `??`, no undefined
reference, citations run [1]–[27] with no gaps. The underfull-hbox warnings at `main.tex:105`,
`main.tex:193` and two in `main.bbl` are unchanged from the pre-fix build — none of them is in edited
text, and none is visible as a stretched line.

### 2.1 Checks that passed

- **Finding 2 (abstract).** Merging the two robot-arm sentences did not drop a qualifier. "Above
  500 mm/s a moving marker's shape held to 1.6 mm (95th percentile)" still binds 1.6 mm to the
  high-speed p95 (`\DynHiPn`), not the overall one — the robot-arm context carries over from the
  previous sentence. Word count fell 211 → 208, still inside the 150–250 band.
- **Finding 9 (rate ceiling).** Moving "one 60-s run per rate" into the parenthesis did not weaken
  the disclaimer; it still sits in the same sentence as both percentages, so neither number can be
  read as multi-run.
- **Finding 10.** Deleting "almost all" strengthens the claim from approximate to identity. I
  checked the data: median hardware spread is 538.0 µs and the per-camera delay range is
  1178.857 − 640.857 = 538.0 µs. The identity holds exactly at the median, which is the statistic the
  sentence quotes. Supported.
- **Finding 1 (conclusion).** "each in its own clock" is terser than the abstract's "each node's own
  clock estimate" but says the same thing and contradicts nothing in §IV or §V. **Not worth the
  risk**: the two obvious repairs ("…own clock estimate", "…own estimate") both grow the line by
  9–10 chars in a column with ~6 pt of slack. Leave it.
- **Finding 11, memory.** "8 MB of RAM" is accurate for the ESP32-S3 module and loses nothing a
  timing letter needs. Dropping "sensor" after OV5640 is fine — the part number identifies it.
- **Finding 5.** "initiators, or followers" is grammatical and does the linking job.
- **No new orphan abbreviations.** The edits removed MCPWM from Table 2's title, CAD from Fig. 5,
  and PSRAM from §II-A, and defined RMS in the abstract. Nothing that was defined has become
  undefined. MCPWM is still expanded at §II-D before its §III use.

### 2.2 Regressions introduced by the applied edits

**B2 (blocker) and M1 (major) below are both caused by this round's edits.**

---

## 3. Findings

### B1. BLOCKER — `WLAN` is still undefined in the PDF (finding 4 only half applied)

**Location:** §I (`main.tex:43`), PDF p. 1 col. 0.

> Current: `The Precision Time Protocol (PTP) needs timestamps that WLAN hardware rarely provides \cite{ptpwlan2009}.`

The edit expanded the first `WLAN` but left the second in the very next sentence. The paper now
spells it out once and then uses the undefined acronym anyway, which is worse than either consistent
choice and is exactly the abstract/body acronym rule a Sensors Letters desk check flags.

**Replacement (105 → 105 chars, exactly equal):**

```
The Precision Time Protocol (PTP) needs timestamps that such hardware rarely provides \cite{ptpwlan2009}.
```

"such hardware" refers to the "wireless LAN schemes" named one sentence earlier, so the sentence is
self-contained.

### B2. BLOCKER — "850-nm infrared filter" now reads as the opposite component (regression from finding 11)

**Location:** §II-A (`main.tex:76`), PDF p. 1 col. 1.

> Current: `with an OV5640 behind an 850-nm infrared filter.`
> Was: `with an OV5640 sensor behind an 850-nm IR-pass filter.`

`IR-pass` was unambiguous. **"Infrared filter" on a camera conventionally means an IR-*cut* filter** —
the part that *blocks* infrared, which is the standard OV5640 module component and the exact opposite
of what this system needs. In an infrared-tracking letter, describing the optics as an "infrared
filter" invites a reviewer to conclude the authors have the wrong part or are writing loosely about
their own hardware. The round-1 finding only asked that `IR` be expanded; it did not ask for the
`-pass` sense to be deleted.

**Replacement (48 → 48 chars for the quoted span, exactly equal, and `IR` stays expanded):**

```
with an OV5640 behind an 850-nm bandpass filter.
```

An 850-nm bandpass filter is unambiguous, is what the hardware is, and keeps the acronym gone.

### B3. BLOCKER — the same recording is given two different durations on one page

**Location:** §IV Row-readout offset (`main.tex:161`), PDF p. 3 col. 1, against §IV's opening
(`main.tex:157`) and Table 3's note, both PDF p. 3.

> p. 3 col. 0: `one paired run of two consecutive 90-s tracking recordings`
> p. 3 Table 3 note: `Single paired run, 90 s per path.`
> p. 3 col. 1: `Over the full 112-s hardware-path recording, the per-marker row offset had a median of 3.2 ms.`

Both numbers describe **the same file**. I traced it: `\AbDur` = 90 comes from
`ab/tracking-hw.json`'s `"dur": 90.0`, the *commanded* capture duration, while `\RowDur` = 112 comes
from `capture.stats.json`'s `duration_s` = 111.907, the *recorded span* of `ab/tracking-hw.mcap` —
the same recording, including pre- and post-roll. The paper never says this, so a reader on page 3
sees "90 s per path" and "the full 112-s hardware-path recording" within one column of each other
and concludes either that there is an undeclared third recording or that one number is wrong.
This is pre-existing, not a product of this round's edits, but it is the single most likely thing on
these four pages to draw a reviewer comment, and it is free to fix.

**Replacement (105 → 95 chars, 10 shorter):**

```
Over the full hardware-path recording, the per-marker row offset had a median of \RowMedMs\,ms.
```

Dropping the duration removes the contradiction and loses nothing: the recording is already
identified as the hardware path of the single paired run, whose length is stated twice on the same
page. (`\RowDur` then goes unused, like `\HwDelayRange` — harmless.)

---

### M1. MAJOR — the finding-5 edit silently deleted "on the hotspot's channel"

**Location:** §II-B (`main.tex:79`), PDF p. 2 col. 0.

> Current: `One node is the FTM responder, the reference, on a radio-only auxiliary AP. The other three are initiators, or followers.`
> Was: `...and opens a radio-only auxiliary AP on the hotspot's channel.`

Co-channel operation is a real design constraint, not decoration: it is why the nodes can run FTM
sessions without leaving the hotspot's channel, and it is the detail a reader needs to reproduce the
setup. The round-1 finding asked only that initiator and follower be linked. Both facts fit.

**Replacement (121 → 120 chars, 1 shorter):**

```
One node is the FTM responder on a radio-only AP on the hotspot's channel. The other three initiators are the followers.
```

"the reference" is droppable here because Fig. 1's caption already says "The responder (reference) is
node 2 in the GPIO tests" and §III repeats "the responder (node 2) is the reference".

### m1. MINOR — `IR` survives at §IV, so finding 11's acronym is still undefined in the PDF

**Location:** §IV 3-D length accuracy (`main.tex:181`), PDF p. 4 col. 0.

> Current: `A static frame of three sanded 5-mm IR LEDs (\WalkSideA{} by \WalkSideB\,mm triangle, caliper-checked)`

**Replacement (102 → 99 chars, 3 shorter):**

```
A static frame of three sanded 5-mm infrared LEDs (\WalkSideA{} by \WalkSideB\,mm, caliper-checked)
```

"triangle" is redundant with "frame of three ... LEDs" and two side lengths, which buys the expansion
and still comes out shorter. Fix this together with B2 or neither — expanding one `IR` and leaving
the other is the B1 mistake again.

---

## 4. Verified OK (whole-PDF skim)

- **Build.** 4 pages, letter, `Pages: 4` per `pdfinfo`. 0 overfull boxes. No `??`, no `[?]`, no
  dangling `\ref`, no undefined macro. Citations [1]–[27] complete and sequential, every entry on
  p. 4 carries a DOI.
- **Numbers re-checked against the dataset, not against round 1.** `capture.stats.json`:
  `row_period_ns` 25750 → 25.75 µs, `C_full_frame_row_span_us` 12360 → 12.36 ms,
  `C_marker_row_time_us` median 3196.2 → 3.2 ms, half → 1.6 ms (abstract and §IV agree).
  `ab/tracking_ab.stats.json`: hw `full_yield` 1.0 → 100.0 %, sw 0.99556 → 99.6 %, per-camera fps
  all ≈35. Table 3's 641–1179 / 1228–1767, 538/540, 540/573, 1.4/2.9, 14/198 all match.
  `\QuantDiffSd` 0.41 = √(2/12). Rate ceiling 39.5 / 40 / 98.4 % / 80 % / 44 are assert-guarded in
  `make_figures.py`. Macro values in `figures/numbers.tex` match every rendered figure I spot-checked.
- **Claim discipline survived the edits.** Cross-camera skew is still denied in §IV twice and §V once,
  and the conclusion no longer contradicts them. §IV's Motion paragraph still refuses the sync claim.
  §III's ratio paragraph still self-limits ("these ratios are not the time source alone"). Accuracy
  is still bounded to the Dobot's own kinematics. The calibrator walk is still spread-only.
- **Structure.** Author block, both affiliations, corresponding-author `\thanks`,
  `\IEEELSENSarticlesubject{Sensor Applications}` and the index terms all render on p. 1. Float
  order and numbering are sequential; every caption precedes its first mention.
- **Style.** No semicolons in prose. Every bolded paragraph now opens with its result. Hyphenation
  consistent (`frame-start`, `cross-camera`, `delay-removed`, `follower-to-reference`).
- **Consciously not raised.** `p95` first appears in Table 2 (p. 2 col. 0) a column before §III
  defines it, the same class of issue as finding 13. Same verdict: leave it. `p95` is standard, the
  definition is close, and the page has no room to spend on it.

---

## 5. What to do before submitting

Four edits, all equal or shorter than the text they replace, none touching a float:

1. **B1** — `WLAN` → `such` (§I, exactly equal, zero reflow risk).
2. **B2** — `infrared filter` → `bandpass filter` (§II-A, exactly equal, zero reflow risk).
3. **B3** — delete `\RowDur-s` from the Row-readout sentence (§IV, 10 shorter).
4. **M1** — restore `on the hotspot's channel` (§II-B, 1 shorter).

m1 is optional but should ride with B2 if taken. After applying, rebuild once and confirm
`pdfinfo` still reports 4 pages and Fig. 5 is still on p. 3 — B3 and M1 shorten text, so the risk is
a float moving *earlier*, not a fifth page.

B1 and B2 are both acronym/terminology defects that this round's own edits created or half-created,
and B3 is a self-contradiction on a single page. None is a science problem — the measurements,
statistics and claim discipline are sound and all 15 round-1 findings were either fixed or
defensibly declined. But all three are the kind of thing a referee circles in the first five minutes,
and all three cost nothing to fix.

VERDICT: FIX (3 blockers)
