# Writing review — rev12-final-v3

Scope: prose only. Figure drawings, float placement and spacing are not judged.
Every replacement below is copy-paste exact against `paper/main.tex` (210 lines, read at this revision). No number is changed, no macro is replaced by a literal, no caveat is dropped.

House rules checked against the current text: 4 semicolons exist only in LaTeX syntax (none in prose), prose colons appear only in the title and the `\thanks` field, so neither rule is violated by the current draft and no edit below adds either.

---

## Top 10 edits

### 1. Abstract — order of the two measurement campaigns
**Location:** Abstract, "With a hardware-timer trigger…"
**Current:**
```
With a hardware-timer trigger and a hardware-latched frame-start stamp, the cross-camera spread of trigger-to-frame-start delays, after removing each camera's median delay, was \HwJitMed\us{} in each camera's own clock estimate (median, one \AbDur-s recording per path). Software triggering and stamping gave \SwJitMed\us{}. Clock alignment was measured separately on earlier firmware with the cameras idle, one logic-analyzer pulse per second per node. Over four 60-s records, the follower-to-reference offset had a standard deviation of \LiveFourSdLo--\LiveFourSdHi\us{} and a maximum of \LiveFourMaxLo--\LiveFourMaxHi\us{}. Cross-camera skew on the capture build was not measured.
```
**Replace with:**
```
Clock alignment was measured on earlier firmware with the cameras idle, one logic-analyzer pulse per second per node. Over four 60-s records, the follower-to-reference offset had a standard deviation of \LiveFourSdLo--\LiveFourSdHi\us{} and a maximum of \LiveFourMaxLo--\LiveFourMaxHi\us{}. Capture timing was measured separately. With a hardware-timer trigger and a hardware-latched frame-start stamp, the cross-camera spread of trigger-to-frame-start delays, after removing each camera's median delay, was \HwJitMed\us{} in each camera's own clock estimate (median, one \AbDur-s recording per path). Software triggering and stamping gave \SwJitMed\us{}. Cross-camera skew on the capture build was not measured.
```
**Reason:** wrong emphasis and flow. The abstract currently opens its results with the *second* layer (capture), then back-fills the clock layer with the word "separately", which reads as an afterthought and makes the first sentence's "in each camera's own clock estimate" land before the reader knows what a clock estimate is. The paper's own order is clock → capture (Sections III → IV), the contribution list is in that order, and the conclusion is in that order. The replacement puts the abstract in the same order, keeps *both* separation caveats ("separately", "cross-camera skew … not measured") and keeps every number and macro. Net +4 words.

### 2. Introduction — contribution sentence is a single overloaded clause
**Location:** Introduction, "This letter measures each term…"
**Current:**
```
This letter measures each term on its own build and contributes (1) an external characterization
```
**Replace with:**
```
This letter measures each term on its own build. It contributes (1) an external characterization
```
**Reason:** flow. The contribution statement is the single most-read sentence of the letter and it currently carries 58 words with a coordinating "and" joining a method claim to a two-item contribution list. Splitting gives the paragraph a one-line point ("each term on its own build") before the enumeration. Net 0.

### 3. Introduction — the forward pointer to Table 1 reads like a parenthetical shrug
**Location:** Introduction, "(prior work in Table~\ref{tab:prior})"
**Current:**
```
built on OV5640 sensors (prior work in Table~\ref{tab:prior}).
```
**Replace with:**
```
built on OV5640 sensors (Table~\ref{tab:prior} lists prior work).
```
**Reason:** clarity. "prior work in Table 1" can be parsed as "work built on OV5640 sensors, which is prior work in Table 1", i.e. it attaches to the wrong noun. The replacement makes the table the subject so it cannot attach to the contribution. Net 0.

### 4. Introduction — three one-clause sentences in a row with an ambiguous "It"
**Location:** Introduction, "IEEE~802.1AS-2020 specifies…"
**Current:**
```
IEEE~802.1AS-2020 specifies PTP over 802.11 with FTM timestamps \cite{ieee8021as}. It has been mapped to PTP in simulation \cite{mohan2022}. It has also been used for frequency transfer on the ESP32-S3 \cite{ftmfreq2026}.
```
**Replace with:**
```
IEEE~802.1AS-2020 specifies PTP over 802.11 with FTM timestamps \cite{ieee8021as}. FTM has been mapped to PTP in simulation \cite{mohan2022} and used for frequency transfer on the ESP32-S3 \cite{ftmfreq2026}.
```
**Reason:** logic gap. "It has been mapped to PTP" after a sentence whose subject is 802.1AS says that 802.1AS was mapped to PTP, which is circular because 802.1AS *is* PTP. The intended subject is FTM. Naming it fixes the circularity and merges two stubs into one sentence, citations still at sentence end. Net −3.

### 5. Section IV opening — "arm" means two different things on the same page
**Location:** Section IV, "The data are one paired run…"
**Current:**
```
($n{=}1$ per arm, four cameras, VGA, \AbFps{} frames/s, node~0 as reference, capture build), and the arms switched trigger and stamp together.
```
**Replace with:**
```
($n{=}1$ per path, four cameras, VGA, \AbFps{} frames/s, node~0 as reference, capture build), and the two paths switched trigger and stamp together.
```
**Reason:** a reader stumbles here. The same section ends with a *robot arm* test, and "arm" in the A/B sense is unexplained jargon that collides with it. "Path" is already the paper's word for the two conditions (hardware path, software path, Table 3 column header). The single-paired-run caveat and $n{=}1$ are untouched. Net +1.

### 6. Section IV Hardware path — the result is announced twice
**Location:** Section IV, "\textbf{Hardware path.} The hardware path brought…"
**Current:**
```
\textbf{Hardware path.} The hardware path brought the delay-removed spread of the \emph{trigger-to-frame-start delays} to a few microseconds, each in its own clock estimate. The \emph{spread} had a median/p95 of \HwSpMed/\HwSpPn\us{},
```
**Replace with:**
```
\textbf{Hardware path.} The hardware path left a \emph{spread} of the trigger-to-frame-start delays with a median/p95 of \HwSpMed/\HwSpPn\us{},
```
**Reason:** redundancy and wrong emphasis. The deleted sentence states the paragraph's conclusion before the evidence and duplicates the section opening ("The hardware path reduced the variable term of the capture delay to a few microseconds") and the conclusion, three statements of the same claim within one column. The paragraph still ends with the delay-removed figure and the "each in its own clock estimate" qualifier survives in the opening sentence and in the conclusion. Net −14.

### 7. Section IV opening — the delay decomposition is stated twice
**Location:** Section IV, "The delay spans the I\textsuperscript{2}C write…"
**Current:**
```
 The delay spans the I\textsuperscript{2}C write, FREX response and exposure.
```
**Replace with:** *(delete the sentence)*
```
```
**Reason:** redundancy. Section II-D already describes the write, the FREX trigger and the stamp, and Table 3's note defines Delay as "slot to capture timestamp". Nothing downstream depends on the decomposition. This is the cheapest length recovered in the letter. Net −12.

### 8. Section III Method — the section has no opening point
**Location:** Section III, "\textbf{Method.} Every node drives…"
**Current:**
```
\textbf{Method.} Every node drives a 50-ms pulse
```
**Replace with:**
```
\textbf{Method.} The clock term is measured at the GPIO output. Every node drives a 50-ms pulse
```
**Reason:** section opening. Section III currently starts in equipment detail and the reader does not learn what is being characterized until the second paragraph. One short point sentence states the layer and the observable, which also sets up the Table 1 "Observable" column and the "Residuals are not alignment" paragraph. Net +9.

### 9. Section III — the AP TSF comparison buries its own caveat
**Location:** Section III, "Live FTM (one record, $n{=}\LiveN$ offsets)…"
**Current:**
```
Live FTM (one record, $n{=}\LiveN$ offsets) had \TsfSdRatio$\times$ lower SD and \TsfPnRatio$\times$ lower p95 than AP TSF through this API (two records, $n{=}\TsfN$), and \TsfMaxRatio$\times$ by maximum over unequal counts. With different read paths, these ratios cannot be attributed to the time source alone.
```
**Replace with:**
```
Live FTM (one record, $n{=}\LiveN$ offsets) had \TsfSdRatio$\times$ lower SD and \TsfPnRatio$\times$ lower p95 than AP TSF through this API (two records, $n{=}\TsfN$), and \TsfMaxRatio$\times$ by maximum over unequal counts. The read paths differ, so these ratios are not the time source alone.
```
**Reason:** clarity. "With different read paths, these ratios cannot be attributed…" opens with an absolute-construction preamble that a skimming reader drops, and the caveat is the point of the sentence. Putting the cause first in a short comma clause keeps the caveat intact and in the house style. Net −1.

### 10. Section II-E — the uncertainty is stated twice in four lines
**Location:** Section II-E, "Up to half of the row offset thus remains uncertain."
**Current:**
```
 Up to half of the row offset thus remains uncertain.
```
**Replace with:** *(delete the sentence)*
```
```
**Reason:** redundancy. Section IV's "Row-readout offset" paragraph states the same thing with the number attached ("the unknown exposure slope leaves up to half of it uncertain in this model (\RowHalfMs\,ms median per marker)"), and the abstract states it a third time. The model sentence two lines above already says the slope lies between $t_\text{row}/2$ and $t_\text{row}$, which *is* the half. Caveat preserved in both remaining places. Net −10.

---

## Further edits

### F1. Abstract, "the pooled distances between four infrared emitters of a marker"
**Current:** `the pooled distances between four infrared emitters of a marker deviated`
**Replace:** `the pooled distances between a marker's four infrared emitters deviated`
**Reason:** clarity. "four … of a marker" reads as four out of some larger set. Net −1.

### F2. Introduction p1, "Low-cost systems align streams after capture instead. They use…"
**Current:**
```
Low-cost systems align streams after capture instead. They use inertial data, motion or epipolar geometry, or Global Positioning System (GPS) time stamps with inter-sensor skew up to 40\,ms \cite{siaw2023,li2025,aakanksha2025,maswoswere2026}.
```
**Replace:**
```
Low-cost systems align streams after capture instead, using inertial data, motion or epipolar geometry, or Global Positioning System (GPS) time stamps, with reported inter-sensor skew up to 40\,ms \cite{siaw2023,li2025,aakanksha2025,maswoswere2026}.
```
**Reason:** flow and logic. As written, "with inter-sensor skew up to 40 ms" attaches to GPS time stamps alone, which misattributes the number to the GPS work; the comma lifts it to the whole class, and "reported" makes clear the figure is cited, not measured here. Net 0.

### F3. Introduction p3, "FTM synchronization on the ESP32 is therefore not new here."
**Current:** `FTM synchronization on the ESP32 is therefore not new here.`
**Replace:** `FTM synchronization on the ESP32 is therefore not new.`
**Reason:** clarity. "not new here" invites the reading "not new in this letter", the opposite of the honest claim being made. Net −1.

### F4. Section II-C, "so only the interrupt latency … separates them"
**Current:**
```
A capture trigger is started by the timer's alarm interrupt, so only the interrupt latency (\FireLo--\FireHi\us{}) separates them.
```
**Replace:**
```
A capture trigger is started by the timer's alarm interrupt, so the trigger lags the pulse edge by the interrupt latency (\FireLo--\FireHi\us{}).
```
**Reason:** ambiguous referent. "them" has no antecedent pair in the sentence (the nearest plural nouns are the timer and the interrupt). The replacement names both ends and makes the direction explicit, which matters because this is the one bridge between the GPIO result and the capture result. Net +4.

### F5. Section II-D, figure pointer mid-sentence
**Current:**
```
at slot $kP$ ($P{=}1/\AbFps$\,s here) of its shared-clock estimate (Fig.~\ref{fig:flow}), so all cameras are scheduled to start a frame together.
```
**Replace:**
```
at slot $kP$ ($P{=}1/\AbFps$\,s here) of its shared-clock estimate, so all cameras are scheduled to start a frame together (Fig.~\ref{fig:flow}).
```
**Reason:** house rule, pointers at sentence end. The mid-sentence pointer also sits inside a parenthesis chain that already carries $P$, so the line reads as two nested asides. Net 0.

### F6. Section II-E, the exposure-dependent slope
**Current:**
```
Row $y$ integrates from the reset to its own readout, so its effective instant moves by $t_\text{row}/2$ to $t_\text{row}$ per row, depending on the exposure (not recorded per run).
```
**Replace:**
```
Row $y$ integrates from the reset until its own readout, so its effective instant advances with row index at a slope between $t_\text{row}/2$ and $t_\text{row}$, set by the exposure (not recorded per run).
```
**Reason:** a reader stumbles. "moves by A to B per row" is unparseable on first read — it looks like movement *from* A *to* B. "Slope between A and B" matches the "full slope" wording used twice later and makes the "up to half" factor follow arithmetically. The "not recorded per run" caveat is kept verbatim. Net +4.

### F7. Section III, holdover vs live comparison
**Current:**
```
Over 60\,s, holdover (SD \HoldSdLo--\HoldSdHi, max \HoldMax\us{}) and live FTM (SD \LiveFourSdLo--\LiveFourSdHi, max \LiveFourMaxHi\us{}) records were indistinguishable.
```
**Replace:**
```
The two holdover records (SD \HoldSdLo--\HoldSdHi, max \HoldMax\us{}) and the four live-FTM records (SD \LiveFourSdLo--\LiveFourSdHi, max \LiveFourMaxHi\us{}) were indistinguishable.
```
**Reason:** redundancy and a hidden asymmetry. "Over 60 s" opens this sentence and the next one, and the record length is already in the Table 2 title. More importantly the two ranges are pooled over different record counts (2 vs 4) and the sentence hides that, so a careful reader cannot tell whether the comparison is like-for-like. Naming the counts costs two words and removes the ambiguity. No number changes. Net +2.

### F8. Section III Repeatability opening
**Current:** `\textbf{Repeatability.} The result held over four live-FTM records`
**Replace:** `\textbf{Repeatability.} The live-FTM result held over four records`
**Reason:** paragraph should open with its point. "The result" is ambiguous after a paragraph that reported three different results. Net 0.

### F9. Section III, orphan one-sentence paragraph
**Current:**
```
within \LiveFourMaxLo--\LiveFourMaxHi\us{}.

Quantization of two 1-\textmu s MCPWM ticks
```
**Replace:**
```
within \LiveFourMaxLo--\LiveFourMaxHi\us{}. Quantization of two 1-\textmu s MCPWM ticks
```
**Reason:** flow. The quantization floor is the interpretation of the repeatability numbers it follows, not a standalone claim, and as its own paragraph it reads as a stray remark. Merging also recovers a line of vertical space. Net 0.

### F10. Section III Timer backends, repeated subject
**Current:** `The edge generator matters as much as the clock. Only the edge generator was changed on one live-FTM build`
**Replace:** `The edge generator matters as much as the clock. Only it was changed on one live-FTM build`
**Reason:** redundancy, the noun repeats four words later. Net −2.

### F11. Section III, "Residuals are not alignment"
**Current:** `A clock-domain mix-up and a since-fixed counter-wrap bug both left`
**Replace:** `A clock-domain mix-up and a since-fixed counter-wrap bug each left`
**Reason:** clarity. "both left the fit residuals small" can be read as the two bugs jointly producing one effect; "each" states that either alone did. The since-fixed wording is preserved exactly. Net 0.

### F12. Section IV Software path
**Current:** `Trigger and stamp were switched together, so the data do not split this between them.`
**Replace:** `Trigger and stamp switched together, so the data do not split this between them.`
**Reason:** redundancy, the passive adds a word and the same fact is stated in the section opening and Table 3's note. The caveat itself is kept. Net −1.

### F13. Section IV Hardware path, "Their order matched"
**Current:** `Their order matched the per-camera exposure settings of this run.`
**Replace:** `The delay order matched the per-camera exposure settings of this run.`
**Reason:** ambiguous referent. "Their" could be the cameras, the medians or the spreads. Net +1.

### F14. Section IV Centroid delivery latency
**Current:** `Arrival is taken above the fastest delivery after removing`
**Replace:** `Arrival is measured relative to the fastest delivery, after removing`
**Reason:** a reader stumbles. "taken above" is not standard usage for a time reference and reads as a threshold. The exclusion caveat in the same sentence survives. Net +1.

### F15. Section IV 3-D self-consistency, dangling modifier
**Current:** `Registered on \ArmCalN{} poses, \ArmVisits{} visits`
**Replace:** `With the tracker registered on \ArmCalN{} poses, \ArmVisits{} visits`
**Reason:** clarity. As written the *visits* are registered on 12 poses. Net +3.

### F16. Section IV 3-D self-consistency, "visit-averaged reached poses"
**Current:** `Distances between \PairPoses{} visit-averaged reached poses, which bypass the registration, agreed with the arm to \PairRms\,mm RMS`
**Replace:** `Distances between the \PairPoses{} reached poses, averaged over visits, bypass the registration and agreed with the arm to \PairRms\,mm RMS`
**Reason:** jargon. "visit-averaged reached poses" stacks three modifiers on one noun and is the densest phrase in the letter. The replacement unstacks it without changing the claim or the self-consistency framing. Net +3.

### F17. Section IV Row-readout offset, "Over the full \RowDur-s recording"
**Current:** `Over the full \RowDur-s hardware-path recording,`
**Replace:** `Over a separate \RowDur-s hardware-path recording,`
**Reason:** see Mismatch M1. "the full … recording" asserts that this is the whole of the capture recording, which the abstract says is `\AbDur` s. Net 0, no number touched.

---

## Mismatches

**M1 — `\RowDur` (112 s) vs `\AbDur` (90 s), abstract vs Section IV.**
Abstract: "one \AbDur-s recording per path" (90 s). Table 3 note: "Single paired run, \AbDur\,s per path" (90 s). Section IV Row-readout offset: "Over the full \RowDur-s hardware-path recording" (112 s). The word "full" asserts the row-offset statistic covers the entirety of the same hardware-path recording the abstract calls 90 s. Either the row statistic comes from a different, longer recording or "full" is wrong. Fix without touching numbers: edit F17 ("Over a separate \RowDur-s hardware-path recording"). If the two really are the same run, the abstract and Table 3 note would need the other number, which is an author call, not a referee's.

**M2 — record counts behind the holdover/live-FTM "indistinguishable" claim.**
Section III: "Over 60 s, holdover (SD \HoldSdLo--\HoldSdHi …) and live FTM (SD \LiveFourSdLo--\LiveFourSdHi …) records were indistinguishable." The holdover range is two records (C1, C2 in Table 2) while the live range is the four-record range (C1, H1–H3), and H1–H3 are a different session on unarchived builds per the Repeatability paragraph. The text reads as a paired comparison of equal footing. Not a numeric error, a scope-of-comparison mismatch. Fix: edit F7, which names the counts.

**M3 — `max \LiveFourMaxHi` (1.94) appears as both the holdover max and the live-FTM max in the same sentence.**
Table 2 gives holdover C2 max 1.94 and live FTM H3 max 1.94. The sentence therefore prints "max 1.94" twice in a row for the two things being contrasted, which looks like a copy-paste error even though it is correct. F7's rewording separates the two by their record counts and makes the coincidence readable. No number changes.

**M4 — Table 2 note "L = cameras tracking at ≈50 frames/s" vs the Rate ceiling paragraph.**
The Rate ceiling result is `\CeilFull`\,% of slots complete at `\CeilFps` frames/s and `\CeilOverFull`\,% at `\CeilOverFps` frames/s, i.e. the system is already dropping slots at 44. A reader hitting the note's "≈50 frames/s" will read it as a demonstrated operating rate above the stated ceiling. The note is about a *load* condition, not a sustained rate. Suggested caveat-preserving wording for the note, length-neutral and no number changed: `L = cameras loaded at a \textasciitilde50-frames/s request rate.` Flagged rather than listed as an edit because it is a table note and the author may have an exact meaning in mind.

**No other mismatch found.** Abstract `\HwJitMed`/`\SwJitMed` match Table 3's "Delay-removed spread" row; abstract `\LiveFourSdLo--\LiveFourSdHi` and `\LiveFourMaxLo--\LiveFourMaxHi` match the four Live FTM rows of Table 2 (0.60/0.64/0.60/0.67 and 1.69/1.56/1.62/1.94) and the Table 1 "This" row and the conclusion; abstract `\RowHalfMs` matches Section IV; abstract `\DynHiPn` above 500 mm/s matches the dynamic paragraph and Fig. 5b's caption; `\HwDelayRange` (538.0) matches Table 3's HW spread median 538. The conclusion claims nothing the Limitations section does not permit — no optical-exposure-alignment claim, no 3-D accuracy claim, no MCPWM-vs-GPTimer ranking, no prices anywhere.

---

## Net length

Top 10 edits: **−22 words.**
Further edits: **+16 words.**
**Full list net: −6 words**, plus one paragraph break removed (F9) and two sentences deleted outright (items 7 and 10), which together recover roughly three to four typeset lines in the two-column body. The list is length-negative, so it cannot push the letter past the 4-page limit; the recovered lines give the figure/spacing agent a little slack rather than taking any.

No macro was replaced by a literal value, no number was altered, and every caveat named in the brief survives in the text at least once: the wrap bug stays flagged as fixed (F11), cross-camera skew stays unmeasured in the abstract, Section IV and Limitations, "self-consistency" stays the heading and the framing of the 3-D paragraph, the single paired A/B run stays in the Section IV opening, in Table 3's note and in Limitations, and the Table 1 note still disclaims any ranking.

VERDICT: EDITS NEEDED


---

## Applied

Prose edits applied to `paper/main.tex` only. No figure environment, preamble line or `make_figures.py` was touched. No number changed, no macro replaced by a literal.

| Item | Status |
|---|---|
| 1 — abstract campaign order | applied (clock -> capture, both separation caveats kept) |
| 2 — contribution sentence split | applied |
| 3 — Table 1 forward pointer | applied |
| 4 — FTM named as subject | applied |
| 5 — "arm" -> "path" | applied |
| 6 — hardware-path double announcement | applied |
| 7 — delete delay-decomposition sentence | applied |
| 8 — Section III Method opening point | applied |
| 9 — AP TSF caveat, cause first | applied |
| 10 — delete duplicated "up to half" sentence | applied |
| F1 | applied |
| F2 | applied |
| F3 | applied |
| F4 | applied |
| F5 | applied |
| F6 | applied |
| F7 | applied |
| F8 | applied |
| F9 | applied (paragraph merged) |
| F10 | applied |
| F11 | applied |
| F12 | applied |
| F13 | applied |
| F14 | applied |
| F15 | applied |
| F16 | applied |
| F17 | applied with author override — not "separate". Text now reads "Over the full \\RowDur-s hardware-path recording (the A/B analysis used its first \\AbDur\\,s),". The row-readout run is the same hardware-path file (tracking-hw.mcap, 111.9 s) analysed over its full length, while the A/B window is the first 90 s. |
| M1 | resolved by the F17 override above. No number touched in the abstract or the Table 3 note. |
| M2 | applied via F7, record counts (two holdover, four live-FTM) now named. |
| M3 | resolved by F7, the two 1.94 maxima are now separated by their record counts. |
| M4 | applied. Table 2 note now reads `L = cameras loaded at a $\\approx$50-frames/s request rate.` — a load condition, not a sustained rate, so it no longer reads as an operating rate above the stated ceiling. |

Nothing skipped.

House rules held: no semicolons or colons added to prose (the four remaining semicolons are LaTeX syntax in comments and a code comment), citations and the Fig. pointer moved to sentence end, paragraphs open with their point. Every named caveat survives — wrap fault still "since-fixed", cross-camera skew still unmeasured in the abstract, Section IV and Limitations, "self-consistency" still the framing, the single paired A/B run still stated in three places, no optical-exposure-alignment claim, no 3-D accuracy claim, no MCPWM-vs-GPTimer ranking, no prices.

Note on the build: the first two `build_check.sh` runs reported `pages=5` and a fig-5 float-order violation while the other agent was mid-regeneration of `system.pdf` and `flow.pdf`. A control build of the committed `HEAD` text against the same in-flight figures also produced 5 pages, confirming the overflow was not from this prose (which is net word-negative). After the figures settled, both builds returned to 4 pages.

### build_check tail

```
pages=4
fig 1: shown p1 col1 y674, first mention (2, 0, 472.623979)
fig 2: shown p2 col0 y410, first mention (2, 1, 717.775649)
fig 3: shown p2 col1 y139, first mention (2, 1, 293.051639)
fig 4: shown p3 col1 y144, first mention (3, 1, 539.017099)
fig 5: shown p3 col1 y279, first mention (3, 1, 682.075739)
tab 1: shown p1 col1 y342, first mention (1, 1, 538.162359)
tab 2: shown p2 col0 y64, first mention (2, 1, 717.775679)
tab 3: shown p3 col0 y64, first mention (3, 0, 670.127479)
float order OK
ALL GATES PASS: /home/rpw/.hermes/cache/scratch/paper-out/main.pdf
```

APPLIED: DONE
