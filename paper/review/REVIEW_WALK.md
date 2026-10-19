# Referee report — "3-D length accuracy" calibrator walk-through

Scope: the abstract's last two sentences, the Section IV paragraph `3-D length accuracy`,
Limitations and Conclusion in `paper/main.tex`, the walk block in `paper/make_figures.py`,
`paper/figures/numbers.tex`, and the rendered `paper/review/rev16-walk.pdf` (4 pages, at the limit).
Prior rounds `review/REVIEW_ARMSPLIT.md` (B1–B4) and `review/REVIEW_ARMSPLIT_R2.md` (B4, N1).
Report only, no file but this one was touched.

Everything numeric below was re-derived from the four `tracks-*.csv.gz` replays with a clean
re-implementation of `walk_lengths.py` (numpy at `~/.local/paperenv/.venv/bin/python`), plus
`walk-lengths.json`, `campaign-2026-10-17/rig/`, `mocap/studio/extrinsic-frames/last-solution.json`
and the Studio solver sources.

---

## 1. Number check — every Walk* macro reproduces exactly

Independent re-implementation of the detector, cell weighting and statistics from the raw CSVs
gives bit-for-bit the same accepted set (10 089 frames, 557 cells) and the same statistics.

| macro | printed | recomputed from `tracks-*.csv.gz` | note |
|---|---|---|---|
| `WalkRms` | 2.4 | 2.42363 | RMS over 557 cell medians × 3 sides |
| `WalkRel` | 1.2 | 1.24083 | same, each side divided by its design length |
| `WalkCells` | 557 | 557 | occupied 100-mm cells |
| `WalkSideA` / `WalkSideB` | 149.5 / 196.5 | 149.5 / 196.5 | matches `rig/rigid_bodies.json` "Calibrator" |
| `WalkIn` | 1.4 | 1.35318 | 113 cells with r < 400 mm |
| `WalkOut` | 3.4 | 3.35048 | 67 cells with r ≥ 800 mm |
| `WalkSpan` | 1.4–1.5 | ptp = 1377 / 1436 / 1516 mm | min and max extent of the cell cloud |
| `WalkPn` | 4.7 | 4.73842 | defined in `numbers.tex`, **never used in `main.tex`** (dead macro) |

The `assert` in `make_figures.py` (`1.0 < rms < 4.0` and center < edge) is real and covers both
printed claims. Good.

**Detection is sound.** The gate plus right-angle plus run-length filter cannot pick up the Dobot
marker or a chance triple, and I verified this three ways rather than taking it on trust.

- The rigid bodies in play have no triple that can imitate the calibrator. `dobot-end-effector` side
  lengths are 30.5/40.8/75.1/93.9/112.6/126.0 mm and `dobot-marker-B` are 73.3/77.4/115.1/141.1/
  167.9/203.2 mm. The closest any of their triples comes to (149.5, 196.5, 246.9) is off by far more
  than 15 mm, so no Dobot triple can pass even a 40-mm gate.
- Over all 11 201 frames with ≥3 points, the best-fitting triple was ambiguous essentially never.
  With the shipped gate, exactly **zero** frames had more than one triple pass both the gate and the
  right-angle test. The first ambiguous frame appears only at gate 20 mm, and there is exactly one.
  The "best fit wins" tie-break is therefore not doing hidden work.
- The accepted frames come from 14 distinct id triples across the four files, in 53 runs of ≥18
  frames. Spot-checking each run's span and speed shows them to be either genuine carries (spans
  0.1–1.9 m at 70–1000 mm/s) or the deliberate static parks in files 2 and 3. Nothing looks like a
  mislabelled arm marker.

**Gate sensitivity is mild and in the safe direction.** Loosening the gate admits worse fits, so the
reported number is not a lucky pick of the gate.

| gate | frames | cells | RMS | center | edge |
|---|---|---|---|---|---|
| 8 mm | 9 864 | 523 | 2.17 | 1.35 | 2.67 |
| **15 mm (shipped)** | **10 089** | **557** | **2.42** | **1.35** | **3.35** |
| 25 mm | 10 093 | 558 | 2.47 | 1.36 | 3.61 |

The right-angle test is nearly inert (dropping it entirely moves the RMS from 2.424 to 2.427),
because the side gate already pins the shape. It is harmless and worth keeping as a guard, but the
paper should not be read as leaning on it. `MIN_RUN` is likewise gentle: 1 → 2.58, 18 → 2.42,
100 → 2.42. The cell size is the only knob with real leverage (50 mm → 2.37, 400 mm → 2.74), and
100 mm sits in the flat middle. No knob gets the number below 2.1 or above 2.6.

**The 100-mm cell weighting is fair, and it is doing exactly the job claimed.** Without it the long
static parks would dominate — 5 126 of the 10 089 accepted frames are from two near-motionless runs
that occupy 4 cells between them. Weighting by cell median collapses those to 4 numbers out of 557.
Two residual observations, neither a blocker:

- Cell occupancy is very uneven (median 4 frames, max 3 152, and 76 cells hold a single frame). A
  single-frame cell contributes its raw error as if it were a median. Restricting to cells with ≥3
  frames gives 2.27 mm instead of 2.42 mm, so the thin cells inflate the headline slightly. The
  paper's number is the conservative one, which is the right direction for a referee.
- The static-park cells are not what produces the edge number. Excluding every cell fed only by the
  two static runs leaves 550 cells, RMS 2.43, edge 3.42. The center-to-edge growth is carried by
  genuine carried-frame cells.

**One supporting fact worth the response letter.** A single global scale factor explains almost none
of the error. The best-fit measured-to-design scale is 1.0014, and removing it moves the RMS only
from 2.42 to 2.41 mm. So this is scatter and field distortion, not a systematic scale offset, which
is a stronger result than the paper claims and also defuses the obvious "your calibrator is 0.1 %
off" objection.

---

## 2. Blockers

### B1 — "length accuracy" is not justified, because the walked frame is the object that sets the rig's scale

This is the one that matters. `bundle_extrinsics.rs:263-277` sets the entire rig's metric scale from
the known inter-marker distances of the calibrator body:

```rust
// Scale: known marker spacing, else the requested camera baseline.
... ratios.push((body[i] - body[j]).norm() / seen);
let scale = match median(ratios) { Some(s) => s, ... };
for (_, t) in poses.values_mut() { *t *= scale; }
```

and `campaign-2026-10-17/CAMPAIGN_REPORT.md:6` confirms the rig in use carries "wand extrinsics of
18:05", while `extrinsic-frames/last-solution.json` carries `"world": "calibrator"`. The three-LED
right triangle with sides 149.5 and 196.5 mm is the same geometry named `Calibrator` in
`rig/rigid_bodies.json`. So the measurement reads back the lengths of the very object whose lengths
defined the millimetre. The median of the body's own ratios is forced to agree by construction.

That is not nothing — it is a real and useful measurement of **spatial consistency**, because the
scale is fixed by one median over the calibration poses while the test reports 557 independent cell
medians spread over 1.4 m, and the center-to-edge growth is a genuine field-distortion result that
no circularity can manufacture. What it is **not** is trueness against an independent standard, and
"length accuracy" plus "off by" asserts exactly that. Eichelberger 2016 is the wrong citation to
stand behind here, because that protocol's entire point is the ISO 5725 split into trueness,
precision and uncertainty, and it obtains trueness from a reference distance that is not the one the
system was scaled on (their Vicon volume is calibrated with a separate wand). Citing it while
reusing the scale object inverts the thing the reference is famous for. A reader who knows the paper
will ask this in round one.

The author's caliper checks do not rescue the claim. They confirm the body matches its design, which
is already assumed by the solver. They cannot confirm that a 149.5-mm design length is 149.5 mm of
world, because nothing in the chain measures world millimetres independently.

The fix is to claim what the data supports, which is consistency across the volume, and to say the
scale is self-referential. Four swaps, each at or under the current length.

**Swap 1, Section IV heading and first sentence (100 chars for 100, exact):**

> `\textbf{3-D length accuracy.} Lengths of a known object were off by \WalkRms\,mm RMS (\WalkRel\,\%).`

→

> `\textbf{3-D length spread.} Lengths of the scale object varied by \WalkRms\,mm RMS (\WalkRel\,\%).`

(98 chars, 2 under.)

**Swap 2, abstract (102 chars → 93):**

> `Lengths of a known three-LED frame carried through the capture area were measured to \WalkRms\,mm RMS.`

→

> `The three-LED frame that sets the rig scale held its lengths to \WalkRms\,mm RMS when walked.`

**Swap 3, Conclusion (106 chars → 98):**

> `Lengths of a known object were measured to \WalkRms\,mm RMS across the capture area, best near its center.`

→

> `The frame setting the rig scale held its lengths to \WalkRms\,mm RMS, best near the walked middle.`

**Swap 4, Limitations (74 chars → 70), replacing the clause that currently only mentions design
lengths:**

> `The length test used design lengths, not a coordinate-measuring reference,`

→

> `The walked frame also sets the rig scale and is design, not metrology,`

With those four, the `eichelberger2016` citation becomes defensible in its current position, because
the paper would then be pointing at that protocol as the thing still to be done rather than claiming
to have done it. The Conclusion already defers the rest.

### B2 — "near the center" and "at the edges" are undefined and do not mean the capture volume's center

`WalkIn` and `WalkOut` are computed in `make_figures.py` as radii about `np.median(_C, 0)`, the
median of the **occupied cell centroids**, with thresholds of 400 and 800 mm. Three problems follow,
and the third is the one that changes a claim.

1. The thresholds appear nowhere in the paper. A reader cannot tell whether "center" is a point, a
   cell, a sphere or a fraction of the volume.
2. That median is the center of **where the operator happened to walk**, at (−640, −187, 347) mm. It
   is not the center of the capture volume and not the centroid of the cameras, which sits at
   (−78, −340, 1676) mm — 1.45 m away. Measured from the camera centroid, *every* one of the 557
   cells is at r ≥ 800 mm, and the "center" bin is empty. So "near the center" is true only for a
   center the paper never defines and the reader will not guess.
3. "At the edges" suggests the edge of the capture volume. The r ≥ 800 mm bin is the outer shell of
   the walked path, whose cell cloud spans 1.4–1.5 m. The real working volume of this rig is larger
   than the walked region, so the sentence reads as a statement about the system's working envelope
   when it is a statement about one operator's path.

The numbers themselves are robust to the center definition — using the cell bounding-box midpoint
instead of the median gives 1.32 and 3.17 mm — so only the wording needs to change.

**Swap (198 chars → 190), covering the region clause and the growth sentence together:**

> `was carried through a \WalkSpan\,m region, one median per occupied 100-mm cell over \WalkCells{} cells \cite{eichelberger2016}. It grew from \WalkIn\,mm near the center to \WalkOut\,mm at the edges.`

→

> `walked \WalkSpan\,m of path, one median per 100-mm cell, \WalkCells{} cells \cite{eichelberger2016}. Error grew from \WalkIn\,mm within 0.4\,m of the path median to \WalkOut\,mm past 0.8\,m.`

This spends the word "occupied" and the preposition to buy the two thresholds, and it replaces the
pronoun `It` (see N1) at the same time. 8 characters under, so it also funds B1's +0 swap safely.

### B3 — the region-size claim overstates what was covered

`WalkSpan` prints `1.4--1.5`, built from `sorted(np.ptp(_C, 0))[::2]`, which takes the smallest and
largest of the three extents (1377 and 1516 mm) and hides the middle one (1436 mm). "a 1.4–1.5 m
region" therefore reads as a roughly cubic region about 1.45 m on a side, which a reader will take as
roughly 3 m³ of covered volume. The occupied cells total 0.557 m³, or **18.6 % of that bounding
box**. The frame visited a sparse, roughly path-shaped subset, not a filled region.

The B2 swap above fixes this by itself, because `walked \WalkSpan\,m of path` claims a path extent
rather than a filled region, which is exactly what the data is. No separate edit is needed. If the
author prefers to keep the word "region", then the honest version is "a path spanning 1.4–1.5 m",
which costs 3 characters over the current clause and still fits inside the B2 saving.

---

## 3. Prior-round hedges — all survived, one regression

Checked against `REVIEW_ARMSPLIT.md` B1–B4 and `REVIEW_ARMSPLIT_R2.md` B4/N1.

- **"traced" wording — still gone.** `grep` over `main.tex` finds no `traced`, no `traces to`, and no
  causal verb in the arm sentences. The R2-approved "points at the tracker" survives in spirit,
  though see N1 for the new phrasing.
- **R2 B4 ("two later runs with different registrations") — survived.** The Limitations sentence
  still reads `the follow-up is two later runs with different registrations`, the plural and the
  "different" are both intact. B1's swap above edits a different clause in the same sentence and
  leaves this one untouched.
- **R2 N1 (3.6 / 5.0 mm needs the re-homing label) — PARTIALLY LOST.** R2 required
  `3.6 mm median over 18 poses, 5.0 mm after re-homing`. The revision now reads
  `\ArmErrMed{} and \ArmErrMedB\,mm median`, which drops both the pose count and the re-homing
  condition and reintroduces exactly the ambiguity N1 closed. This is a regression against an
  accepted blocker fix, but it is not a new blocker of this round because the swap is cheap and the
  text is otherwise unchanged. Note that `\ArmPoses{}` is now defined and referenced nowhere.
  **Suggested restoration (130 chars → 131, +1, affordable from B2's −8):**

  > `Registered positions agreed less well, \ArmErrMed{} and \ArmErrMedB\,mm median, which a later static LED frame put on the tracker.`

  →

  > `Residuals were \ArmErrMed\,mm median over \ArmPoses{} poses, \ArmErrMedB\,mm re-homed, which a later static frame points at.`

- **"no 3-D accuracy claim" — deliberately retired, which is the author's call to make.** The old
  `This is self-consistency, not accuracy.` and the Limitations `There is no external 3-D reference`
  are both gone, and the Conclusion no longer defers 3-D accuracy. That is a legitimate consequence
  of adding a length measurement, and B1's swaps restore the hedge in a form that matches what was
  actually measured. Worth the author noting in the response letter that the removal was intentional,
  because a returning referee will look for those exact sentences.

---

## 4. Style check (co-author rules)

- **Paragraph opens with its point** — pass. The length result leads, the arm material follows.
- **Good before bad** — pass throughout. 2.4 mm RMS before the center-to-edge growth, the pair RMS
  before `Registered positions agreed less well`, the arm return before the pixel-correction shift.
- **No semicolons** — pass, zero in the added text.
- **Almost no colons** — pass. The only colon in the diff is inside `\ref{fig:arm}`, not prose.
- **Figures cited after shown** — pass, verified on the rendered page rather than guessed. On page 3,
  Fig. 4's caption sits at y=173 and Fig. 5's at y=339, while the `3-D length accuracy` paragraph
  begins at y=658. Both floats are above their first mention in the same column flow.
- **No invented data** — pass. Every printed number reproduces from the raw CSVs, and the two design
  side lengths match `rig/rigid_bodies.json` exactly.
- **Page budget** — the rendered PDF is 4 pages with the last reference ending at y=746 of 750 on
  page 4, so there is effectively zero slack. Every swap above is at or under the text it replaces,
  and the set nets out negative, so none of them can reflow a page.
- One readability failure, N1 below.

### N1 — the pronoun `It` has no antecedent

> `one median per occupied 100-mm cell over \WalkCells{} cells [27]. It grew from 1.4 mm near the center…`

The nearest noun is `cells`, then `frame`. The intended referent, the length error, is two sentences
back and was last named "Lengths … off by". A reader lands on "the cell count grew" or "the frame
grew" before recovering. The B2 swap replaces `It grew` with `Error grew` and closes this at no cost.

### Nits, no action needed

1. `WalkPn` (4.7) is computed, asserted into `numbers.tex` and referenced nowhere in `main.tex`.
   Dead on arrival, same as `SplitPairN` from the last round. Harmless.
2. `\ArmPoses{}` is likewise now unreferenced, a side effect of the arm-sentence compression. The N1
   restoration above puts it back to work.
3. The `frame_side_err_rms_mm` of 2.30 mm is within 0.12 mm of the cell-weighted 2.42 mm, so the
   whole weighting argument turns out not to change the headline. Worth one line in the response
   letter, because it pre-empts "did the weighting flatter you" — it did not.
4. The right-angle check moves the result by 0.003 mm. Keep it as a guard, but do not defend it as
   load-bearing if a referee asks.
5. `walk_lengths.py` is in the dataset repo and regenerates `walk-lengths.json` from the CSVs in a
   few seconds, so the Data and Code Availability claim holds for this experiment too. Verified by
   running an independent reimplementation to identical output.

---

## 5. Summary

The arithmetic is clean and the experiment is better than the paragraph admits. The detector cannot
confuse the calibrator with the Dobot marker, the cell weighting is honest and conservative, the gate
is in a flat region, and the center-to-edge growth is a real result that survives every reasonable
reweighting. The problem is the framing. Calling a measurement of the object that defines the rig's
millimetre "length accuracy", and hanging Eichelberger 2016 on it, claims trueness against an
external standard that this setup cannot provide. B1 fixes that in four swaps that each cost nothing.
B2 and B3 fix a center and a region size that currently mean something other than what the reader
will take them to mean, in one combined swap that comes in 8 characters under budget and also repairs
the dangling pronoun. The R2 re-homing hedge should be restored while the paragraph is open.

VERDICT: FIX (3 blockers)
