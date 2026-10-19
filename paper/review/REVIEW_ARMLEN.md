# Referee report — "3-D length accuracy" against the Dobot arm

Scope: the abstract's length sentence, the Section IV paragraph `3-D length accuracy`, Limitations
and Conclusion in `paper/main.tex`, the `Length accuracy vs the Dobot's encoders` block in
`paper/make_figures.py`, `paper/figures/numbers.tex`, and the rendered `paper/review/rev17-armlen.pdf`
(4 pages, at the limit). Prior rounds `REVIEW_ARMSPLIT.md` (B1–B4), `REVIEW_ARMSPLIT_R2.md` (B4, N1)
and `REVIEW_WALK.md` (B1–B3, N1). Report only, no file but this one was touched.

Everything numeric below was re-derived with an independent re-implementation from
`campaign-2026-10-17/arm-length.json`, plus `arm-length.stats.json`, `arm-split.stats.json`,
`walk-lengths.json` and `mocap/studio/crates/mocap-io/src/arm.rs` / `server/src/arm_routes.rs`.

---

## 1. Number check — every `Len*` macro reproduces

Re-implemented `arm_length_stats.py` from scratch against the raw rows. Identical to the last digit.

| macro | printed | recomputed from `arm-length.json` | note |
|---|---|---|---|
| `LenRms` | 2.3 | 2.332088 | RMS of `\|tracked_i−tracked_j\| − \|arm_i−arm_j\|` over 990 pairs |
| `LenRel` | 1.3 | 1.330825 | RMS of the same errors each divided by its own length |
| `LenPairs` | 990 | 990 | C(45,2), every pair, none dropped |
| `LenPoses` | 45 | 45 | distinct reached poses after grouping |
| `LenLo` / `LenHi` | 20 / 469 | 19.5692 / 469.3477 | min and max reference length |
| `LenScale` | −0.04 | −0.044702 | 100 × slope of `e` on `L` |
| `LenPn` | 4.7 | 4.691000 | defined in `numbers.tex`, **never used in `main.tex`** (dead macro) |

The `assert` at `make_figures.py:408` (`1.0 < rms < 4.0`, `|scale| < 0.5`, `pairs > 500`) is real and
covers all three headline claims. Good.

Supporting numbers I derived that the paper does not print, all relevant below:

- Slope standard error is **0.074 %**, so `LenScale` = −0.045 ± 0.074 %. The printed scale error is
  **well inside its own uncertainty** — it is a null result, not a measured 0.04 % error.
- The intercept is **−0.61 ± 0.17 mm**, which *is* resolved. Tracked distances run short by a
  roughly constant 0.6–0.9 mm independent of length, not by a percentage.
- Error grows with length: RMS 1.55 mm at 50–100 mm, 2.14 mm at 150–200 mm, 3.02 mm at 300–400 mm,
  3.44 mm at 400–500 mm. Relative error falls the other way, 2.07 % to 0.88 %. So `LenRel` 1.3 % is
  an average over a strongly length-dependent ratio and is dominated by the short pairs.
- The reference volume is **237 × 435 × 170 mm**, the arm's reach. The walked calibrator covered
  1.4–1.5 m. The arm number therefore says nothing about the far field where the walk shows 3.4 mm.
- Per-pose breakdown by reached height: pair-RMS is 2.03 mm at z = −40, 1.99 at z = 20, 2.28 at
  z = 80 and **3.19 mm at z = 130**. The top plane carries most of the error.
- Static repeatability of the tracked tool point is excellent, `static_sd_median_mm` 0.108 mm, so
  the 2.3 mm is a systematic field error and not sampling noise.

**No invented data.** Every printed number traces to `arm-length.stats.json`, which traces to
`arm-length.json`. Nothing in the paragraph is unsourced.

### Is grouping by the reached pose fair? — Yes, and it is the only fair choice

84 commands were sent on a 4 z × 3 r × 7 angle grid. 25 returned no IR (`ir samples 0`), 59 produced
a sample, and of those **only 30 actually reached the commanded point**. The other 29 snapped, by as
much as 483 mm. Grouping by `round(pose_xyz)` collapses the 59 rows to 45 distinct reached poses.

I checked the grouping three ways and it survives all three.

- Within every multi-visit group the arm's reported pose is **bit-identical** (pose spread 0.000 mm
  in all three axes, all six groups). These are genuinely the same physical point revisited, not
  nearby points merged by rounding. Pairing the commanded point instead would have measured the
  planner.
- The tracked position within a group agrees to 0.01–0.07 mm for five of the six groups. The sixth,
  the 7-visit park point at (113, −109, −27), spreads 1.4–1.7 mm because one visit was taken while
  the marker was still ringing (that row's `ir_sd` is 0.70/0.29/0.87 mm against a 0.05 mm typical).
  The median over visits suppresses it.
- Sensitivity: first-visit-only instead of the median gives RMS **2.333** mm. Deleting the 7-visit
  park point entirely gives 44 poses, 946 pairs, RMS **2.344** mm and scale −0.062 %. Pooling all 59
  rows ungrouped gives 2.452 mm but manufactures 33 zero-length pairs, which is wrong. The headline
  moves by at most 0.01 mm under any defensible grouping. Nothing is at stake.

The honest cost of the snapping is **coverage**, not bias, and that is the problem the paragraph has
— see B1. 25 of 84 commands produced no IR at all, concentrated at the top of the workspace (13 of
21 at z = 80, 8 of 21 at z = 130), and the paper reports 45 poses without saying 84 were attempted.

### Does any element of "no registration or scale fit" fail? — No. The claim is exactly right

This is the load-bearing claim and it holds under every test I could construct.

**A rigid registration cannot change pairwise distances, by construction.** `e_ij` is built from
`|tracked_i − tracked_j|` and `|arm_i − arm_j|`, both of which are norms of differences inside a
single frame. Applying any rotation + translation to the whole tracked set leaves every norm
unchanged. I verified numerically rather than asserting it: rotating the tracked cloud 0.7 rad about
z and translating it by (123, −45, 678) mm reproduces RMS 2.332088, rel 1.330825, mean −0.700870 —
identical to twelve significant figures. The arm's registration `r`/`t` never enters
`arm_length_stats.py`, which reads only `pose_xyz` and `ir_world`.

**The tool offset also cannot change them, for a reason specific to this arm, and the reason is
worth knowing.** `ee_ir` is `cal.tool(body_r, body_t) = body_r * tool_offset_mm + body_t`
(`arm.rs:540`), so a wrong offset shifts the tracked tool point by `body_r * δ`. That is a *constant*
vector only if `body_r` is the same at every pose. On a Dobot Magician it is: the parallelogram
linkage keeps the tool plate level, so pitch is fixed regardless of j1/j2, and j3 is slaved to
cancel j0 so the tool yaw is constant. The data confirms it — over all 59 rows `j0 + j3` spans
**−3.8 × 10⁻⁶ to 0.0 degrees**, while j1 ranges 2–61° and j2 ranges 0–78°. So `body_r` is identical
at all 45 poses and the 34.7 mm offset adds one constant vector that cancels in every difference.
Perturbing the offset by (20, −15, 7) mm reproduces RMS 2.332088 exactly.

Two consequences the author should know. First, the measurement genuinely does not depend on the
tool-offset estimate, so the campaign report can say so. Second, it would **not** hold on a
6-DoF arm, where `body_r` varies and a wrong offset leaks into the lengths. The paper does not need
this caveat, but the response letter should not generalise the method without it.

**Nothing else sneaks a fit in.** Pixel-bias learning was off (`arm_length.py` docstring, consistent
with `SplitShiftOff` 0.1 mm), the script is read-only on exposure/gain/rig calibration, and the
world frame is whatever the extrinsics gave. The claim stands as written.

---

## 2. Is "length accuracy" vs Eichelberger 2016 justified now? — Yes

This is the question `REVIEW_WALK.md` B1 blocked on, and the new experiment answers it.

B1's objection was circularity: the walked object was the object whose known side lengths set the
rig's metric scale (`bundle_extrinsics.rs:263-277` takes the median of the body's own ratios), so
reading its lengths back could not be trueness. The arm reference breaks that loop cleanly.

- **The reference is independent of the tracker's scale.** The arm's encoder distances come from the
  Dobot's own kinematics. Nothing in the tracker's calibration chain touches them. The rig's
  millimetre was set by the calibrator, and the arm's millimetre was set at the factory. Those are
  two independent realisations of the unit, and the measurement is the comparison between them. That
  is trueness against an external standard, which is what "accuracy" asserts and what the walk could
  not deliver.
- **This is the strongest result in the paragraph, not the weakest.** It also retroactively
  validates the calibrator. If the calibrator's design lengths were off by some factor, the whole
  tracked world would be scaled by that factor and the arm comparison would show it as a slope.
  It shows −0.045 ± 0.074 %, consistent with zero. So the rig scale set by the calibrator agrees
  with the arm's factory scale to under a tenth of a percent over 20–469 mm. Put that in the
  response letter.
- **The Eichelberger citation is now in the right place.** That protocol's point is the ISO 5725
  split into trueness and precision, obtaining trueness from a reference the system was not
  calibrated on. That is now literally what was done. The citation was indefensible in rev16 and is
  defensible here.

Two scoping limits that are real but do not sink the claim, and that B1/B3 below put on the page.

- The arm's own kinematic accuracy is unverified. The Limitations sentence says so, which is the
  right call. A Magician's repeatability is spec'd around 0.2 mm, and `SplitArmA`–`SplitArmB`
  0.1–0.2 mm median confirms repeatability, but **repeatability is not accuracy** and nothing here
  measures the arm's absolute kinematic error. The reference is independent of the *tracker*, which
  is what matters for circularity, but it carries its own unquantified bias.
- The arm covers a 237 × 435 × 170 mm box. The walk covers 1.4–1.5 m and shows error growing to
  3.4 mm at the path edges. The accuracy number is therefore a **near-field** result that the
  abstract and conclusion currently state unqualified.

---

## 3. Blockers

### B1 — the abstract, the paragraph and the conclusion all state the arm number without its volume

The paragraph opens `Lengths were measured to 2.3 mm RMS (1.3 %) against a Dobot Magician.`, the
abstract says `Lengths between robot-arm poses were measured to 2.3 mm RMS against the arm's
encoders.`, and the conclusion says `over 20--469 mm`. None of the three says the reference occupies
a 0.24 × 0.44 × 0.17 m corner of a volume the paper elsewhere describes as 1.4–1.5 m across.

This is the misreading that changes a claim. A reader who meets "3-D length accuracy 2.3 mm RMS" in
an abstract about a four-camera tracker will take it as the tracker's accuracy, and the very next
sentence of the paragraph gives them a 1.4–1.5 m walk at 2.4 mm RMS to confirm the impression. The
two numbers are close by coincidence of scale, not because the arm result extends. Inside the arm's
box the walk-equivalent error is nearer the 1.4 mm centre figure, and past 0.8 m the walk shows
3.4 mm, which the arm never sampled. `20--469 mm` in the conclusion names the *length range*, not
the *working volume*, and will be read as the latter.

`LenHi` is 469 mm, so even the longest arm pair is a third of the walked span. The claim has to carry
its envelope.

**Swap 1, Section IV first sentence (110 chars → 100, −10):**

> `\textbf{3-D length accuracy.} Lengths were measured to \LenRms\,mm RMS (\LenRel\,\%) against a Dobot Magician.`

→

> `\textbf{3-D length accuracy.} Inside one arm's reach, lengths held to \LenRms\,mm RMS (\LenRel\,\%).`

The arm is named in the next sentence under Swap 2, so nothing is lost. The leading clause fixes the
envelope before the number lands, which is where a reader needs it.

**Swap 2, abstract (92 chars → 91, −1):**

> `Lengths between robot-arm poses were measured to \LenRms\,mm RMS against the arm's encoders.`

→

> `Lengths inside one robot arm's reach were measured to \LenRms\,mm RMS against its encoders.`

**Swap 3, Conclusion (96 chars → 95, −1):**

> `Lengths were measured to \LenRms\,mm RMS against a robot arm's encoders over \LenLo--\LenHi\,mm.`

→

> `Lengths inside one arm's reach matched its encoders to \LenRms\,mm RMS over \LenLo--\LenHi\,mm.`

All three are shorter. No reflow risk.

### B2 — `The fitted scale error was −0.04 %` states a measurement that was not resolved

The slope is −0.045 % with a standard error of **0.074 %**, so the fit resolved no scale error at
all. Printing `−0.04 %` as "the fitted scale error" asserts a measured systematic 0.04 % short, and
a reader doing the arithmetic gets 0.19 mm over the 469 mm pair and will treat it as a real bias
term. It is noise about zero.

Worse, it hides the term that *is* resolved. The intercept is −0.61 ± 0.17 mm, three standard errors
from zero — tracked distances run about 0.6 mm short regardless of length. Reporting the
unresolved slope and suppressing the resolved offset inverts which finding is real.

The null result is also the stronger claim here, because it is what defuses the circularity
objection from `REVIEW_WALK.md` B1. "The scale set by the calibrator agrees with the arm to inside
0.07 %" is a better sentence than "the scale error was 0.04 %", and it is the one the data supports.

**Swap 4, Section IV (43 chars → 46, +3), with `\LenScaleSe` added alongside the existing `LenScale`
in the `N.update` block:**

> `The fitted scale error was $\LenScale$\,\%.`

→

> `No scale error resolved, $\pm\LenScaleSe$\,\%.`

`LenScaleSe` prints `0.07`. The slope standard error is `sqrt(sigma2 * inv(X'X))[0]` on the same
`(L, e)` least-squares fit `arm_length_stats.py` already runs at line 20 — it needs the residual
variance, which is two extra lines in the stats script. `\LenScale` then has no remaining use in
`main.tex` and joins `LenPn` as a dead-but-harmless macro, or the author drops it.

This swap costs +3 characters and B1's three swaps return −12, so the set nets −9 before B3.

### B3 — `45 poses` conceals that 84 were commanded and 39 produced nothing usable

`The arm carried a four-LED marker ... to 45 poses` reads as a designed 45-pose grid. The grid was
84 points. 25 commands returned no IR sample at all and 29 more snapped to a point the arm could
already reach, leaving 45 distinct reached poses. The failures are not random — 13 of 21 at z = 80
and 8 of 21 at z = 130 produced no IR, against 1 of 21 at z = −40.

Two things follow that a reader cannot currently see. The poses that survived are a
visibility-selected subset, so the error is sampled where the cameras see the marker well, which
biases the headline **optimistic**. And since the data shows pair-RMS rising from 2.0 mm at the
bottom of the box to 3.2 mm at z = 130, the plane that lost the most poses is also the worst one.

The fix is one clause. It does not require admitting a bias, only stating the attempt count and that
the rest were unseen, which lets a reader draw their own conclusion. The dropped
`\LenPairs{} pairs` parenthetical pays for it — 990 is recoverable as C(45,2) and is the least
load-bearing number in the sentence.

**Swap 5, Section IV (265 chars → 266, +1):**

> `The arm carried a four-LED marker (Fig.~\ref{fig:arm}a) to \LenPoses{} poses, and tracked distances between every pair (\LenLo--\LenHi\,mm, \LenPairs{} pairs) were compared with the arm's encoder distances, with no registration or scale fit \cite{eichelberger2016}.`

→

> `A Dobot Magician carried a four-LED marker (Fig.~\ref{fig:arm}a) to \LenPoses{} of \LenCmd{} grid poses, the rest unseen, and tracked distances for every pair (\LenLo--\LenHi\,mm) matched the arm's encoders, with no registration or scale fit \cite{eichelberger2016}.`

`\LenCmd` prints `84`, which `arm-length.stats.json` already carries as `attempted`. This also
restores the arm's name, which Swap 1 removed from the opening sentence.

### B4 — `REVIEW_WALK.md` B1's circularity hedge was dropped from both Limitations and the walk sentence

This is a prior-round regression, covered in detail in §4, and it is a blocker because the walk
sentence is still in the paper and still reads as an independent length result.

The arm now carries the accuracy claim, so the walk is demoted to a spread result, which is exactly
the user's stated position. But the rendered text still says `A three-LED frame walked along
1.4--1.5 m of path held its sides to 2.4 mm RMS`, with no hint that this frame is the object that
defined the millimetre it is being measured in. Meanwhile the Limitations clause that used to say so
(`The walked frame also sets the rig scale and is design, not metrology`) was replaced wholesale by
the arm caveat. The accepted W-B1 fix is now absent from the paper in both places, and a returning
referee will look for it.

One swap restores it where it costs least, inside the walk sentence itself, where it also doubles as
the reason the walk is reported as spread rather than accuracy.

**Swap 6, Section IV (177 chars → 179, +2):**

> `A three-LED frame walked along \WalkSpan\,m of path held its sides to \WalkRms\,mm RMS, from \WalkIn\,mm within \WalkInR\,m of the path median to \WalkOut\,mm past \WalkOutR\,m.`

→

> `The frame setting the rig scale held its sides to \WalkRms\,mm RMS over \WalkSpan\,m of walk, \WalkIn\,mm within \WalkInR\,m of the path median and \WalkOut\,mm past \WalkOutR\,m.`

This is `REVIEW_WALK.md` Swap 3's wording moved into Section IV. "The frame setting the rig scale"
carries the whole circularity hedge in five words, and dropping "three-LED" costs nothing because
Fig. 5 and the walk's own context already identify it. The Limitations sentence then needs no change
— the arm caveat it now carries is the right one for the claim the paper now makes.

**Paragraph budget for B1–B4:** −10 (Swap 1) + 3 (Swap 4) + 1 (Swap 5) + 2 (Swap 6) = **−4
characters**. Abstract −1, Conclusion −1, Limitations unchanged. The whole set is shorter than what
it replaces, so nothing can reflow onto a fifth page.

---

## 4. Prior-round hedges — one survived, one consistently retired, one lost

Checked against `REVIEW_ARMSPLIT.md` B1–B4, `REVIEW_ARMSPLIT_R2.md` B4/N1 and `REVIEW_WALK.md`
B1–B3/N1.

- **R2 B4, "two later runs with different registrations" — SURVIVED.** The Limitations clause is
  intact, plural and "different" both present. The diff rewrote the clause before it and left this
  one alone, correctly.
- **R2 N1, the re-homing label — SURVIVED.** `3.6 mm median over 18 poses (5.0 mm re-homed)` keeps
  both the pose count and the re-homing condition. `\ArmPoses{}` is back in use. This was the
  regression `REVIEW_WALK.md` flagged and it is repaired.
- **W-B1's "no trueness, the scale object is the test object" hedge — LOST, see B4.** Both carriers
  were removed in the same diff. The *accuracy* half of W-B1 is legitimately retired, because the
  arm supplies the external reference W-B1 said was missing — that is a consistent replacement, not
  a quiet deletion, and the author should say so in the response letter. The *walk* half is not
  retired by anything, and is restored by B4's swap.
- **W-B2/W-B3, the undefined "center"/"edges" and the overstated region — SURVIVED.** `\WalkInR`
  and `\WalkOutR` are still printed, `path median` is still the stated origin, and `of path` still
  claims a path extent rather than a filled region. B4's swap keeps all three (`over 1.4--1.5 m of
  walk`, `within 0.4 m of the path median`, `past 0.8 m`).
- **W-N1, the dangling pronoun — SURVIVED.** No bare `It` in the paragraph.
- **"traced"** — still absent. No causal verb anywhere in the arm sentences.
- **The old "this is self-consistency, not accuracy" hedge — consistently retired.** It is gone from
  Section IV, Limitations no longer says there is no external 3-D reference, and the Conclusion now
  states the arm result instead of deferring 3-D accuracy. All three moved together, which is the
  consistent replacement the arm reference earns. No orphaned hedge contradicts the new claim.

---

## 5. Style check (co-author rules)

- **Point first** — pass. The paragraph leads with the accuracy number, then the method. B1's swap
  keeps the number in the first sentence.
- **Good before bad** — pass throughout. 2.3 mm before the walk's edge growth, the walk before
  `Registered positions agreed less well`, the arm's return before the pixel-correction shift. The
  retained ordering is the one the author asked for in the earlier round.
- **No semicolons** — pass. Zero in the added text, and the four in `main.tex` are all inside
  `%` comments at lines 2, 4, 83 and 119.
- **Almost no colons** — pass. The only colon in the paragraph is inside `\ref{fig:arm}`, not prose.
- **No invented data** — pass. Verified independently, §1.
- **Page budget** — the rendered PDF is 4 pages, last word on page 4 at yMax 749.2 of 750 and page 3
  at 749.7. Zero slack confirmed. Every swap above is at or under what it replaces and the set nets
  −4 in the paragraph, −1 in the abstract, −1 in the conclusion.
- **Figure cited after shown** — pass. Fig. 5's caption precedes the paragraph in column flow.

### Nits, no action needed

1. `LenPn` (4.7) is computed, written into `numbers.tex` and referenced nowhere. Dead on arrival,
   same fate as `WalkPn`, `SplitPairRms` and `PairN`. `main.tex` now references none of `PairN`,
   `PairPoses`, `PairRms`, `PairLo`, `PairHi`, `PairMed`, `WalkRel`, `WalkCells`, `WalkSideA`,
   `WalkSideB`, `SplitArmMax`, `SplitShiftOff`, `ArmVisits`, `ArmCalN` or `ArmErrMax` either. All
   harmless, but the old `Pair*` set is now fully superseded by `Len*` and could be deleted from
   `make_figures.py` outright.
2. `SplitArmMax` (3.2 mm worst revisit) is computed and no longer printed. `within 0.1--0.2 mm
   median` was fenced by `(worst 3.2 mm)` in rev15 after `REVIEW_ARMSPLIT.md` B1, and the word
   `within` plus a bare median is exactly the over-read B1 closed. Not blocking, because the
   sentence's job in the new paragraph is attribution rather than a bound, and `median` is present.
   If the author wants the fence back it is free — replacing `returning within \SplitArmA--\SplitArmB\,mm
   median, while an online per-camera pixel correction moved the tracked world by \SplitShift\,mm
   after each start` with `returning \SplitArmA--\SplitArmB\,mm median (worst \SplitArmMax\,mm),
   while a pixel correction moved the world \SplitShift\,mm in the minutes after a start` is 196
   characters for 196, and restores the R2-approved "in the minutes after" drift wording at the same
   time.
3. The relative figure `LenRel` 1.3 % is dominated by short pairs — 2.07 % at 50–100 mm against
   0.88 % at 300–500 mm. Defensible as an RMS, but if a referee asks why the percentage is worse
   than the millimetre figure suggests, the answer is the 7 pairs under 50 mm and the 120 under
   100 mm. One line in the response letter.
4. `static_sd_median_mm` 0.108 mm is not printed and is good evidence that the 2.3 mm is systematic
   field error rather than noise. Worth the response letter.
5. The 0.6 mm constant short-fall (B2's intercept) is the one resolved systematic term in the whole
   experiment and has no home in the letter. Response-letter material, not a paper edit.
6. `arm_length.py` and `arm_length_stats.py` both live in the dataset repo and regenerate
   `arm-length.stats.json` from `arm-length.json` in under a second, so the Data and Code
   Availability claim covers this experiment. Verified by independent re-implementation.

---

## 6. Summary

The experiment is a real improvement and it earns the word the last round refused. The arm's
encoders are a scale reference the tracker's calibration never touches, so the circularity that
blocked `REVIEW_WALK.md` B1 is genuinely broken, and the null scale result additionally vindicates
the calibrator that sets the rig's millimetre. The arithmetic is clean, the grouping by reached pose
is the only defensible choice and moves the headline by under 0.01 mm under every alternative I
tried, and "no registration or scale fit" is exactly true — I confirmed both that a rigid
registration leaves pairwise distances invariant and that the tool offset does too, the latter
because the Magician's linkage holds the tool orientation constant to within 4 × 10⁻⁶ degrees across
all 45 poses.

What is wrong is scope and emphasis. The number is from a 0.24 × 0.44 × 0.17 m box and is stated
three times without it (B1). The one scale number printed is the one the fit did not resolve, while
the resolved 0.6 mm offset goes unmentioned (B2). 45 poses is the survivors of 84, and the losses
cluster exactly where the error is worst (B3). And the accepted hedge about the walked frame being
the rig's own scale object was dropped along with the accuracy claim it used to qualify, leaving the
walk sentence reading as an independent result (B4). Four swaps fix all of it, netting four
characters shorter in the paragraph and one shorter in each of the abstract and conclusion.

VERDICT: FIX (4 blockers)
