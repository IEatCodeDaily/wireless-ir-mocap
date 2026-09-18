# Thesis TODO — accuracy work you're doing by hand

Written 2026-09-18. Items 1 and 2 (capture-time grouping + rolling-shutter row
correction) are done and committed as `e50c9c4`; they are not repeated here.

Zotero references are in the **Thesis** collection, items 192-208. Each task
below names the ones that matter for it.

---

## 3. Centroid bias on saturated blobs

**Why.** Tracking runs at gain 64 with peak 230-255, so the marker image is
clipped flat on top. `centroid_detector.c` computes `x_q4 = 16*sum_x/area` —
an unweighted area centroid, no intensity weighting. Alexander & Ng (Zotero
192) show the centroid estimator is free of systematic error only when the
spot is band-limited below the sensor's sampling frequency; a clipped spot is
not, so expect pixel-locking (bias toward pixel centres) that no amount of
averaging removes.

**Measure before changing anything.** Static marker, 1000 frames, one camera:

- plot centroid x and y against sub-pixel position using the linear-stage
  method from Aurand et al. (Zotero 202), or failing a stage, translate the
  marker in known steps;
- look for a sawtooth in the residual with a 1 px period — that is
  pixel-locking, and its amplitude is your systematic error.

If the amplitude is under ~0.1 px, stop: it is below the calibration noise
and not worth code.

**If it is real, two options, cheapest first.**

1. Defocus or add ND until peak sits at 200-240 instead of clipping. No code,
   and it is what Alexander & Ng's band-limiting argument actually asks for.
2. Intensity-weight the moments: `sum_x += luma * x` in `moments_add_run`
   instead of `sum_x += x`. One extra accumulator per run; `peak_luma` is
   already tracked so the plumbing exists. Note this changes `area` semantics
   for the eccentricity filter — check `moments_eccentricity` if you enable it.

A saturated-centre + Gaussian-edge model (Zotero 205) beats the gray-weighted
centroid in exactly this near-saturated regime, but it is an FPGA-scale
change; treat it as the documented upgrade path, not the next step.

**Files.** `firmware/ftm_clocksync/main/centroid_detector.c`
(`moments_add_run` ~line 64, centroid emit ~line 704).

---

## 4. Accuracy evaluation protocol  ← thesis blocker, no code

There is still no measured 3D accuracy number (KNOWN_ISSUES, "High for
physical validation"). This is the one item that cannot be substituted with
more engineering.

**Protocol** — Eichelberger et al. (Zotero 201) is a drop-in template:

1. Two markers on a rigid bar at a known separation (calipers, record the
   number and your uncertainty).
2. Static test: bar at rest at N positions across the volume; report
   mean/SD of measured bar length per position.
3. Dynamic test: move the bar through the volume at roughly the speed you
   care about; same statistic.
4. Report the error map, not a single number — Aurand et al. (Zotero 202)
   show error grows nonlinearly toward the edges of the capture volume, so a
   centre-only number overstates the system.

**Single-marker workaround.** The estimator is single-marker today. Either run
the two bar markers in separate passes and difference the reconstructed
positions, or treat this as the forcing function for two-marker support. The
Aurand linear-stage method is single-marker by construction and works now.

**Comparison row for the write-up.** MoCapRasp, 4 Raspberry Pi cameras, ~1 cm
(Zotero 207). AsterTrack (Zotero 206) for the open multi-camera comparison.
Commercial reference: sub-200 um over 135 m^3 with 42 cameras (Zotero 202) —
useful to state honestly what class this system is and is not in.

---

## 5. Wand calibration instead of the checkerboard

**Why.** Node 3 detects the marker in 4 frames out of 2024, and extrinsics
need the board fully visible in >= 2 cameras simultaneously, so calibration is
blocked on the worst camera. A 1-D wand only needs pairwise overlap: cameras
that never share a view of a static board can still be linked through the
wand's trajectory.

**Method.** Mitchelson & Hilton (Zotero 198) is the classic. Because your
cameras are not hardware-synchronised, look at the unsynchronised variants
first: Zotero 199 (timestamp matching + pixel fitting, then EKF) and Zotero
200 (time offset as an optimisation variable, 1.4-1.7 mm reconstruction error
on fixed points, vs. materially worse when offsets are ignored).

Note the capture-time work already landed makes this easier: with row-corrected
hub-clock timestamps you are closer to Zotero 199's "has timestamps" case than
to Zotero 200's harder no-timestamp case.

**Implementation.** `solve_extrinsics.py` already runs as a subprocess, so
this stays out of Rust. OpenCV has no wand solver, but
`scipy.optimize.least_squares` over wand-length residuals is roughly 60 lines.
Keep the existing checkerboard path — it is a good cross-check when all
cameras *can* see the board.

**Files.** `mocap/studio/server/tools/solve_extrinsics.py`,
`mocap/studio/server/src/extrinsic.rs`.

---

## 6. Gain 64 as default — TEST, do not just set it

You were right to push back. Do NOT flip the default until node 3's optics are
settled, because gain and the IR filter trade against each other: the right
gain with a filter fitted is not the right gain without one, and node 3's
missing filter is exactly the variable in flux.

Measured on node 0 (`docs/tracking-performance-status.md` §7.2):

| gain | peak | markers/frame |
|---|---|---|
| 32 | 166 | 0.00 |
| 48 | 210 | 0.19 |
| 64 | 230 | **1.00** |

Fleet start currently reverts to gain 8 and detects nothing, so the current
default is definitely wrong — but "64" is a node-0 number.

**Before promoting it, check on every node:**

1. markers/frame at the intended default (needs to be 1.00, not 0.19);
2. peak stays under saturation — this interacts directly with item 3 above,
   since gain 64 is what puts node 0 at 230 and QVGA at a pinned 255;
3. `truncated` and `detector_overflows` stay at 0 — higher gain lifts noise
   above threshold and can flood the detector with false components;
4. no per-node divergence: node 3's sensor peaks 255 where node 1 peaks 136
   (`references/node-hardware-variation.md`), so one global gain may be the
   wrong shape and a per-node value may be needed.

If (4) holds, the honest default is per-node calibration stored alongside
intrinsics, not a single constant.
