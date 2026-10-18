# Referee report, round 2 — Section IV "3-D self-consistency" arm split

Scope: the 3-D self-consistency paragraph and Limitations in `paper/main.tex`, the
`Follow-up split` block in `paper/make_figures.py`, `paper/figures/numbers.tex`, and the rendered
`paper/review/rev15-armsplit-r2.pdf` (4 pages, at the limit). Round 1 is
`REVIEW_ARMSPLIT.md`, verdict FIX with blockers B1–B4. Report only, no file but this one touched.

Numbers re-derived from `campaign-2026-10-17/arm-split.stats.json`, `arm-backlash.json`,
`arm-backlash-biasoff.json`, `arm-reference.json`, `arm-reference-2.json`.

Text as rendered (r2, p. 3–4):

> Held-out tracked-minus-reported residuals were 3.6 and 5.0 mm median over 18 poses (12-pose
> registration). A later session with a static LED frame in view points at the tracker. The arm
> returned within 0.1–0.2 mm median (worst 3.2 mm), but an online per-camera pixel correction moved
> the tracked world by 13 mm in the minutes after each start. Off, the shift was 0.1 mm and
> residuals 0.8 mm median.

> There is no external 3-D reference, the follow-up is one later session with a fresh registration,
> and power cost and responder capacity are untested.

---

## 1. B1–B4 disposition

### B1 — arm-return numbers from the wrong run, `within` over-stated — **RESOLVED**

`make_figures.py:391` now reads `_on` (the correction-on run, the condition whose residual is being
explained) and emits `SplitArmMax`. Printed values reproduce from raw JSON.

| macro | printed | recomputed | source |
|---|---|---|---|
| `SplitArmA` | 0.1 | 0.09072 | `arm-backlash.json` phase A median, 14 pairs |
| `SplitArmB` | 0.2 | 0.17998 | same file, phase B, 14 pairs |
| `SplitArmMax` | 3.2 | max(0.2953, 3.1834) = 3.1834 | same file, both phases |
| `SplitShift` | 13 | median(13.5306, 13.3861) = 13.4584 | `restart-settle.json` `bias_on`, `bias_on_2` |
| `SplitShiftOff` | 0.1 | 0.14761 | `restart-settle.json` `bias_off` |
| `SplitErrOff` | 0.8 | 0.77234 | `arm-backlash-biasoff.json` phase B, 28 reached visits |

`median (worst 3.2 mm)` is now a statement a reader cannot over-read as a bound. Dropping
`SplitArmPairs` (28) to save width is the right trade — `median` plus `worst` already fences the
claim. No regression.

### B2 — "traced this to the tracker" — **RESOLVED**

Now `A later session with a static LED frame in view points at the tracker.` The causal verb is
gone, the later-session scope is on the face of the sentence, and the following clause supplies the
"not the arm" half without a second sentence. This is what the data supports: the static reference
exists only in the 2026-10-18/19 follow-up, and the 2026-10-17 session (`arm-reference*.json`) has
no `calibrator` field in any row, so nothing there measures a world shift.

### B3 — `left 3.6 mm median` had lost its noun — **RESOLVED, with a side effect (see N1)**

`tracked-minus-reported residuals` is back, so 3.6 mm can no longer be misread as a repeatability
number. The cut of `36 visits` and `after re-homing` to pay for it costs meaning, which is N1 below
and is repairable at negative cost.

### B4 — the correction-off run also changed the registration — **NOT RESOLVED**

The new Limitations clause discloses a fresh registration but still describes the follow-up as
**one** session with **a** registration, singular. The confound is that the two arms of the
follow-up A/B carry **different** registrations from each other:

- `arm-backlash.json` (correction on) translation `[-375.64, 84.25, 163.47]`, tool offset z 13.57, rms 1.51 mm, run 23:56–00:01
- `arm-backlash-biasoff.json` (correction off) translation `[-377.97, 84.36, 173.32]`, tool offset z 18.89, rms 1.37 mm, run 01:14–01:19

The two translations sit **10.12 mm** apart. So the printed `Off, … residuals 0.8 mm median` differs
from the correction-on condition in two variables, not one, and the paper invites the reader to map
3.6/5.0 mm → 0.8 mm onto the correction alone. As round 1 showed, re-fitting the correction-on
session to its own tracked points drops its residual from 11.76 mm to 1.31 mm median, so most of the
correction-on residual is a frame offset, not scatter. Singular "a fresh registration" reads as one
shared fresh fit, which would not be confounded, and that is the misreading to close.

**Equal-length swap, 60 characters for 60, no reflow:**

> the follow-up is one later session with a fresh registration

→

> the follow-up is two later runs with different registrations

Nothing else in the sentence or paragraph changes.

---

## 2. New problems introduced

### N1 — `3.6 and 5.0 mm median over 18 poses` is two unexplained numbers — **blocker, fixable at −7 characters**

The pre-revision text said `36 visits to 18 held-out poses left 3.6 mm median (max 7.5 mm), and
5.0 mm (max 10.4 mm) after re-homing`. The revision kept both numbers and deleted the only thing
that distinguished them. As printed, a reader has no way to know that 5.0 mm is the same experiment
repeated after re-homing the arm — the two most natural wrong readings are a second camera set and a
second registration, and both change what the number means. Both values are correct
(`arm-reference.json` 3.6007, `arm-reference-2.json` 5.0091, `n_poses` 18 in each).

**Swap, 99 characters for 106, fits with room to spare:**

> Held-out tracked-minus-reported residuals were 3.6 and 5.0 mm median over 18 poses (12-pose registration).

→

> Held-out tracked-minus-reported residuals were 3.6 mm median over 18 poses, 5.0 mm after re-homing.

The `12-pose registration` parenthetical is the right thing to spend here — the registration size is
recoverable from the dataset and from `\ArmCalN{}`, the re-homing condition is not recoverable from
anything in the letter.

### Checked and clean

- **`in the minutes after each start`** is a real improvement over r1's `after each start`. It
  matches the data, which is a drift, not a step — settle times 165.5 s and 98.6 s, late RMS 0.18
  and 0.17 mm. Round-1 nit 2 is closed by this wording.
- **Assert coverage**, round-1 nit 4, is closed. `make_figures.py:398` now covers both runs and both
  phases, `:399` takes the `min` over `bias_on` and `bias_on_2` rather than guarding `bias_on` alone,
  `:400` bounds both settle times under 180 s, and `arm_max_mm` is emitted upstream so
  `SplitArmMax` has a source.
- **No new wrong number.** Every printed macro in the paragraph reproduces from raw JSON, table
  above.
- **No 3-D accuracy claim.** `This is self-consistency, not accuracy.` survives in place, Limitations
  still says there is no external 3-D reference, and the Conclusion still defers 3-D accuracy
  against an external reference. The 0.8 mm figure is tracked-minus-reported after self-registration
  on the same arm, which the paragraph heading already scopes.
- **Good result before bad**, both at paragraph level (1.8 mm RMS → `Absolute positions agreed less
  well`) and inside the split sentence (`The arm returned within … but an online … correction
  moved …`). The paragraph also now closes on the good condition, which reads better than r1.
- **No semicolons**, none in the paragraph or Limitations. **Almost no colons**, the only colon on
  either line is inside `\ref{fig:arm}`, not prose.
- **Dropping the pair-RMS clause loses nothing.** `SplitPairRms` 1.0 mm was corroborating a point the
  1.8 mm RMS sentence already makes at the top of the paragraph. Right thing to cut for width.

### Nits, no action needed

1. `SplitPairRms` is still computed at `make_figures.py:396` and still defined at
   `numbers.tex:185`, but `main.tex` no longer references it. Dead macro, harmless.
2. `after each start` generalises from exactly two correction-on restarts. Defensible as written,
   and the response letter can say n=2.
3. `17 reached poses` still describes `arm_split.py:32` grouping, which groups by the pose the arm
   reported and includes short stops. Numerically identical either way (14 poses / 91 pairs /
   0.956 mm RMS), so nothing is at stake in the paper.
4. The correction-on residual, 11.97 mm, is never printed, only its correction-off counterpart. That
   is a defensible space choice, but it means `Off, … residuals 0.8 mm median` is implicitly compared
   against 3.6/5.0 mm from a different session. The B4 swap is what keeps that comparison honest.

---

## 3. Summary

B1, B2 and B3 are resolved and the revision is a clear improvement — the arm-return numbers now come
from the run that carries the argument, the causal over-claim is gone, the residual has its noun
back, and the asserts cover what is printed. Two items remain, and neither costs a line: B4 is an
equal-length substitution, N1 is seven characters shorter than what it replaces. Make both and the
paragraph is sound.

VERDICT: FIX (2 blockers)
