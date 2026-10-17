# Independent review of revision 12, draft 4 — R5 (confirming referee)

Reviewer R5, IEEE Sensors Letters. Called after R4's MINOR REVISION to decide whether the author's response
closes it. Read `paper/main.tex` (draft 4), the compiled `review/rev12-draft4.pdf` and its extracted text
start to end, `figures/numbers.tex`, both generated tables, R4's report `review/REVIEW_rev12_R4.md`, and the
author's response commit `9859f33` (`git show HEAD -- paper/main.tex`, 14 lines changed, 7 hunks).
`pdfinfo review/rev12-draft4.pdf` → **Pages: 4** (612 x 792 pts letter, 160 987 bytes).
Only this file was written. No manuscript, script, figure or data file was created or modified, nothing was
committed, and no subagent was spawned.

**Summary judgment.** All four Required items and all three Errors are closed, each with text I can quote from
the compiled PDF, and the four-page gate held. The three fixes R4 priced against equal cuts were taken as
costed (one cut was waived and the page count survived anyway). Reading the letter front to back as a referee,
I find no claim that exceeds the Limitations section, no number that disagrees between abstract, body, tables,
captions and conclusion, and two sentences a careful reader can misparse — both one-word copy-edits with no
effect on any measurement, neither of them a condition of acceptance.

---

## R4 closure

| R4 item | Status | Verbatim current text (draft 4) |
|---|---|---|
| **R1 / E1** — Conclusion states the capture result as an unqualified cross-camera fact, contradicting Limitations | **CLOSED** | Conclusion: `In a four-camera infrared tracker, a latched frame-start stamp with a timer-started trigger brought the delay-removed cross-camera spread of trigger-to-frame-start delays to a few microseconds, each in its own clock estimate.` The qualifier is restored verbatim as R4 drafted it. **Equal cut taken exactly as priced:** `, far above the delay-removed spread` is gone from the Row-readout paragraph, which still opens `The row offset is larger than both terms.` Net 0. The Conclusion now agrees with all three standing disclaimers (`Both share one clock estimate, so the numbers measure delay consistency, not cross-camera alignment.`; `each in its own clock estimate` in §IV; `cross-camera skew on the capture build was not measured` in §IV and Limitations). |
| **R2 / E3** — capture headline has no stated measurement floor although the generator computes it | **CLOSED** | §IV Hardware path, new final sentence: `Stamps are integer microseconds, so quantization alone gives an expected range of \QuantRange\us{} over four cameras.` Renders `Stamps are integer microseconds, so quantization alone gives an expected range of 0.6 µs over four cameras.` `\QuantRange` went from 0 uses to 1. The comparison is apples-to-apples: $(n-1)/(n+1)=0.6$ is the expected **range** of four independent unit-quantization errors and 1.4 µs is the median **range** (max − min) across the four cameras, so the headline now sits against its own instrument floor. The generator's `assert float(N["QuantRange"]) < float(N["HwJitMed"])` is now an assertion about a number the reader can see. |
| **R3** — Fig. 3(b) caption does not disclose its selection rules | **CLOSED** | Caption: `... median and interquartile range per 100-mm/s bin. Dots are single distances, all shown. The \DynExcl{} reconstructions at or below 20\,mm/s and \DynTrim\,s at each sweep end are excluded.` Renders `The 253 reconstructions at or below 20 mm/s and 0.3 s at each sweep end are excluded.` **Both equal cuts taken:** the body sentence is now `This covers 3,760 of 4,013 in-sweep reconstructions.` (the `excluding ... at or below 20 mm/s` clause moved to the caption) and `LEDs were matched by the body geometry with a reprojection gate.` (the trim clause moved to the caption). The arithmetic stays visible to the reader: 4 013 − 3 760 = 253, the caption's number. The panel is now readable alone. R4's optional trailing words `speed is self-reported` were not added; the caption's `tracked speed` plus the body's `reconstructed offline from the recorded centroids` carry it, and R4 had already called `tracked speed` the right word. Not a residual defect. |
| **R4** — attempted record count deleted, repeatability claimed over a selected subset | **CLOSED** | §III Method: `Follower edges (HIGH width 40--65\,ms) are matched one-to-one to reference edges within $\pm0.5$\,s, without outlier removal or detrending. Analyzer time-outs left nine of fifteen planned records.` Survivorship is now visible two paragraphs above `The result held over four live-FTM records (C1 and H1--H3, two sessions, H builds not archived).` The priced equal cut (`The no-sync offset is an arbitrary boot phase.`) was **not** taken — the sentence survives at `The no-sync offset is an arbitrary boot phase.` — and the PDF is still 4 pages, so the gate is met without it. No action needed. |
| **E2** — `removed the variable term` overstates the measured result | **CLOSED** | §IV opening: `The hardware path reduced the variable term of the capture delay to a few microseconds (Table~\ref{tab:capture}).` `removed` is gone; `reduced ... to a few microseconds` is the measured statement (1.4 µs median, 2.9 µs p95, 3.7 µs p99). The author chose `to a few microseconds` over R4's `to the stamp resolution`; with the new quantization sentence eight lines later the floor is now stated anyway, so the weaker verb is no longer unbounded. I grep the remaining verbs in §III–§IV and find no other unqualified claim (`brought ... to a few microseconds, each in its own clock estimate`, `fell to`, `left a median`, `lagged`, `reduced`). |

R4's **m11** (stale macros in `numbers.tex`) was explicitly not a condition of acceptance and remains open;
it is invisible in the PDF. R4's seven caveat rows (wrap bug as fixed bug, cross-camera skew disclaimer,
self-consistency framing, single paired run, no exposure causal claim, no MCPWM-vs-GPTimer ranking, no prices)
are untouched by `9859f33` and still present; I re-checked each in the draft-4 text.

**No regression introduced by this commit.** The seven hunks only add the two disclosure sentences, restore one
qualifier, swap one verb, extend one caption and delete the two clauses they were costed against. No number,
table, figure, macro or reference changed, and `figures/numbers.tex` is untouched in HEAD.


---

## Remaining issues

Read the compiled text once, start to end, as a referee deciding accept vs. minor revision. Three items, all
non-blocking: none is an overclaim against Limitations, none changes a measurement, and each fix is costed
against an equal cut so the four-page gate is untouched. I list them so the author can take them at proof
stage; I do **not** make acceptance conditional on any of them.

**(b) One statistic in §III is pooled over two records while the number it is compared against is one record,
and the pooled value appears in no table row.**

> Quote (§III, Five clock sources): `Over 60\,s, holdover (SD 0.70, max 1.94\us{}) and live FTM (SD 0.67, max 1.69\us{}) were indistinguishable.`

> Problem: Table 2 lists FTM holdover as C1 SD 0.63 / max 1.62 and C2 SD 0.77 / max 1.94. The printed 0.70 is
> the two records pooled ($\sqrt{(0.63^2+0.77^2)/2}=0.70$) and 1.94 is their joint maximum, but 0.67 / 1.69 is
> the **C1 live-FTM row alone** — the paragraph says so three sentences earlier (`Live FTM (one record, $n{=}180$ offsets)`).
> A referee who checks the sentence against the table finds no row reading 0.70 and cannot tell that the two
> sides of the comparison have different $n$. The conclusion (indistinguishable) survives either way: C1-vs-C1
> is 0.63 vs 0.67, which is if anything a stronger statement of the same claim. This is a traceability defect,
> not a wrong number.

> Fix (same length, 2 words changed): `Over 60\,s, holdover (SD 0.63--0.77, max 1.94\us{}) and live FTM (SD 0.60--0.67, max 1.94\us{}) were indistinguishable.`
> Both sides then read directly off Table 2's four live-FTM and two holdover rows and the ranges overlap, which
> is the point being made. **Equal cut:** none needed (the replacement is one character shorter in the PDF);
> if the line reflows, drop `over unequal counts` (3 words) from the preceding sentence, which the new ranges
> make explicit.

**(c) The new Fig. 3(b) caption coordinates two exclusions of different kinds under one noun and one count.**

> Quote (caption): `The 253 reconstructions at or below 20\,mm/s and 0.3\,s at each sweep end are excluded.`

> Problem: `The 253 reconstructions at or below 20 mm/s and 0.3 s at each sweep end` reads on first pass as one
> noun phrase with two modifiers — 253 reconstructions that are both slow and near a sweep end — which would
> make 253 the total exclusion count. It is not: 253 is the speed filter alone (4 013 − 3 760 = 253 against the
> body's `This covers 3,760 of 4,013 in-sweep reconstructions.`), and the 0.3-s end trim is applied *before*
> that count, upstream in the generator, so its casualties are in neither number. A reader reconstructing the
> population from the caption will under-count the exclusions. The disclosure R4 asked for is present and
> correct; only the coordination is ambiguous.

> Fix (one word longer, one shorter — net 0): `Reconstructions at or below 20\,mm/s (\DynExcl{} of \DynInSeg{}) and \DynTrim\,s at each sweep end are excluded.`
> **Equal cut:** delete `of \DynInSeg{}` if the caption reflows; the body sentence two lines below already
> prints `3,760 of 4,013`.

**(c) The abstract's capture headline carries the cross-camera wording without the scope qualifier that the
Conclusion now has.**

> Quote (Abstract): `With a hardware-timer trigger and a hardware-latched frame-start stamp, the cross-camera spread of trigger-to-frame-start delays, after removing each camera's median delay, was \HwJitMed\us{} (median, one \AbDur-s recording per path).`

> Problem: this is the sentence R4 flagged as `partly rescued` by `Cross-camera skew on the capture build was not
> measured.` three sentences later, and the rescue is still three sentences later. It is now the only place in
> the letter where the cross-camera statistic appears without `each in its own clock estimate` adjacent to it
> (§IV has it twice, the Conclusion has it as of `9859f33`, Table 3's title carries it as `in Each Node's Own
> FTM Clock Estimate`). A reader who quotes the abstract alone — which is what indexing services propagate —
> gets the unscoped version. I rate this below R4's R1 and do not require it: unlike the old Conclusion, the
> abstract **does** contain its own denial within the same paragraph, and Sensors Letters abstracts are
> hard-capped, so the author may reasonably judge the words better spent elsewhere.

> Fix (6 words, if the abstract word budget allows): `..., was \HwJitMed\us{} in each camera's own clock estimate (median, one \AbDur-s recording per path).`
> **Equal cut:** delete `Row-by-row readout after the sensor's global reset shifts each marker's time.` →
> `Row-by-row readout after the sensor's reset shifts each marker's time.` (1 word) and
> `Software triggering and stamping gave \SwJitMed\us{}.` → `Software triggering and stamping gave \SwJitMed\us{} on the same run.` is **not** needed;
> take the 5 remaining words from `Clock alignment was measured separately on earlier firmware with the cameras idle, from one logic-analyzer pulse per second per node.`
> → `Clock alignment was measured separately on earlier firmware with the cameras idle, one logic-analyzer pulse per second per node.` (1 word) plus
> `a model of the exposure leaves a median per-marker uncertainty of \RowHalfMs\,ms` → `the exposure model leaves a median per-marker uncertainty of \RowHalfMs\,ms` (3 words). Net 0.
> **Re-run `pdfinfo` after any of these reflow the abstract block rather than assuming the gate holds.**

**Checked and found clean** (recorded so the author does not chase them):
- Every number I could cross-read between surfaces agrees: abstract 1.4 µs / 14 µs = Table 3 `Delay-removed spread, med./p95` row (`14/198`, `1.4/2.9`); abstract SD 0.60–0.67 and max 1.56–1.94 = the four live-FTM rows of Table 2 (0.67/1.69, 0.64/1.56, 0.60/1.62, 0.60/1.94) and the identical pair in the Conclusion and in Table 1's `This` row; abstract 1.6 ms = §IV `1.6 ms median per marker`; abstract 1.6 mm p95 above 500 mm/s = §IV `0.4 mm (p95 1.6 mm) in the 209 reconstructions above 500 mm/s`; §IV `538/540 µs` spread and `538.0 µs` delay range against Table 3's `641–1179` (1178.86 − 640.86 = 538.0); caption 253 = 4 013 − 3 760; `108×` = 182 / 1.69; `$P{=}1/35$ s` against `35 frames/s` throughout; the 12.36-ms readout = 480 × 25.75 µs.
- No claim in the body exceeds Limitations. Every result sentence that could be read as an alignment claim is
  adjacent to its own denial, and the three strongest candidates (`measure delay consistency, not cross-camera
  alignment`, `this check does not bound synchronization error`, `cannot be attributed to the time source alone`)
  are the author's own words, not hedges a referee had to extract.
- The 0.6-µs floor sentence and the 0.41-µs MCPWM quantization sentence now make §III and §IV symmetric about
  their instruments, which was R4's structural objection. Both floors sit below their headline (0.41 < 0.60,
  0.6 < 1.4), so neither undermines the result it bounds.
- Table 2's `L = cameras tracking at ≈50 frames/s` versus 35 frames/s elsewhere is correct as R4 established
  (record L is the earlier `timesync-2026-09-09` session, disclosed in the note). Not a mismatch.
- Four pages confirmed by `pdfinfo` on the committed `review/rev12-draft4.pdf`.

The letter states a narrower claim than its data and says so in five places. The remaining three items are
copy-edits; none would change a reader's understanding of what was measured.

VERDICT: ACCEPT
