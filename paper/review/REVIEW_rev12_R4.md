# Independent review of revision 12, draft 3 — R4 (deciding referee)

Reviewer R4, IEEE Sensors Letters. Senior instrumentation/timing referee, deciding vote.
Reviewed `main.tex` (Oct 18 05:38), compiled `review/rev12-draft3.pdf`, its extracted text, `figures/numbers.tex`,
both generated tables, `make_figures.py`, and the campaign JSON under
`/mnt/e/Projects/ftm-camera-timesync-dataset/campaign-2026-10-17/`. R1's and R2's reports and the author's
response commit `5bdb3bf` were read in full. `pdfinfo review/rev12-draft3.pdf` → **Pages: 4**.
Only this file was written. No manuscript, script, figure, data file or commit was created or modified, and no
subagent was spawned.

**Summary judgment.** R2's twelve substantive items are closed with text I can quote, and the three prose
defects R2 found in the numbers (m1/m2/m4) are fixed in the generator, not papered over. The generator now
asserts its own figure limits (`assert np.max(_v3) < 800`), which is the right direction. One rewrite
introduced a **regression**: the scope qualifier *"in its own clock estimate"* was deleted from the Conclusion
while the claim was broadened to a cross-camera statistic, and the abstract carries the same unqualified
cross-camera wording two sentences before it says cross-camera skew was never measured. As written, the two
most-quoted sentences in the letter now assert something the Limitations section denies. That is a reword, not
an experiment, and it is why this is a revision rather than an accept.

---

## R2 closure

| R2 item | Status | Verbatim current text (or absence) as evidence |
|---|---|---|
| **F1** — Introduction promises an external cross-camera measurement | **CLOSED** | `What is missing is a separate account of the two timing terms that a wireless camera node adds.` ... `This letter measures each term on its own build and contributes (1) ...`. Abstract opener now scoped: `This letter characterizes the timing of a wireless alternative for low-cost infrared tracking.` The word "external" survives only where it is true (contribution 1, logic analyzer). |
| **M1** — Table 1 fields an idle-firmware number against loaded ones | **CLOSED** | Observable cell is now `GPIO, LA$^d$` with the new footnote `$^d$Cameras idle, earlier firmware, 1-\textmu s output ticks.` The 1-µs floor disclosure also answers R2's point (b) about the `<100 ns` row. Equal cut taken as R2 priced it: `(two further builds, one reference restart)` and `Single-sample glitches change no qualified edge.` are gone from the Table 2 note. |
| **M2** — no bridge from a 2–4 µs interrupt to a 641 µs stamp | **CLOSED** | `The delay spans the I\textsuperscript{2}C write, the FREX response and exposure, not only the interrupt.` (end of §IV opening paragraph, not §II-D as R2 drafted it — placement is fine, it sits next to Table 3 where the 641–1179 µs appears). Equal cuts taken: `The timestamp is the VSYNC edge, not the exposure instant.` deleted (subsumed; §II-D still states `The frame timestamp is the sensor's vertical-sync (VSYNC) edge`). |
| **M3** — Fig. 3(b) clips its own worst data | **PARTIAL** | Clip fixed at the source: `a1.set_ylim(-.05, float(np.max(_de)) * 1.04)   # rev12 R2-M3: limits from the data, nothing clipped` → y-max 4.718 mm against a pooled maximum of 4.536 mm, and the caption now says `Dots are single distances, all shown.` **Still open:** the caption does not disclose the two selection rules R2 named. Caption reads `(b) Deviation of the six inter-LED distances of the four-LED marker from static vs.\ tracked speed, median and interquartile range per 100-mm/s bin. Dots are single distances, all shown.` — no mention that slots at or below 20 mm/s and `\DynTrim`=0.3 s at each sweep end are excluded. Panel still not readable alone. |
| **M4** — abstract headline worded as a per-node property | **CLOSED (with a new defect, see Required R1)** | Abstract: `the cross-camera spread of trigger-to-frame-start delays, after removing each camera's median delay, was \HwJitMed\us{} (median, one \AbDur-s recording per path)`. Conclusion: `brought the delay-removed cross-camera spread of trigger-to-frame-start delays to a few microseconds`. The per-node mis-wording is gone; the clock-estimate scope went with it. |
| **M5** — "smallest of five sources" contradicted eight lines later | **CLOSED** | `\textbf{Five clock sources.} Live FTM and its frozen model gave offsets far below the software-stamped sources (Table~\ref{tab:sources}, Fig.~\ref{fig:sources}).` The holdover-equivalence sentence now agrees with its own topic sentence. |
| **M6** — $P$ and $y$ undefined | **CLOSED** | `at slot $kP$ ($P{=}1/\AbFps$\,s here)` and `$t = t_0 + y\,t_\text{row}$ with $y$ the output-row index`. Renders as `𝑃=1/35 s` and `𝑦 the output-row index` in the PDF. Equal cuts taken: `(inter-channel skew ${\le}1$ sample)` and `Single-sample glitches change no qualified edge.` deleted. |
| **m1** — `\DynVmax` rounds a maximum downward | **CLOSED** | Generator: `"DynVmax": f"{math.floor(_vmax):.0f}"` → 712. I recompute the true maximum included tracked speed as 712.190646 mm/s, so `up to 712\,mm/s` is now a floor, not an overstatement. |
| **m2** — "Repeat visits to one pose" | **CLOSED** | `Between-visit tracked displacements had medians of \ArmRepeat{} and \ArmRepeatB\,mm.` |
| **m3** — maximum reported only for the better arm run | **CLOSED** | `\ArmErrMed\,mm median (max \ArmErrMax\,mm), and \ArmErrMedB\,mm (max \ArmErrMaxB\,mm) in a repeat run after re-homing.` New macro `ArmErrMaxB`=10.4 added in `make_figures.py`. Equal cut taken: `with its own calibration` deleted. |
| **m4** — latency range runs in the wrong direction | **CLOSED** | `and \EeHostHi\,ms at \EeHostHiFps{} frames/s` with the new generator line `"EeHostHiFps": str(max(LATF["rates"], key=lambda r: r["capture_to_last_camera_at_host_us"]["median"])["fps"])` → renders `32.1 ms at 20 frames/s`. Direction is now correct and derived, not typed. |
| **m5** — "up to X (median)" self-contradiction in the abstract | **CLOSED** | `a model of the exposure leaves a median per-marker uncertainty of \RowHalfMs\,ms.` |
| **m6** — "slot" used for three different units; `20 <` filter | **CLOSED** | `in the \DynHiN{} reconstructions above 500\,mm/s. This covers \DynN{} of \DynInSeg{} in-sweep reconstructions, excluding \DynExcl{} at or below 20\,mm/s.` "Slot" is now reserved for the trigger period. |
| **m7** — Fig. 2 pools unequal n without saying so | **CLOSED** | `(blocks C1+C2, one live-FTM record, two per other source)`. The exact n values are not printed, but the 1:2 asymmetry is disclosed, which was the point. |
| **m8** — four names for one firmware artefact | **CLOSED** | `capture build` is now the only name (`main.tex` lines 132, 153, 166 plus Limitations); `current build` and `current firmware` have 0 uses; the hash appears once, in Data and Code Availability. |
| **m9** — coined term first defined unitalicised in the Table 3 note | **CLOSED** | Table 3 note: `\emph{Delay-removed spread} = spread after subtracting each camera's median delay from the same run (in-sample).` Duplicate gloss removed from the Software-path sentence. |
| **m10** — "picosecond hardware timestamps" reads as an accuracy claim | **CLOSED** | `four picosecond-unit hardware timestamps $t_1$--$t_4$`. |
| **m11** — stale macros in `numbers.tex` | **OPEN (not a condition of acceptance, as R2 said)** | `numbers.tex` still ships `\XrowMed`, `\XrowHalf`, `\ExpoLo/Hi`, `\RefSdLo/Hi`, `\DynNoise`, `\DynSkewDetMs`, `\QuantRange`, `\EeSlotMs`, `\PairMed`, the `\Wr*`/`\Wh*`/`\Lnine*`/`\Lelev*` families. Harmless to this PDF. |

**One R2-endorsed cut I disagree with.** R2 priced M1/M6 partly against deleting `Analyzer time-outs left nine of fifteen planned records, and source order was only partly counterbalanced.` The counterbalancing clause is fair to lose. The record count is not: it is the only statement of how many records were attempted, and the paper goes on to claim `The result held over four live-FTM records`. The dataset README carries it (`Nine of fifteen planned campaign records finished before analyzer timeouts stopped the campaign.`), but a reader of the letter cannot see it. See Required R3.

---

## Required

Four items. All are rewording or printing a macro the generator already computes. None needs new acquisition,
and each is costed against a named equal cut so the PDF stays at four pages.

**R1. The Conclusion states the capture result as a cross-camera fact with no scope qualifier, and the paper
spends three sentences elsewhere denying exactly that reading. This is a regression introduced by the R2-M4 fix.**

> Quote (Conclusion): `In a four-camera infrared tracker, a latched frame-start stamp with a timer-started trigger brought the delay-removed cross-camera spread of trigger-to-frame-start delays to a few microseconds.`

> Problem: the pre-`5bdb3bf` sentence ended `...consistent to a few microseconds in its own clock estimate.`
> The rewrite correctly replaced the per-node framing with the cross-camera statistic but dropped the clause that
> made it honest. Each camera's delay is measured against **its own** FTM estimate, so the spread of four such
> delays is not a spread of four physically aligned stamps. The body says so (`Both share one clock estimate, so
> the numbers measure delay consistency, not cross-camera alignment.`; `each in its own clock estimate`;
> `cross-camera skew on the capture build was not measured`). The Conclusion is the sentence that gets quoted and
> indexed, and as it stands a reader concludes four cameras were shown to fire together to a few microseconds.
> They were not. The abstract has the same unqualified cross-camera clause, partly rescued by
> `Cross-camera skew on the capture build was not measured.` three sentences later; the Conclusion has no such rescue.

> Fix: restore the qualifier, 5 words: `...to a few microseconds, each in its own clock estimate.` **Equal cut:**
> delete `, far above the delay-removed spread` (5 words) from the Row-readout paragraph — the same paragraph
> already opens with `The row offset is larger than both terms.` Net 0.

**R2. The capture-layer headline has no stated measurement floor, while the clock-layer headline does — and the
generator already computes the missing number.**

> Quote: `With them removed, the spread fell to \HwJitMed/\HwJitPn\us{} (p99 \HwJitPnn\us{}).` → 1.4/2.9 µs (p99 3.7 µs).

> Problem: §III is disciplined about its own instrument (`The quantization of two independent 1-\textmu s MCPWM
> ticks alone has an SD of $\sqrt{2/12}{=}\QuantDiffSd$\us{}, so this output path cannot resolve the sub-100-ns
> jitter reported for Fine Time Sync`). §IV is not. The capture timestamps are integer microseconds —
> `make_figures.py` asserts it (`assert all(isinstance(json.loads(m.data)["capture_us"], int) ...)`) and computes
> the expected range of four independent 1-µs quantization errors as `N["QuantRange"] = f"{(4 - 1) / (4 + 1):.1f}"`
> = **0.6 µs**, then asserts `float(N["QuantRange"]) < float(N["HwJitMed"])`. That macro is never printed in
> `main.tex`. So the paper's headline capture number, 1.4 µs, is a little over twice the stamp quantization floor
> of the instrument that produced it, and no reader can know that. For an instrumentation venue this is the single
> most important missing sentence in the letter: without it the 1.4-vs-14 µs comparison looks like a 10× result
> rather than "the hardware path reaches the stamp resolution floor, the software path does not." Stating the floor
> makes the claim **stronger**, not weaker, because it shows the remaining spread is instrumental, not systematic.

> Fix: one sentence, 24 words, macro already defined: `Capture stamps are integer microseconds, so the expected
> range of four independent quantization errors alone is \QuantRange\us{}, which bounds how far this spread can fall.`
> **Equal cut:** delete the now-redundant topic-sentence verb in §IV — change `The hardware path removed the variable
> term of the capture delay (Table~\ref{tab:capture}).` to `The hardware path reduced the variable term of the
> capture delay to the stamp resolution (Table~\ref{tab:capture}).` and drop `The delay spans the
> I\textsuperscript{2}C write, the FREX response and exposure, not only the interrupt.` from §IV, moving it to
> §II-D where R2 originally placed it (same words, no net cost). Net ≈ +1 line at worst; if the page gate moves,
> cut `The no-sync offset is an arbitrary boot phase.` (8 words), which `No-sync maps the local MAC clock with unit
> slope.` in the same paragraph already implies.

> Note on wording: `removed the variable term` is the only remaining unqualified verb in the paper. The variable
> term is not zero (p99 3.7 µs, max 5.4 µs in `ab/tracking_ab.stats.json`). `Reduced ... to the stamp resolution`
> is both accurate and a better claim.

**R3. Fig. 3(b) still cannot be read alone — R2's M3 is only half closed.**

> Quote (caption): `(b) Deviation of the six inter-LED distances of the four-LED marker from static vs.\ tracked speed, median and interquartile range per 100-mm/s bin. Dots are single distances, all shown.`

> Problem: the clipping is genuinely fixed — `a1.set_ylim(-.05, float(np.max(_de)) * 1.04)` gives y-max 4.718 mm
> against a pooled maximum of 4.536 mm, and I confirm the new `assert np.max(_v3) < 800` guards the x-limit. But the
> panel plots a **selected** population and says nothing about the selection: slots at or below 20 mm/s are dropped
> (253 of 4,013) and 0.3 s is trimmed at each sweep end. A reader who takes the x-axis at face value will read the
> leftmost bin as "the tracker at rest", which is the one speed regime the panel excludes. The speed is also the
> tracker's own central-difference speed, not an independent reference — the caption now says `tracked speed`, which
> is the right word but only works if the reader knows it means self-reported.

> Fix: 16 words into the caption: `Slots at or below 20\,mm/s and \DynTrim\,s at each sweep end are excluded; speed is self-reported.`
> **Equal cut:** shorten the body sentence that currently carries the same disclosure to
> `This covers \DynN{} of \DynInSeg{} in-sweep reconstructions.` (saves `, excluding \DynExcl{} at or below 20\,mm/s`,
> 8 words) and drop `LEDs were matched by the body geometry with a reprojection gate, and the \DynTrim\,s at each end
> of a sweep were dropped.` to `LEDs were matched by the body geometry with a reprojection gate.` (9 words). Net ≈ −1.
> The disclosure moves from the body to the caption, which is where a figure-first reader needs it.

**R4. The number of attempted records was deleted, and the paper now claims repeatability over a selected subset
without saying how many were attempted.**

> Quote: `\textbf{Repeatability.} The result held over four live-FTM records (C1 and H1--H3, two sessions, H builds not archived).`

> Problem: R2 priced `Analyzer time-outs left nine of fifteen planned records, and source order was only partly
> counterbalanced.` as a cut, and `5bdb3bf` took it. The counterbalancing clause is fair to lose. The record count is
> not: nine of fifteen planned records survived, and the paper reports four of them as its repeatability evidence.
> The dataset README carries the fact (`Nine of fifteen planned campaign records finished before analyzer timeouts
> stopped the campaign.`), but a referee reading only the letter cannot distinguish "four records, all we took" from
> "four records, selected from fifteen". Survivorship on a repeatability claim must be visible in the paper.

> Fix: 9 words restored, into the §III Method paragraph: `Analyzer time-outs left nine of fifteen planned records.`
> **Equal cut:** delete `The no-sync offset is an arbitrary boot phase.` (8 words) from the five-sources paragraph —
> `No-sync maps the local MAC clock with unit slope.` two sentences earlier already says it, and Table 2's
> ±75 000 µs means make the point visually. Net ≈ 0.

---

## Errors

Three. Each is a factual or internal-consistency defect, not a preference.

**E1. Scope qualifier dropped from the Conclusion while the claim was widened.** See **R1**. I class this as an
error rather than a style point because the Conclusion sentence, read alone, asserts the proposition that
Limitations explicitly denies in the same four pages. The two sentences cannot both be true as written.

**E2. `removed the variable term` overstates the measured result.** §IV opening sentence. The delay-removed spread
is 1.4 µs median, 2.9 µs p95, 3.7 µs p99 and 5.4 µs max (`ab/tracking_ab.stats.json`, `hw.jitter_fixed_removed_us`);
the variable term is reduced, not removed. The honest and stronger statement is that it falls to the stamp
quantization floor (see **R2**). This is the only unqualified verb left in the manuscript.

**E3. The capture result is presented without its instrument floor while the clock result is not.** See **R2**.
The asymmetry is an error of omission in an instrumentation letter: the same paper that correctly refuses to
compare its 1-µs MCPWM path against a sub-100-ns claim does not disclose the 0.6-µs floor under its own 1.4-µs
headline, although `make_figures.py` computes it and asserts against it.

**Checked and NOT errors** (recorded so the author does not "fix" them):
- `L = cameras tracking at $\approx$50 frames/s` in the Table 2 note versus 35 frames/s everywhere else. Record L
  comes from the earlier `timesync-2026-09-09` session, not from the capture build; the note says so, and
  `make_figures.py` re-derives L through `recheck_record_L.py` with an a-priori filter and asserts it is unchanged.
- `Their order matched the per-camera exposure settings of this run.` I re-derived it: `tune-before.txt` exposures
  are 128, 512, 64, 64 for nodes 0–3 and the hardware per-camera delays are 750.57, 1178.86, 640.86, 641.00 µs, so
  the delay order does sort the exposures. Gain (4, 16, 4, 16) does not track it, which is R2's point, but since the
  sentence makes no causal claim the manuscript is not exposed. No change requested.
- No MCPWM-versus-GPTimer ranking exists anywhere in the text. The backend study ranks three *edge generators*
  (`esp_timer` callback, FreeRTOS task, GPTimer) through one fixed MCPWM output, and the paper says so
  (`All run from one firmware image through the same MCPWM output`). Correct as written.
- Abstract word count and the 150–250 band, the four-page gate, and every cross-reference target.

---

## Caveats check

| Required caveat | Present | Verbatim |
|---|---|---|
| Wrap fault is a fixed bug | **YES** | `\textbf{Residuals are not alignment.} A clock-domain mix-up and a since-fixed counter-wrap bug both left the fit residuals small while the outputs were off by milliseconds.` No wrap-run statistic is claimed as a result anywhere; the `\Wr*`/`\Wh*` macro families are generated but unused in `main.tex`. |
| Cross-camera skew on the capture build was not measured | **YES, three times** | Abstract: `Cross-camera skew on the capture build was not measured.` §IV: `The two terms come from different builds and are not summed, and cross-camera skew on the capture build was not measured.` Limitations: `Exposure timing and length and cross-camera skew on the capture build were not measured.` **But see R1** — the Conclusion contradicts all three. |
| 3-D is self-consistency, not accuracy | **YES** | `\textbf{3-D self-consistency.} The 3-D output was checked for self-consistency, not accuracy.`; `Without an independent reference, the arm and the tracker cannot be separated in these numbers.`; `A distance is unchanged by a common time shift, so this check does not bound synchronization error.`; Limitations: `There is no external 3-D reference`. Abstract ends `a self-consistency check.` |
| Single paired A/B run | **YES** | §IV: `The data are one paired run of two consecutive \AbDur-s tracking recordings ($n{=}1$ per arm, four cameras, VGA, \AbFps{} frames/s, node~0 as reference, capture build), and the arms switched trigger and stamp together.` Table 3 note: `Single paired run, \AbDur\,s per path.` Limitations: `The capture A/B is one paired run with trigger and stamp switched together.` Abstract: `one \AbDur-s recording per path`. |
| No exposure→delay causal claim | **YES** | Only `Their order matched the per-camera exposure settings of this run.` remains; `\ExpoLo`/`\ExpoHi` have 0 uses in `main.tex`. `depending on the exposure (not recorded per run)` in §II-E is a limitation, not a cause. |
| No ranking of MCPWM vs GPTimer | **YES (absent)** | The only backend comparison is `The SD was 25.7\us{} with an \texttt{esp\_timer} callback, 1.08\us{} with a FreeRTOS task and 0.52\us{} with the hardware GPTimer`, all through one MCPWM output, closed by `A source comparison must therefore fix the output path.` MCPWM is named only as the output path (Table 2 title, §III) and the 80-MHz capture latch (§II-D). |
| No prices | **YES (absent)** | No currency symbol, figure or cost claim in `main.tex` or either generated table. Every `$` in the source is math mode or a footnote marker. `low-cost` appears as a category descriptor in the title and abstract with no number attached. |
| Exactly 4 pages | **YES** | `pdfinfo review/rev12-draft3.pdf` → `Pages: 4`, `Page size: 612 x 792 pts (letter)`, 160 952 bytes. All four Required items above are costed against equal cuts; **re-run `pdfinfo` after reflowing rather than assuming.** |

---

## Numbers checked

Recomputed with `~/.local/paperenv/.venv/bin/python` directly from the campaign JSON, independently of
`make_figures.py`'s own asserts. I re-derived the dynamic population from `dynamic.json` + `dynamic-wide.json`
with the generator's own segment/trim/speed filter rather than trusting its summary.

| # | Printed | Macro | Source | Recomputed | Verdict |
|---|---|---|---|---|---|
| 1 | 1.4 / 2.9 µs (p99 3.7) | `HwJitMed`/`HwJitPn`/`HwJitPnn` | `ab/tracking_ab.stats.json` → `hw.jitter_fixed_removed_us` | 1.4285736 / 2.8571320 / 3.7142944 (max 5.4285736, unreported) | ✔ |
| 2 | 641–1179 µs, range 538.0 µs | `HwDelayLo/Hi`, `HwDelayRange` | same → `hw.per_camera_offset_from_slot_us` | 640.8571, 641.0000, 750.5714, 1178.8571; 1178.8571 − 640.8571 = **538.0000** | ✔ |
| 3 | 10.4 mm (new, R2-m3) | `ArmErrMaxB` | `arm-reference-2.json` → `summary.err_max_mm` | 10.3789678 → 10.4; run 1 `err_max_mm` 7.4985449 → 7.5 | ✔ both maxima now printed |
| 4 | up to 712 mm/s | `DynVmax` | re-derived from `dynamic*.json` + `seg-speed*.json`, trim 0.3 s, `20 < v < 800` | **712.190646**; `math.floor` → 712, so the printed value is now a floor, not a rounded-down maximum | ✔ (m1 closed) |
| 5 | 0.4 mm med., 1.6 mm p95, 209 reconstructions above 500 mm/s | `DynHiMed`/`DynHiPn`/`DynHiN` | same, `speed >= 500` | 0.4425827 / 1.6143693 / **209** | ✔ |
| 6 | Fig. 3(b) y-axis "all shown" | `a1.set_ylim(-.05, max*1.04)` | same pooled errors | pooled max **4.5364196**, axis top **4.7178764** → nothing clipped; `\DynErrMax` 4.5 is inside the panel; `assert np.max(_v3) < 800` guards x | ✔ (M3 clipping closed) |

Also independently re-derived: `RowUs` 25 750 ns → 25.75 µs and `RowSpanMs` 12 360 µs → 12.36 ms
(`capture.stats.json` → `hw`); `RowDur` 111.906859 s → 112; `RowMedMs`/`RowHalfMs` from
`C_marker_row_time_us.median` = 3 196.219 µs → 3.2 / 1.6; `SwJitMed`/`SwJitPn` 13.714 / 197.750 → 14 / 198;
`EeHostHi`/`EeHostHiFps` = max over rates of `capture_to_last_camera_at_host_us.median`
(35 fps → 29 121.25, 30 fps → 29 363.13, 20 fps → **32 075.63**) → `32.1 ms at 20 frames/s`, direction now correct
(m4 closed, and it is derived by `max(..., key=...)` rather than typed); `EeReadyMs` 18 218 µs,
`EeSendMs` 18 580 µs, `EeHostMed`/`EeHostPn` 29 121.25 / 60 616.13 µs, `EeSpreadMed` 9 246.25 µs, all from the
35-fps run whose `dur` is 90.0 s as the text claims; `DynN`/`DynInSeg`/`DynExcl` 3 760 / 4 013 / 253;
`LiveFourSdLo/Hi` 0.60–0.67 and `LiveFourMaxLo/Hi` 1.56–1.94 against the four Live-FTM rows of
`table_records.tex` (0.67/1.69, 0.64/1.56, 0.60/1.62, 0.60/1.94), which agree with Table 1's `This` row and with
both the abstract and the Conclusion; the unprinted quantization floor (4−1)/(4+1) = **0.6 µs** (`QuantRange`,
0 uses in `main.tex`) — the basis of **R2**.

**Defects found in this pass: zero in generation, three in prose/omission (E1, E2, E3).** Every macro I
recomputed matched its source file. The three R2 prose defects (m1, m2, m4) were fixed at the generator, which
is the right layer — `DynVmax` now floors, `ArmErrMaxB` is a derived macro, `EeHostHiFps` is selected by
`max(..., key=...)` rather than typed — so none of them can silently regress. The new figure asserts
(`assert np.max(_v3) < 800`, data-derived y-limit) are real guards, not tautologies. I did not re-derive the
MCAP-level statistics; I took the campaign JSON as given, as R1 verified those against the MCAPs.

---

## Assessment

The author closed sixteen of R2's eighteen items with text I can quote, fixed all three number defects in the
generator rather than in the prose, and held the four-page gate. The remaining work is four sentences.

Three of my four Required items are the same defect seen from different sides: the letter is scrupulous about
its instrument in §III and silent about it in §IV. Restoring `each in its own clock estimate` to the Conclusion
(**R1**), printing the 0.6-µs stamp quantization floor the generator already computes (**R2**), and changing
`removed` to `reduced ... to the stamp resolution` (**E2**) convert the capture section from a claim a hostile
referee can break into a bounded measurement a referee can check. **R3** and **R4** restore two disclosures that
were lost as collateral in R2's equal-cut accounting — a figure's selection rules and the attempted-record count.

I am not asking for a cross-camera skew measurement on the capture build, an exposure-timing experiment, a
repeat A/B, an external 3-D reference, more cameras, or a denser scene. The narrowed characterization claim is a
real contribution at this venue and the data behind it reproduce exactly. The paper fails only where it states
its own result more confidently than its own Limitations section allows — and that is one clause in one sentence.

VERDICT: MINOR REVISION
