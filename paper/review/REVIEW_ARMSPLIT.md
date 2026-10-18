# Referee report — Section IV "3-D self-consistency" arm-split revision

Scope: the `static three-LED frame` sentences in `paper/main.tex`, the `correction-off follow-up`
limitation, the `Follow-up split` block in `paper/make_figures.py`, and `rev15-armsplit.pdf`.
Report only, no files other than this one were touched.

Data re-derived with python3 directly from `campaign-2026-10-17/arm-backlash.json`,
`arm-backlash-biasoff.json`, `restart-settle.json` and `arm-split.stats.json`.

---

## 1. Number check — arithmetic is clean

Every printed `Split*` macro reproduces from the raw JSON.

| macro | printed | recomputed from raw JSON | source |
|---|---|---|---|
| `SplitArmA` | 0.1 | 0.11232 | `arm-backlash-biasoff.json` phase A, median over 14 revisit pairs |
| `SplitArmB` | 0.3 | 0.26844 | same file, phase B, 14 pairs |
| `SplitShift` | 13 | median(13.5306, 13.3861) = 13.4584 | `restart-settle.json` `bias_on`, `bias_on_2` |
| `SplitShiftOff` | 0.1 | 0.14761 | `restart-settle.json` `bias_off` |
| `SplitErrOff` | 0.8 | 0.77234 | `arm-backlash-biasoff.json` phase B, 28 reached visits |
| `SplitPairRms` | 1.0 | 0.95608 | `arm-backlash-biasoff.json`, 17 pose groups, 136 pairs |
| `SplitPairN` | 136 | 136 | (macro defined, never used in `main.tex`) |

Stated meanings check out as defined:

- **arm return** is the marker move minus the calibrator move between the two visits, computed as
  the norm of the difference of the two displacement vectors. Confirmed line by line in
  `arm_split.py:24-26`. This is the right construction — a rigid world shift cancels, arm backlash
  does not.
- **world shift** is the median over samples at `t <= 8 s` of the calibrator centroid's distance
  from its own `t >= 180 s` mean. Confirmed, 7–8 early samples and 59–60 late samples per run.
- **residual** is `|ir_world - reported_world|` median over phase-B reached visits. Confirmed.
- **pair RMS** is tracked-minus-arm pair-length error over pose groups, `accuracy_arm_n.py`
  convention. Confirmed.

Two supporting facts I derived that the paper does **not** print and that materially strengthen
the claim (recommend adding at least the first):

- The two correction-on restarts settle to the **same** world: their late calibrator means are
  **0.37 mm** apart, and their end-of-run per-camera pixel biases agree to ~0.05 px. The shift is
  reproducible, not noise.
- Correction-on **early** world sits **2.8 and 3.1 mm** from the correction-off **late** world,
  while correction-on **late** sits **16.1 mm** away. The correction drags the solution away from
  where the uncorrected solver puts it. That is the cleanest statement of the effect in the data.

Also verified, no issue: dropping the 12 out-of-reach visits changes the residual median by under
0.3 mm in both sessions (on 11.76 → 11.97, off 0.764 → 0.772), so the filter is not doing the work.

---

## 2. Blockers

### B1 — the arm-return range is from the wrong run and `within` over-states it

> The arm returned within \SplitArmA--\SplitArmB\,mm

Two problems.

First, the sentence's logic is "the arm is innocent **in the condition that produced the bad
residual**", and that condition is correction **on**. The printed 0.1–0.3 mm comes from
`arm-backlash-biasoff.json`, the correction-**off** run. The correction-on run's arm medians are
0.091 mm (A) and 0.180 mm (B) — the argument holds, but the paper prints numbers from the run that
does not carry it.

Second, `within X--Y mm` reads as a bound on all returns. These are medians of 14 pairs each. Over
both phases of the correction-on run, p90 is 0.15 and 0.55 mm and the **worst pair is 3.18 mm**
(off run: 3.39 mm). A reader who takes "within 0.3 mm" at face value is reading a bound that the
data does not support.

Exact replacement for that clause:

> The arm returned to a pose within \SplitArmA--\SplitArmB\,mm median over \SplitArmPairs{} revisit
> pairs (worst pair \SplitArmMax\,mm), but an online per-camera pixel correction shifted the tracked
> world by \SplitShift\,mm after each start.

with the macro block changed to read the correction-on run and expose the spread:

```python
N.update({"SplitArmA": f"{_on['A']['arm_median_mm']:.1f}", "SplitArmB": f"{_on['B']['arm_median_mm']:.1f}",
          "SplitArmPairs": str(_on['A']['pairs'] + _on['B']['pairs']),
          "SplitArmMax": f"{max(_on['A']['arm_max_mm'], _on['B']['arm_max_mm']):.1f}",
          ...})
```

(`arm_max_mm` is not currently emitted by `arm_split.py`; `out[ph]` at line 27 needs
`"arm_max_mm": max(arm)` added. That is a dataset-side change, outside the paper diff.)

This prints 0.1--0.2 mm median over 28 pairs, worst pair 3.2 mm.

### B2 — "traced this to the tracker" is stronger than one later session supports

> A static three-LED frame traced this to the tracker.

`this` refers to the 3.6 mm and 5.0 mm residuals in the preceding sentence. Those came from
`arm-reference.json` / `arm-reference-2.json`, session 2026-10-17, which has **no `calibrator`
field at all** — I checked every row. Nothing in that session measures the world shift. The static
frame exists only in the 2026-10-19 follow-up, which is a different session, a different
registration, and whose correction-on residual is **11.97 mm**, over three times the 3.6 mm being
explained. "Traced" claims a measured chain from the old residual to the correction. What was
actually shown is that in a later session the same mechanism is present and large.

Exact replacement:

> A static three-LED frame in a later session points at the tracker rather than the arm. The arm
> returned to a pose within \SplitArmA--\SplitArmB\,mm median (worst pair \SplitArmMax\,mm), while
> an online per-camera pixel correction shifted the tracked world by \SplitShift\,mm after each
> start. The earlier session logged no static reference, so this is a likely cause of its residuals
> and not a measured one.

If the extra sentence will not fit, the minimum acceptable edit is replacing `traced this to the
tracker` with `points at the tracker rather than the arm` and carrying the "likely cause" hedge into
Limitations per B4.

### B3 — `left 3.6 mm median` has lost the noun that gives the number its meaning

> \ArmVisits{} visits to \ArmPoses{} held-out poses left \ArmErrMed\,mm median (max \ArmErrMax\,mm)

The pre-diff text read `gave a tracked-minus-reported residual of \ArmErrMed\,mm median`. The
revision dropped the noun. As printed, 3.6 mm is unlabelled — the word `residuals` only appears two
sentences later, and the deleted sentence that used to follow ("tracked positions moved by 3.4 and
4.8 mm between visits") trained the reader to expect a repeatability number here. A careful reader
can land on either reading, and the two differ by claim.

Exact replacement:

> Registered on \ArmCalN{} poses, \ArmVisits{} visits to \ArmPoses{} held-out poses left a
> tracked-minus-reported residual of \ArmErrMed\,mm median (max \ArmErrMax\,mm), and \ArmErrMedB\,mm
> (max \ArmErrMaxB\,mm) after re-homing.

### B4 — the correction-off run also changed the registration, and Limitations hides it

> the correction-off follow-up is one later session

The two follow-up runs differ in **two** variables, not one. `arm-backlash.json` carries the old
registration (translation `[-375.64, 84.25, 163.47]`, tool offset z 13.57, rms 1.51 mm);
`arm-backlash-biasoff.json` carries a fresh one (`[-377.97, 84.36, 173.32]`, tool offset z 18.89,
rms 1.37 mm). The two registrations sit **10.1 mm** apart in translation and 0.25° in rotation.

This matters because the reader is invited to map 3.6/5.0 mm → 0.8 mm onto "the correction did it".
A rigid best-fit of the correction-on session to its **own** tracked points drops its residual from
11.76 mm median to **1.31 mm** median. So most of that 11.76 mm is a frame offset between a stale
registration and the world the correction settled into, not scatter. Scoring the correction-off data
with the old registration gives 9.79 mm, and the correction-on data with the fresh one gives
48.62 mm — the residual is dominated by which registration you pair with which world, exactly as
expected. The honest summary is that the correction moves the world away from the frame a
pre-settling registration captured, and that a registration taken after settling would also be fine.
The current wording lets a reader conclude the correction costs ~3 mm of position error per se.

Exact replacement for the Limitations sentence:

> Exposure timing and length and cross-camera skew on the capture build were not measured. The
> capture A/B is one paired run with trigger and stamp switched together. There is no external 3-D
> reference, the correction-off follow-up is one later session that also used a fresh registration,
> and power cost and responder capacity are untested.

and, if the Section IV budget allows one more clause, append to the 3-D paragraph:

> The correction settles within two minutes and then holds, so a registration taken after it settles
> is unaffected.

That last clause is supported: settle times 165.5 s and 98.6 s, late RMS 0.18 and 0.17 mm.

---

## 3. Nits

1. **`after each start` generalises from two starts.** `SplitShift` is the median of exactly two
   correction-on restarts. "after each start" is defensible but "after each of two restarts" costs
   three words and is exact.
2. **The shift is a two-minute drift, not a step.** The 13 mm is an early-versus-settled distance
   accumulated over 99–165 s. Within the 300-s correction-on arm run the residual grows from 7.2 mm
   (first 10 visits) to 12.1 mm (last 10), which is the same drift caught in motion and is good
   corroborating evidence. Worth one clause; see B4.
3. **`reached poses` for the pair set.** `arm_split.py:32` groups `allrows`, including the 12
   out-of-reach visits, by the pose the arm actually reported — 17 groups, 3 of which are short
   stops. Restricting to fully reached groups gives 14 poses / 91 pairs / 0.956 mm RMS, numerically
   identical, so nothing is at stake. But the user-facing description "over reached poses" is not
   what the code does, and the same wording in the earlier sentence (`\PairPoses{} reached poses`)
   inherits it. Suggest "poses the arm reported".
4. **The asserts under-cover the printed numbers.** `assert ... < AS["settle"]["bias_on"]
   ["shift_first8s_mm"]` guards only `bias_on`, while `SplitShift` is the median of `bias_on` and
   `bias_on_2`. Add `bias_on_2` to the chain. Likewise the arm-return assert covers `_off` only
   while, after B1, the printed numbers come from `_on`.
5. **`held-out` is unverifiable from the archive.** `calibration` records `points: 12` but not which
   poses, so the claim that the 18 revisit poses are disjoint from the registration set rests on
   `arm_backlash.py`'s docstring. Not a paper problem, but worth a line in the dataset README.
6. **The 3.4 / 4.8 mm revisit spread was not reproduced.** The deleted sentence's numbers are
   10x the follow-up's 0.39 / 0.48 mm correction-on revisit move. Consistent with a slow drift
   sampled over a long run versus a short one, and the deletion is the right call now that the data
   splits the term, but the contrast is large enough that a referee may ask. One sentence in the
   response letter, not in the paper.
7. **Unused macros.** `ArmRepeat`, `ArmRepeatB`, `PairMed`, `ArmErrRms`, `ArmStaticSd`, `ArmCalRms`
   and `SplitPairN` are now defined in `figures/numbers.tex` and referenced nowhere in `main.tex`.
   Harmless, but `SplitPairN` was added by this diff and is dead on arrival.
8. **Length.** B1–B4 add roughly three printed lines to a page-limited letter. Check the float
   placement on page 4 after the edit.

---

## 4. Style check (co-author rules)

- **Paragraph opens with its point** — pass. "Relative distances agreed with the arm to 1.8 mm RMS."
- **Good result before bad** — pass, and the new split sentence keeps it ("the arm returned within
  …, but an online … correction shifted …").
- **No semicolons** — pass, none in the new text.
- **Almost no colons** — pass, none.
- **Short comma clauses** — pass. "Off, the shift was 0.1 mm, residuals 0.8 mm and pair distances
  1.0 mm RMS." is the most compressed sentence in the section and is still readable, though B4's
  fresh-registration caveat has to land somewhere near it.
- One readability failure, covered by B3: the elliptical `left \ArmErrMed\,mm median`.

## 5. Scope check

- **No 3-D accuracy claim.** Pass. "This is self-consistency, not accuracy." survives in place, the
  Limitations still say "There is no external 3-D reference", and the Conclusion still defers
  "3-D accuracy against an external reference". The new 0.8 mm residual is a tracked-minus-reported
  figure after self-registration on the same arm, so it is self-consistency, and the paragraph
  heading says so. Watch that the response letter does not quote 0.8 mm as accuracy.
- **No invented data.** Pass. Every printed number traces to `arm-split.stats.json`, which traces to
  the three raw JSON files. No number in the paragraph is unsourced.
- **Is the reach filter fair?** Yes. Three z=85 commands at r=200 are outside the workspace and the
  arm stops 15–111 mm short at a different point each visit, so pairing those visits would measure
  the planner, not return error. The filter drops the same 12 rows in both sessions and shifts the
  residual medians by under 0.3 mm either way. It is a correction, not a selection.

---

VERDICT: FIX (4 blockers)
