# Independent review of revision 12 — R2

Reviewer R2, IEEE Sensors Letters. Independent of R1. Reviewed `main.tex` (Oct 18 04:07), compiled
`review/rev12-draft2.pdf` (4 pages, confirmed by `pdfinfo`) and its extracted text, `figures/numbers.tex`,
both generated tables, `make_figures.py`, and the campaign JSON under
`/mnt/e/Projects/ftm-camera-timesync-dataset/campaign-2026-10-17/`. R1's report and commit `f1d04ed` were read.
Only this file was written. No manuscript, script, figure, data file or commit was created or modified, and no
subagent was spawned.

**Summary judgment.** The revision closes almost every R1 item, the numbers reproduce from the data, and the
page gate now passes. What remains is not arithmetic. The Introduction states a gap the paper does not close,
Table 1 advertises a number the experiments do not support for the system under test, Fig. 3(b) silently clips
its own worst data, and the causal chain from a 2–4 µs timer interrupt to a 641–1179 µs capture stamp is never
bridged for the reader. These are fixable by rewording and one axis limit, within the current page count.

---

## R1 closure

| R1 item | Status | Verbatim current text (or absence) as evidence |
|---|---|---|
| **Fatal 1** — 5-page PDF | **CLOSED** | `pdfinfo review/rev12-draft2.pdf` → `Pages: 4`. Timeline figure removed from `main.tex` (no `\ref{fig:timeline}`, no `\includegraphics{...timeline.pdf}`); `figures/timeline.pdf` survives on disk unused. |
| **Major 1** — software-stamp causation | **CLOSED** | `During the hardware run, the software stamp read by the same driver lagged the latched edge by \LagLo--\LagHi\us{}.` "Most of it" / "mostly" are gone from body and abstract. Abstract now reads `Software triggering and stamping gave \SwJitMed\us{}.` |
| **Major 2** — exposure causation | **CLOSED** | `Their order matched the per-camera exposure settings of this run.` The "so they are fixed per setting" inference and the `\ExpoLo--\ExpoHi` range are gone (`\ExpoLo` now has 0 uses in `main.tex`). |
| **Major 3** — latency normalization | **PARTIAL** | Normalization fixed: `Arrival is taken above the fastest delivery after removing a common host-to-node clock drift fitted to 10-s minima, so the shortest one-way delay is excluded.` Tail reworded: `The tail is delivery variability`. RTT aside deleted. **Still open:** the paragraph is still headed `\textbf{End-to-end latency.}` while the endpoint is centroid-packet arrival at the host, not a 3-D output. R1 asked for the narrower label. |
| **Major 4** — vskip qualification | **CLOSED** | `At 640$\times$480 (VGA) with vertical subsampling by four, the sensor's line-valid output showed 480 rows $t_\text{row}{=}\RowUs$\us{} apart, a \RowSpanMs-ms readout.` |
| **Major 5** — row bound overreach | **CLOSED** | `The host corrects this offset, but the unknown exposure slope leaves up to half of it uncertain in this model (\RowHalfMs\,ms median per marker)`. `\XrowMed`, `\XrowHalf`, `\XrowOverSp`, `\XrowOverJitHw` now have 0 uses in `main.tex`. Conclusion says `The modeled row-readout uncertainty`. |
| **Major 6** — arm attribution | **CLOSED** | `Without an independent reference, the arm and the tracker cannot be separated in these numbers.` Limitations: `the arm's return error limits the absolute check` ("bounds" → "limits"). |
| **Major 7** — arm sampling units | **CLOSED** | `Registered on \ArmCalN{} poses, \ArmVisits{} visits to \ArmPoses{} held-out poses` and `Distances between \PairPoses{} visit-averaged reached poses, which bypass the registration`. |
| **Major 8** — dynamic selection/pooling | **CLOSED** | `the pooled six inter-LED distances deviated from static by \DynErrMed\,mm median`; abstract: `the pooled distances between four infrared emitters`. Selection disclosed: `LEDs were matched by the body geometry with a reprojection gate, and the \DynTrim\,s at each end of a sweep were dropped.` |
| **Major 9** — detectability quotient | **CLOSED** | Sentence deleted (`\DynNoise`, `\DynSkewDetMs` now 0 uses), replaced by `A distance is unchanged by a common time shift, so this check does not bound synchronization error.` |
| **Major 10** — Fig. 4(a) clips C2 | **CLOSED** | Limits now come from the rig: `a0.set_ylim(_cc[:, 1].min() - .9, _cc[:, 1].max() + .6)` → y ∈ [−2.43, 3.85] m, and C2 at (0.343, 3.251) m. The compiled page-3 text contains `C2`, `C3`, `C1`, `C0`. |
| **Major 11** — clock-noise decomposition | **CLOSED** | Reduced to one sentence: `The quantization of two independent 1-\textmu s MCPWM ticks alone has an SD of $\sqrt{2/12}{=}\QuantDiffSd$\us{}, so this output path cannot resolve the sub-100-ns jitter reported for Fine Time Sync \cite{fts}.` Three-cornered-hat gone (`\RefSdLo` 0 uses). |
| **Minor 1** — abstract A/B duration | **CLOSED** | `one \AbDur-s recording per path`. |
| **Minor 2** — row window | **CLOSED** | `Over the full \RowDur-s hardware-path recording` (`\RowDur`=112; file duration 111.906859 s). |
| **Minor 3** — abstract abbreviations | **CLOSED** | `four infrared emitters`, `(95th percentile)`, `Cross-camera skew on the capture build was not measured.` Abstract is 197 words (within 150–250). |
| **Minor 4** — signed vs absolute | **CLOSED** | `We report the signed mean and standard deviation (SD) and the 95th percentile (p95) and maximum of $|$offset$|$.` |
| **Minor 5** — forward figure refs | **PARTIAL** | The navigation paragraph is deleted, but three forward references survive in the compiled PDF. Page 1: `where the 3-D track is triangulated (Fig.~\ref{fig:system})` — Fig. 1 is on page 2. Page 2: `Live FTM gave the smallest offsets of five sources (Table~\ref{tab:sources}, Fig.~\ref{fig:sources})` — both land on page 3. R1's rule was about compiled position, not source order. |
| **Minor 6** — citation-as-noun / long sentences | **PARTIAL** | Conclusion is split and shortened ✔. Still noun-form: `as in the Fine Time Sync project \cite{fts}`. R1 was **right** that there is no semicolon problem: I find zero prose semicolons (all four hits are in `%` comments) and zero prose colons (all hits are the title, a `\thanks`, a section name and a comment). Do not spend effort there. |
| **Minor 7** — defined terms / IQR | **PARTIAL** | IQR expanded: `median and interquartile range per 100-mm/s bin` ✔. The coined term is italicised in prose (`\emph{delay-removed spread}`) and defined there, but the Table 3 note still carries the first *reading-order* definition unitalicised: `Delay-removed spread = spread after subtracting each camera's median delay from the same run (in-sample).` |
| **Minor 8** — timeline "to scale" | **CLOSED** (by deletion) | Figure and caption removed from the manuscript. |
| **Minor 9** — `EeProcUs` / send time | **CLOSED** (by deletion) | The 360-µs preprocessing clause is gone; `\EeProcUs` has 0 uses. Retained: `the centroids left \EeSendMs\,ms after it`. |

**Where I think R1 was wrong or over-reached.** Two places. (i) R1 Minor 6 asked for semicolon/colon cleanup — there was never a prose problem, and R1 says so itself; I confirm and ask the author not to touch it. (ii) R1 Major 2's demand to delete the exposure association entirely was stronger than the evidence needs. A bare ordinal statement ("their order matched the configured exposures in this run") is a legitimate observation, and the current text is exactly that. I would not push it further. Note, though, that gain is also confounded (`tune-before.txt` gains are 4, 16, 4, 16 for nodes 0–3, which does **not** track the delay order) — a one-clause "gain was not varied with it" would make the non-claim airtight, but I do not require it.

---

## Fatal

**F1. The Introduction promises an external measurement the paper never makes, and the abstract's framing rests on that promise.**

> Quote: `What is missing is an external measurement of how closely FTM-aligned camera nodes act together. A node clock can be aligned to a microsecond while the capture path still adds a variable delay. This letter measures the two terms separately and contributes (1) an external characterization of FTM clock alignment on a fixed output path, with a timer-backend study and a five-source comparison, and (2) a same-session comparison of software and hardware capture timing in a working infrared tracker built on OV5640 sensors.`

> Problem: the stated gap is *external* observation of *camera nodes acting together*. Neither contribution supplies it. Contribution (1) is external (logic analyzer) but is GPIO pulses on **earlier firmware with the cameras idle** — the paper says so twice (`Clock alignment was measured separately on earlier firmware with the cameras idle`; `H builds not archived`). Contribution (2) is on the camera build but is **internal**: every capture number lives in each node's own FTM estimate, as the paper correctly warns (`Trigger and stamp share one clock estimate, so these numbers measure delay consistency, not cross-camera alignment.`) and as Limitations concedes (`cross-camera skew on the capture build were not measured`). So the gap sentence is the one sentence in the paper that the experiments cannot touch, and it is the sentence that licenses the abstract's opening move (`This letter characterizes a wireless alternative for low-cost infrared tracking.`). A referee who reads only the Introduction and abstract will conclude that four cameras were shown to fire together to ~1.4 µs. They were not. This is a contribution-versus-evidence mismatch at the top of the paper, not a wording nit, and it is the only item I consider blocking.

> Fix: rewrite the gap sentence to the gap you actually close, in the same number of words. Suggested, 44 words vs the current 46: `What is missing is a separate account of the two terms that a wireless camera node adds. A node clock can be aligned to a microsecond while the capture path still adds a variable delay. This letter measures each term on its own build and contributes ...` Then make the abstract's first two sentences name the object: `This letter characterizes the clock and capture timing of a wireless alternative`. **No page cost** (net −2 words). Do not fix this by adding a cross-camera skew experiment at this stage — the narrowed claim is publishable as is.

---

## Major

**M1. Table 1 puts an idle-firmware GPIO number in the row labelled "This", next to competitors' system-level numbers, and the caption's disclaimer does not cover the asymmetry.**

> Quote: `This & ESP32-S3 & FTM fit (MAC HW) & GPIO, LA & \begin{tabular}[t]{@{}l@{}}SD \LiveFourSdLo--\LiveFourSdHi\us{},\\ max \LiveFourMaxLo--\LiveFourMaxHi\us{}\end{tabular}` with note `Observables differ, so rows are not a ranking.`

> Problem: three separate fairness defects. (a) The "This" statistic is from records with the cameras **idle** and on **earlier, partly unarchived firmware** (`H builds not archived`), while the paper's subject is a camera system — the table never says this, so the row over-represents the contribution. The paper even has the honest alternative on hand: record L, cameras tracking, SD 0.89 µs, max 2.75 µs. (b) The `\cite{fts}` row reads `jitter$^c$, ${<}100$\,ns`, visually better than "This", while the body states this output path **cannot resolve** that regime (`this output path cannot resolve the sub-100-ns jitter reported for Fine Time Sync`). Footnote `$^c$` covers provenance but not the measurement-floor asymmetry, so the table implies a loss the data cannot adjudicate. (c) `\cite{song2025}` is `p99$^b$, ${\le}1$\us{}` at 100 % load against an idle-node number here. A "rows are not a ranking" disclaimer does not neutralise a column literally headed `Statistic, value`.

> Fix: add `, idle` to the Observable cell (`GPIO, LA, idle`) and extend the existing footnote by one clause: `Our row is from GPIO records with the cameras idle on earlier firmware; the output path quantizes at 1 µs.` **Equal cut:** delete the now-redundant parenthetical `(two further builds, one reference restart)` from the Table 2 note (7 words) and the clause `and source order was only partly counterbalanced` (7 words) from the Method paragraph, which duplicates the dataset README. Net neutral.

**M2. The logic chain breaks between the trigger and the capture stamp — a reader cannot explain the 641 µs floor from anything in the text.**

> Quote: `A capture trigger is started by the timer's alarm interrupt, so only the interrupt latency (\FireLo--\FireHi\us{}) separates them.` followed, two sections later, by `Delay (per-camera medians) 1228--1767 / 641--1179` (Table 3) and `Delay = slot to capture timestamp`.

> Problem: the System section tells the reader the trigger is within 2–4 µs of the shared instant. Table 3 then reports 641–1179 µs from slot to stamp, with no sentence anywhere saying where the ~640 µs floor comes from (I²C transaction time, sensor FREX-to-VSYNC response, exposure). This is the clock → capture → row → 3-D chain's weakest link, and it is the one a sensors/instrumentation reader will stop at, because without it the 538 µs inter-camera fixed difference also has no physical home. The paper hints at it once — `Their order matched the per-camera exposure settings of this run` — but never says that the delay *is* dominated by sensor-side response and exposure.

> Fix: one sentence at the end of §II-D, 22 words: `The stamp is the VSYNC edge, so this delay includes the I\textsuperscript{2}C transaction, the sensor's FREX response and its exposure, not only the interrupt.` **Equal cut:** delete `and groups by that time \cite{rollingsync2017}` is needed, so instead cut from §III Method the clause `Analyzer time-outs left nine of fifteen planned records` (9 words) and from §IV the sentence `The timestamp is the VSYNC edge, not the exposure instant.` (10 words), which the new sentence subsumes. Net ≈ −3 words.

**M3. Fig. 3(b) clips the worst data it is plotting, and neither the caption nor the axis says so.**

> Quote: caption `(b) Deviation of the six inter-LED distances of the four-LED marker from static vs.\ speed, median and interquartile range per 100-mm/s bin.` Generator: `a1.set_ylim(-.05, 2.5)`.

> Problem: I recomputed the plotted population from `dynamic.json` + `dynamic-wide.json` with the generator's own filter. The pooled pair-error maximum is **4.536 mm** and the per-slot maximum p95 is **2.110 mm**. The axis stops at 2.5 mm, so every point the body's own sentence `No distance deviated by more than 5\,mm (max \DynErrMax\,mm)` refers to is invisible, and the scatter layer (`a1.plot(_v3, _de, "."...)`) is silently truncated. A figure that hides its tail while the text quotes the tail is a self-sufficiency failure and, to a hostile reader, looks deliberate. The caption also omits everything needed to read the panel alone: the speed is the tracker's **own** central-difference speed (not an independent reference), slots below 20 mm/s are excluded, and 0.3 s is trimmed at each sweep end.

> Fix: set the limit to the data (`a1.set_ylim(-.05, 4.7)`) or state the clip in the caption. Add to the caption, 13 words: `Speed is the tracked speed; slots below 20 mm/s and 0.3 s at each sweep end are excluded.` **Equal cut:** drop the body sentence `This covers \DynN{} of \DynInSeg{} reconstructed in-sweep slots, excluding \DynExcl{} below 20\,mm/s.` into the caption's place is wrong — instead cut `A strobe at the global reset or a global-shutter sensor would remove it.` (14 words) from the row-readout paragraph, which is future work already implied by Limitations.

**M4. The abstract's headline number is a cross-camera statistic worded as a per-node property.**

> Quote: `the trigger-to-frame-start delay of each node was consistent to \HwJitMed\us{} (median cross-camera spread after removing each camera's median delay, one \AbDur-s recording per path)`.

> Problem: "the delay **of each node** was consistent to 1.4 µs" states a per-node stability. 1.4 µs is the **cross-camera range** of four stamps in a slot after per-camera medians are removed — an in-sample, four-node statistic. The parenthetical repairs it for a careful reader, but the main clause is what gets quoted, and it reads as "four cameras agree to 1.4 µs", which is exactly the claim the body spends two sentences denying. Compounding it, the body paragraph repeats the per-node framing: `The hardware path made each node's \emph{trigger-to-frame-start delay} consistent to a few microseconds in its own clock estimate.`

> Fix: make the main clause the measured quantity, 2 words shorter: `the cross-camera spread of trigger-to-frame-start delays, after removing each camera's median delay, was \HwJitMed\us{} (median, one \AbDur-s recording per path)`. Apply the same change to the Conclusion's second sentence. **No page cost.**

**M5. "Live FTM gave the smallest offsets of five sources" is contradicted eight lines later.**

> Quote: `Live FTM gave the smallest offsets of five sources (Table~\ref{tab:sources}, Fig.~\ref{fig:sources}).` and `Over 60\,s, holdover (SD \HoldSD, max \HoldMax\us{}) and live FTM (SD \LiveSD, max \LiveMax\us{}) were indistinguishable.`

> Problem: the paragraph's topic sentence asserts a winner, then the same paragraph says two of the five are indistinguishable, and a third paragraph says the comparison `characterizes the affine model and output path, not live updating`. The margin is 0.67 vs 0.70 µs SD on an output path whose quantization alone is 0.41 µs — the paper's own number. So "smallest" is within noise and the opening claim is unsupported by the paper's own error floor. A reader cannot tell whether the section's claim is "FTM wins" or "FTM and holdover are tied, far below the software sources".

> Fix: change the topic sentence to the claim the data support, same length: `Live FTM and its frozen model gave offsets two to five orders below the software-stamped sources (Table~\ref{tab:sources}, Fig.~\ref{fig:sources}).` **No page cost.**

**M6. The method is not reproducible from the text at two load-bearing points.**

> Quote: `Every node fires the OV5640 frame-exposure (FREX) trigger at slot $kP$ of its shared-clock estimate` and `The host stamps each marker at the full slope, $t = t_0 + y\,t_\text{row}$`.

> Problem: (a) $P$ is never given a value anywhere in the paper. The reader must infer 1/35 s ≈ 28.6 ms from `\AbFps` in a different section, and the GPIO section uses a 1-s slot instead, so "slot" silently means two different periods. (b) $y$ is never defined. After the vskip-4 correction the only consistent reading is the **output-row index** (0–479), but a reader who just read "vertical subsampling by four" will reasonably guess a sensor-row index and be off by 4×. That is precisely the factor-of-four trap the vskip disclosure was added to prevent.

> Fix: two insertions totalling 11 words. In §II-D: `at slot $kP$ ($P{=}1/\AbFps$\,s here)`. In §II-E: `where $y$ is the output-row index`. **Equal cut:** delete `Single-sample glitches change no qualified edge.` from the Table 2 note (7 words) and `(inter-channel skew ${\le}1$ sample)` from §III Method (5 words) — the 62.5-ns resolution already bounds both.

---

## Minor

**m1.** Quote: `In sweeps up to \DynVmax\,mm/s` (`\DynVmax`=710) | **Problem:** the generator is `round(_vmax, -1)` and the true maximum included tracked speed is **712.19 mm/s**. Rounding a reported *maximum* downward states a bound the data exceed. | **Fix:** print `712`, or write `up to about 710 mm/s`.

**m2.** Quote: `Repeat visits to one pose were \ArmRepeat{} and \ArmRepeatB\,mm apart (medians).` | **Problem:** "one pose" is wrong. `repeat_ir_dist_median_mm` is the median between-visit tracked displacement over **all 18 commanded poses** (2 repeats each). As written it reads as a single-pose repeatability figure. | **Fix:** `Between-visit tracked displacements had medians of 3.4 and 4.8\,mm.`

**m3.** Quote: `gave a tracked-minus-reported tool residual of \ArmErrMed\,mm median (max \ArmErrMax\,mm), and \ArmErrMedB\,mm in a repeat run after re-homing.` | **Problem:** asymmetric reporting. Run 1 gets its maximum (7.5 mm), run 2 does not — and run 2's maximum is **10.38 mm**, the worse of the two. Reporting the max only for the better run is the kind of selection a referee notices. | **Fix:** `3.6\,mm median (max 7.5\,mm), and 5.0\,mm (max 10.4\,mm) in a repeat run after re-homing.` Costs 4 words; cut `with its own calibration` (4 words) from the preceding sentence, which `Registered on 12 poses` already implies.

**m4.** Quote: `and \EeHostLo--\EeHostHi\,ms median from \EeRateLo{} to \AbFps{} frames/s` (renders `29.1–32.1 ms median from 20 to 35 frames/s`) | **Problem:** the ranges run in opposite directions, so the sentence reads as 20 fps → 29.1 ms and 35 fps → 32.1 ms. The data are the reverse: 20 fps = 32.08 ms, 30 fps = 29.36 ms, 35 fps = 29.12 ms. | **Fix:** `and 32.1\,ms at \EeRateLo{} frames/s`.

**m5.** Quote: `The host corrects this shift, and a model of the exposure leaves up to \RowHalfMs\,ms (median) uncertain.` (abstract) | **Problem:** "up to X (median)" is self-contradictory — an upper bound cannot be a median. The underlying quantity is the median over markers of a modelled per-marker half-offset. | **Fix:** `and a model of the exposure leaves a median per-marker uncertainty of \RowHalfMs\,ms.`

**m6.** Quote: `This covers \DynN{} of \DynInSeg{} reconstructed in-sweep slots, excluding \DynExcl{} below 20\,mm/s.` | **Problem:** "slot" is now the paper's third distinct unit — a 1-s GPIO pulse interval (§III), a 28.6-ms capture period (§II-D, Table 3), and here a reconstructed analysis sample. Also the filter is `20 < speed`, so the 253 excluded rows are at **or below** 20 mm/s (I confirm all 253 are ≤20, none ≥800). | **Fix:** use `reconstructions` here and reserve "slot" for the trigger period; write `at or below 20\,mm/s`.

**m7.** Quote: `\caption{Absolute follower-minus-reference offset per clock source (C1+C2).` | **Problem:** the figure cannot be read alone. `C1`/`C2` are defined only in Table 2's note, and the boxes pool unequal samples — Live FTM is one record (n=180, the generator asserts exactly one `mcpwm:ftm` run in the campaign) while AP TSF and holdover are two (n≈358). A box plot that does not disclose 2:1 unequal n invites the wrong read of the whisker lengths. | **Fix:** `(campaign blocks C1 and C2; $n{=}180$ for live FTM, $n{\approx}358$ for the two-record sources)`.

**m8.** Quote: `In the \emph{hardware path}` / `In the \emph{software path}` vs `the capture build`, `the current build`, `current firmware`, `build \texttt{842af0eb}` | **Problem:** four names for one artefact across four sections (3× "capture build", 1× "current build", 1× "current firmware", 1× the hash). A reader tracking which claims apply to which firmware has to hold all four in mind. | **Fix:** pick `capture build` and use it everywhere, with the hash given once in Data and Code Availability (where it already is).

**m9.** Quote: `Delay-removed spread = spread after subtracting each camera's median delay from the same run (in-sample).` | **Problem:** Table 3 sits above §IV in the compiled page 3, so the first definition a reader meets is this table note, unitalicised, while the italicised coined term `\emph{delay-removed spread}` appears below it. R1 flagged this; it is still half-done. | **Fix:** italicise the term in the table note and drop the duplicate gloss in the Software path sentence (`, the cross-camera spread after subtracting each camera's median delay` — 10 words saved, which pays for m3).

**m10.** Quote: `Each FTM frame gives four picosecond hardware timestamps $t_1$--$t_4$` | **Problem:** "picosecond" is the field's resolution, not the measurement's. Adjacent to a 0.6-µs result, it reads as an accuracy claim. | **Fix:** `four hardware timestamps $t_1$--$t_4$ in picosecond units`.

**m11.** `figures/numbers.tex` ships 203 macros of which a large fraction are unused by the current `main.tex` (`\QuantRange`, `\EeSlotMs`, `\XrowMed`, `\XrowHalf`, `\ArmCalRms`, `\ArmStaticSd`, `\PairMed`, `\LagMeanLo/Hi`, `\DynNoise`, `\DynSkewDetMs`, `\ExpoLo/Hi`, `\RefSdLo/Hi`, `\DynBig`, the whole `\Wr*`/`\Wh*`/`\Lnine*`/`\Lelev*` families). Harmless to the PDF, but the next revision will reach for a stale macro from a retired analysis. | **Fix:** prune or section-comment them in the generator. Not a condition of acceptance.

---

## Reverse outline

Topic sentence per paragraph, against the claim its section is making. ✔ = opens with its point and carries one message.

**I. Introduction**
1. `Triangulating a marker from several cameras requires simultaneous views, since at 1 m/s a marker moves 1 mm per millisecond.` — ✘ **two messages**: the timing requirement *and* a four-sentence survey of low-cost alignment. The opener is the right point; the related work should not be in the same paragraph as the motivation. Low priority given the page gate.
2. `Wireless nodes are hard to align because each runs on its own crystal and all share one contended 2.4-GHz channel.` — ✔
3. `IEEE~802.11 FTM, designed for ranging, gives better stamps because the radio's MAC firmware stamps its frames below the host stack.` — ✔ and it earns its ending (`FTM synchronization on the ESP32 is therefore not new here`).
4. `What is missing is an external measurement of how closely FTM-aligned camera nodes act together.` — ✘ **does not map to the section's deliverable.** See **F1**. This is the only topic sentence in the paper that the experiments contradict.

**II. System**
5. `Each node is an ESP32-S3 (240\,MHz, 8\,MB PSRAM) with an OV5640 sensor behind an 850-nm IR-pass filter.` — ✔
6. `One node is the FTM responder and opens a radio-only auxiliary AP on the hotspot's channel.` — ✔
7. `Three details proved essential.` — ✘ **meta-opener, no point.** It announces a count instead of the claim. The claim is available: "The fit is only correct in the MAC clock domain with epoch-extended counters." Also three messages by construction — acceptable here only because they are genuinely one theme (what breaks the fit).
8. `To act at a shared time $T$, a node inverts (1) to the local time $\ell^* = (T-b)/a$ and arms a hardware timer.` — ✔
9. `Every node fires the OV5640 FREX trigger at slot $kP$ of its shared-clock estimate.` — ✔
10. `In the \emph{hardware path}, the FREX register write is preloaded into the I\textsuperscript{2}C controller and started by a hardware-timer alarm interrupt.` — ✔
11. `In the FREX mode used (register 0x3B07${}={}$0x01), the trigger resets all rows at once, and the rows are then read out in turn.` — ✔
12. `Row $y$ integrates from the reset to its own readout, so its effective instant moves by $t_\text{row}/2$ to $t_\text{row}$ per row.` — ✔ (best paragraph in the paper: claim, mechanism, consequence, limit, in four sentences)

**III. Clock Layer**
13. `\textbf{Method.} Every node drives a 50-ms pulse on GPIO pin 41 once per predicted shared second.` — ✔ (labelled method, exempt)
14. `Live FTM gave the smallest offsets of five sources.` — ✘ **contradicted within the paragraph**, see **M5**. The paragraph also carries four messages (result, how the sources differ, how the read paths differ, what AP TSF's row means).
15. `Live FTM (one record, $n{=}\LiveN$ offsets) had \TsfSdRatio$\times$ lower SD ... than AP TSF.` — ✘ **four messages**: the ratio, the confound caveat, the no-sync aside, the holdover equivalence, then a scope statement. Each is worth keeping; they are three paragraphs' worth of claim in one.
16. `\textbf{Repeatability.} The result held over four live-FTM records.` — ✔
17. `The quantization of two independent 1-\textmu s MCPWM ticks alone has an SD of $\sqrt{2/12}{=}\QuantDiffSd$\us{}.` — ✔ (and it correctly ends in the comparison with [24])
18. `\textbf{Timer backends.} The edge generator matters as much as the clock.` — ✔ **best topic sentence in the paper.** It states the claim, the rest measures it.
19. `\textbf{Residuals are not alignment.} A clock-domain mix-up and a since-fixed counter-wrap bug both left the fit residuals small while the outputs were off by milliseconds.` — ✔

**IV. Capture Layer**
20. `Table~\ref{tab:capture} compares the two capture paths in two consecutive \AbDur-s tracking recordings of one session.` — ✘ **opens with a float reference, not a point.** The section's claim is "a hardware trigger and latched stamp remove the capture path's variable term"; the paragraph instead opens with bookkeeping and then delivers three caveats. Rewrite the opener as the claim and keep the caveats where they are.
21. `\textbf{Software path.} The software path left a median \emph{delay-removed spread} of \SwJitMed\us{}.` — ✔
22. `\textbf{Hardware path.} The hardware path made each node's \emph{trigger-to-frame-start delay} consistent to a few microseconds in its own clock estimate.` — ✔ (but see **M4** on the per-node wording)
23. `\textbf{Clock and capture terms.} The two terms come from different builds and are not summed.` — ✔
24. `\textbf{Row-readout offset.} The row offset is larger than both terms.` — ✔
25. `\textbf{End-to-end latency.} Latency was probed separately in the shipped low-latency mode.` — ✘ **method opener for a results paragraph**, and the label overstates the endpoint (**R1 Major 3, partial**). The point is `a slot's last packet reaches the host about one frame period after capture`.
26. `\textbf{3-D self-consistency.} The 3-D output was checked for self-consistency, not accuracy.` — ✔
27. `The sweeps were reconstructed offline from the recorded centroids.` — ✘ **method opener.** The paragraph's point is the result (`moving inter-LED distances stayed within 1.6 mm p95 up to 710 mm/s`); the offline-reconstruction disclosure belongs in sentence two, where it still gets read.

**V. Limitations** — ✔ one message. **VI. Conclusion** — ✔ three sentences, one claim each.

**Net:** 20 of 27 paragraphs open with their point. The seven that do not are items 1, 4, 7, 14, 15, 20, 25, 27 — and only item 4 is a substantive problem (**F1**). Items 20, 25 and 27 are one-sentence reorderings with no page cost. Comma-clause and citation-placement rules are satisfied throughout. No prose semicolons, no prose colons — R1's call stands.

---

## Numbers checked

Recomputed with `~/.local/paperenv/.venv/bin/python` from the campaign JSON, independently of `make_figures.py`'s own asserts. 25 printed quantities checked, one defect found.

| # | Printed | Macro | Source | Recomputed | Verdict |
|---|---|---|---|---|---|
| 1 | 1.4 / 2.9 µs | `HwJitMed`/`HwJitPn` | `ab/tracking_ab.stats.json` hw | 1.428574 / 2.857132 | ✔ |
| 2 | 3.7 µs (p99) | `HwJitPnn` | same | 3.714294 | ✔ |
| 3 | 14 / 198 µs | `SwJitMed`/`SwJitPn` | same, sw | 13.714294 / 197.750008 | ✔ |
| 4 | 538 / 540 µs | `HwSpMed`/`HwSpPn` | same, hw | 538.0 / 540.0 | ✔ |
| 5 | 540 / 573 µs | `SwSpMed`/`SwSpPn` | same, sw | 540.0 / 573.0 | ✔ |
| 6 | 641–1179 µs | `HwDelayLo/Hi` | same, hw per-camera | 640.857, 641.0, 750.571, 1178.857 | ✔ |
| 7 | 1228–1767 µs | `SwDelayLo/Hi` | same, sw per-camera | 1228.429, 1228.857, 1352.714, 1766.571 | ✔ |
| 8 | 538.0 µs | `HwDelayRange` | same | 1178.857 − 640.857 = 538.000 | ✔ |
| 9 | 99.6 / 100.0 % | `SwYield`/`HwYield` | same | 0.9955556 / 1.0 | ✔ |
| 10 | 25.75 µs, 12.36 ms | `RowUs`/`RowSpanMs` | `capture.stats.json` hw | 25750 ns, 12360.0 µs | ✔ |
| 11 | 112 s | `RowDur` | same | 111.906859 s | ✔ |
| 12 | 3.2 ms / 1.6 ms | `RowMedMs`/`RowHalfMs` | same, `C_marker_row_time_us` | 3196.219 µs → 3.196 / 1.598 | ✔ |
| 13 | 18.2 ms | `EeReadyMs` | `latency/fast/...stats.json` 35 fps | 18218 µs | ✔ |
| 14 | 18.6 ms | `EeSendMs` | same | 18580 µs | ✔ |
| 15 | 29.1 / 60.6 ms | `EeHostMed`/`EeHostPn` | same | 29121.25 / 60616.125 µs | ✔ |
| 16 | 29.1–32.1 ms | `EeHostLo/Hi` | 35 / 30 / 20 fps | 29121.25 / 29363.125 / 32075.625 µs | ✔ value, ✘ **direction reversed in prose — m4** |
| 17 | 9.2 ms | `EeSpreadMed` | same, 35 fps | 9246.25 µs | ✔ |
| 18 | 3.6 / 7.5 mm | `ArmErrMed`/`ArmErrMax` | `arm-reference.json` | 3.600672 / 7.498545 | ✔ |
| 19 | 5.0 mm | `ArmErrMedB` | `arm-reference-2.json` | 5.009060 (max 10.378968, **unreported — m3**) | ✔ |
| 20 | 3.4 / 4.8 mm | `ArmRepeat`/`ArmRepeatB` | both runs | 3.442711 / 4.823049 | ✔ value, ✘ **"one pose" mislabel — m2** |
| 21 | 1.8 mm RMS, 136 pairs, 17 poses, 35–185 mm | `PairRms`/`PairN`/`PairPoses`/`PairLo/Hi` | `acc_arm_pairs.json` | 1.756105, 136, 17, 35.0–184.773 | ✔ |
| 22 | 12 poses | `ArmCalN` | `arm-reference.json` calibration | 12 points, RMS 1.579 mm | ✔ |
| 23 | 0.5 / 1.6 mm, max 4.5 mm | `DynErrMed`/`DynErrPn`/`DynErrMax` | `dynamic.json` + `dynamic-wide.json`, re-filtered | 0.518177 / 1.632061 / 4.536420 | ✔ |
| 24 | 209 slots, 0.4 / 1.6 mm | `DynHiN`/`DynHiMed`/`DynHiPn` | same, speed ≥ 500 | 209, 0.442583 / 1.614369 (per-slot-max p95 2.110) | ✔ |
| 25 | 3,760 of 4,013, 253 excluded, up to 710 mm/s | `DynN`/`DynInSeg`/`DynExcl`/`DynVmax` | same | 3760 / 4013 / 253 (all ≤20 mm/s, none ≥800); **max speed 712.190646** | ✔ counts, ✘ **710 understates the maximum — m1** |

Also spot-checked and correct: `\TsfSdRatio` 21.3006/0.6724 = 31.7 → 32; `\TsfPnRatio` 39.312/1.313 = 29.9 → 30; `\TsfMaxRatio` 182.188/1.688 = 107.9 → 108; `\LiveFourSdLo/Hi` 0.60/0.67 and `\LiveFourMaxLo/Hi` 1.56/1.94 against the four live rows of `table_records.tex`; `\LoadSD`/`\LoadMax` 0.8855/2.750 → 0.89/2.75; the per-follower means `$-0.52$ to $+0.30$` against `follower_means` (min −0.5230, max +0.3020); `\QuantDiffSd` √(2/12) = 0.4082 → 0.41; backend SDs 25.7097 / 1.08 / 0.52 µs with the 50× and 24× ratios.

**Defects found: three, all in prose rather than in generation (m1, m2, m4).** The generation chain itself is sound — every macro I recomputed matched its source file, and the generator's own asserts are non-trivial guards rather than tautologies. I did not re-derive the MCAP-level statistics; I took the campaign JSON as given, which R1 already verified against the MCAPs.

---

## Page budget

The PDF is exactly 4 pages and every change above is costed. Net effect of the full set: **F1** −2 words, **M1** neutral, **M2** −3, **M3** neutral, **M4** −2, **M5** 0, **M6** neutral, **m3** neutral (paid by **m9**), **m1/m2/m4/m5/m6/m7/m8/m10** ≈ 0. The paper should reflow unchanged or one or two lines shorter. **Verify the page count after reflowing — do not take it on faith, and do not touch fonts or margins.**

If an extra line is needed, the cheapest remaining cut is `\textbf{Residuals are not alignment.} A clock-domain mix-up and a since-fixed counter-wrap bug both left the fit residuals small while the outputs were off by milliseconds.` (26 words). I would rather keep it — it is the paper's best argument for why external observation matters — so cut `Analyzer time-outs left nine of fifteen planned records, and source order was only partly counterbalanced.` (16 words) first, which belongs in the dataset README.

**Do not cut to make room:** `n{=}1` per arm, 90 s per path, trigger and stamp switched together, the earlier-firmware/idle qualification on the clock numbers, `cross-camera skew on the capture build was not measured`, the vskip-4 qualification, the signed-versus-absolute definition, `A distance is unchanged by a common time shift`, or `Without an independent reference, the arm and the tracker cannot be separated in these numbers.` Those sentences are why this paper is acceptable.

---

## Assessment

The author did the work R1 asked for. Nineteen of twenty-one R1 items are closed with text I can quote, two are partially closed, the page gate passes, and I found no fabricated or stale number in 25 independent recomputations. What is left is a presentation layer that still sells a slightly larger paper than the one that was run: an Introduction that promises an external cross-camera measurement nobody made (**F1**), a comparison table that fields an idle-firmware number against competitors' loaded ones (**M1**), an abstract headline worded as per-node when the statistic is cross-camera (**M4**), a figure whose axis hides its own worst points (**M3**), and a missing sentence that would let a reader get from a 2 µs interrupt to a 641 µs stamp (**M2**). None of these requires new acquisition. All are reword-or-one-line-of-code, and all are costed against an equal cut so the paper stays at four pages.

I am not asking for an exposure-skew experiment, a cross-camera external measurement on the capture build, more cameras, a denser scene, or a repeat of the A/B. The narrowed characterization claim is a real and useful contribution for this venue, and the manuscript already knows where its limits are — it just does not say so in the first 200 words.

VERDICT: MINOR REVISION
