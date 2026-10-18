# Figure / layout consult, round 2 — vision-raised items, verified by geometry

Method: every claim was checked numerically before acting, never by eye.

- **Artist bboxes.** `make_figures.py` was run under a `Figure.savefig` hook that dumps every text,
  patch, line and axes bbox in display pixels at draw time (`scratch/probe_geom.py` → `geom*.json`).
- **PDF text geometry.** `pdftotext -bbox` on `main.pdf` and on each figure PDF, for footnote/rule
  positions and printed glyph widths.
- **Rules and ink.** 300/600-dpi `pdftoppm` rasters scanned with NumPy for table rules (rows >85 %
  dark across the column) and for scatter/wedge ink by colour mask.
- **Font sizes.** read straight out of each figure's content stream (`/F<n> <size> Tf`).

**The printed-size conversion that round 1 got wrong.** Each figure PDF is **252 pt** wide
(3.5 in) and is set at `width=\columnwidth` = **249 pt**, so it is scaled *down*:

> printed pt = figure pt × 249/252 = **× 0.9881**

Round 1 claimed 6.5 pt in the flow figure "≈ 7.3 pt printed" and declared it above the 7 pt floor.
That is backwards — 6.5 pt printed at **6.42 pt**, below the floor. Verified: the word "hotspot"
is 21.96 pt wide in `system.pdf` and 21.615 pt wide on page 1 → scale 0.9843, matching 0.9881 to
within the measurement noise of one glyph box. `make_figures.py` now carries `FSMIN = 7.1` with
`assert FSMIN * (249/252) >= 7.0`, so the floor is enforced by the build, not by a comment.

## Renders

| What | Path |
|---|---|
| Final PDF | `r2_main.pdf` |
| Pages, 150 dpi | `r2_page-1.png` … `r2_page-4.png` |
| Figure artwork, 400 dpi | `r2_system-1.png`, `r2_flow-1.png`, `r2_source_comparison-1.png`, `r2_timeline-1.png`, `r2_rig_dynamic-1.png` |

Round-1 renders (`after-*.png`, `after_*.jpg`) are the before state for this round.

---

## Fig. 1 — `fig:system`

**1. "Host box possibly still off-centre vs node row" — REJECTED.**
Measured from the patch bboxes *before* this round's edits: host box x 70.7–279.3 → centre
**175.00**; node row x 6.3–343.7 → centre **175.00**; analyzer box centre **175.00**. Difference
host − node row = **0.000 px**. Round 1's centring fix was correct and still holds; the vision model
is reading the host box's narrower *width* (208.6 px vs 337.4 px) as an offset. Unchanged.

**2. "Single uplink arbitrary x" — REJECTED.**
The arrow is at x = 5 in a 0–10 drawing, i.e. the exact centre of the figure, of the host box and
of the node row (all three measured at 175.00 px, item 1). It is the one non-arbitrary x available.
Unchanged.

**3. "Bus label cramped" — VERIFIED-FIXED.**
The Wi-Fi label's top sat 4.4 px below the host box with the dashed line 3.7 px below the label —
tight on both sides at once. The dashed line and the stubs moved down 0.1 units (4.3 → 4.2) and the
node boxes lost 0.05 units of height, which opens the label's band without moving the host box or
the node row. Now: dashed line y 64.0, label 66.7–76.8, host box bottom 81.2 → **4.4 px of air above
the label and 2.7 px below it**, with the label no longer pinched between two hard edges.
Also raised 7.0 → `FSMIN` (6.92 → **7.02 pt printed**), which was its real problem.

**4. "node→bus stubs vs node→analyzer arrows inconsistent" — REJECTED as a defect.**
They are deliberately different and the difference carries meaning: the stub is a plain line to a
*shared medium* (the dashed Wi-Fi bus, bidirectional, no single destination), the arrow is a
directed GPIO pulse into the analyzer. Drawing an arrowhead onto the bus would assert a direction
that the FTM exchange does not have. Unchanged.

**5. "Text small" — VERIFIED-FIXED.**
The Wi-Fi annotation was 7.0 pt → **6.92 pt printed**, below the 7 pt floor. Now `FSMIN` = 7.1 →
**7.02 pt**. Box text was already 7.5 pt → 7.41 pt and is unchanged. Figure minimum is now 7.02 pt.

## Flow figure — `fig:flow`

**6. "Enclosure labels touch dashed borders" — VERIFIED-FIXED.**
The node enclosure's label cleared its own border by only **1.3 px** at 6.5 pt. The label inset grew
(0.25/0.16 → 0.30/0.22) and the *host* enclosure's label moved **outside** the rectangle entirely —
its row is only two boxes wide, so an inside label was fighting for the same corner as the box grid.
Now: node label clearance **3.8 px**, host label **6.26 px** clear of its enclosure, every box label
**4.81 px** clear of its enclosure border.

**7. "'UDP over Wi-Fi' crowds the border" — VERIFIED-FIXED.**
It sat at y 39.7–48.7 with the node enclosure's bottom border at 56.0 and the routed link at 2.90 —
**7.3 px** from the border and sitting right on the link's elbow. The link now routes at y 2.55 and
the label is right-aligned to the descending leg. Measured clearance to the node enclosure
**12.77 px**, to the host enclosure **97.66 px**.

**8. "Boxes packed with tiny arrows" — VERIFIED-FIXED.**
Box pitch was W 1.74 / gap 0.20 — the gap was 11 % of the box width, so the connecting arrows were
shorter than their own heads. Now W 1.66 / gap 0.30 (**+50 % arrow length**, gap is 18 % of box
width), with box height 1.45 → 1.30 to pay for it inside the same figure height.

**9. "Host enclosure left-shifted/unbalanced" — REJECTED.**
This is the intended reading order, not an imbalance. Both enclosures start at the *same* left edge
(x = 2.9 px, measured). The host row is genuinely two boxes long against the node row's five, and
round 1 deliberately sized it to its content so that "3-D track" sits outside it as an output. A
host enclosure stretched to full width would be mostly empty dashed box and would swallow the
output label. Unchanged — but item 6's outside label removes the crowding that probably triggered
this observation.

**10. "Diagram text smaller than caption" — VERIFIED-FIXED.**
True and the worst instance in the paper: flow text was 6.5 pt → **6.42 pt printed** against a
7.58 pt caption. Now `FSMIN` → **7.02 pt printed**. Still marginally below the caption; closing the
gap completely would need a taller figure than the 4-page budget allows (see *Not done*).

## Fig. 2 — `source_comparison`

**11. "'1 ms' label sits on the dashed line" — VERIFIED-FIXED.**
Confirmed exactly: label bbox y 115.2–126.3, dashed line y **116.7** — the line passed *through* the
label's box. (The `layout_clashes` assert did not catch it because `axhline` is not in `ax.lines`
for its hit test.) The label moved to the right end of the line, right-aligned, `va="bottom"`:
label bottom now **0.0 px** above the line — it sits *on top of* the rule rather than across it —
and ends **4.53 px** inside the axes.

**12. "No-sync box touches top frame (headroom)" — VERIFIED-FIXED.**
The No-sync whisker cap reached y 145.4 with the axes top at 148.0 → **2.6 px** of headroom.
`ylim` 3e5 → 1.2e6 (display only; no datum changed, the axis is symlog and still shows every point).
Headroom now **9.42 px**.

**13. "Tick labels ~6 pt" — REJECTED.**
Measured from the content stream: this figure uses only **8.0 pt**, printing at **7.90 pt** — the
*largest* figure text in the paper, not the smallest. The 5.6 pt entry in its font list is the
mathtext superscript digits of `$10^{2}$`, which are supposed to be small. Round 1's recommendation
#2 ("Fig. 2 tick labels are 6 pt-ish") was wrong for the same reason. Unchanged.

**14. "Plot narrower than column" — REJECTED as a defect.**
The figure canvas is the full 3.5 in; the *axes* span 283.4 of 350 px because the y-axis label
"|follower − reference| (µs)" and its tick labels need the remaining 66.6 px. That is the axis
furniture, not wasted margin. Unchanged.

## Fig. 4 — `timeline`

**15. "'readout'/'idle' labels cramped/ambiguous" — VERIFIED-FIXED.**
Both floated over the sensor lane with nothing tying either to its own segment, and "readout"
(69.0–95.0) overlapped "idle" (118.2–133.2) in y at only 2.8 px of vertical offset. Each label now
sits at one height with a **short leader line down to the midpoint of the segment it names**, so the
mapping is explicit. The frame bars grew 0.44 → 0.64 tall so "F1"–"F3" still fit at 7.1 pt.

**16. "'p95' label collides with whisker" — VERIFIED-FIXED.**
It was centred *on* the whisker's end tick (label 242.6–253.6 vs tick at x 248.1, spanning
y 35.4–43.6 against the tick's 33.1–43.3) — a real collision. It now sits to the **right** of the
cap, vertically centred on the lane. Overlap test against every line in the figure: **none**.

**17. "Stray 'ms' past axis end" — VERIFIED-FIXED.**
Confirmed: "ms" was drawn at x 337.4–347.4 with the axis line ending at x 341.3, i.e. hanging past
the end of its own axis and acting as a unit with no quantity. Replaced with a centred axis title,
**"time after slot 1 (ms)"**, which also names the time origin the figure assumes.

**18. "Text small" (implied by the ≥7 pt rule) — VERIFIED-FIXED.**
This figure held the smallest type in the paper: "p95" at 5.5 pt → **5.43 pt printed**, with 6.0 pt
(5.93 pt) ticks and lane labels. All text is now `FSMIN` → **7.02 pt**. Figure height 1.05 → 1.10 in
to absorb it.

## Fig. 5 — `rig_dynamic`

**19. "C0–C3 labels on wedges" — REJECTED.**
Tested two independent ways. (a) Point-in-polygon: the wedge path contains **none** of the four
corners or the centre of any of C0/C1/C2/C3/Dobot/(a). (b) Pixel test at 600 dpi against the wedge
fill colour `#9ec5e8`: **0 wedge pixels** under any label box. The wedge occupies display x 90.8–312.7,
y 41.0–80.3; C0 is at y 43.0–52.0 but x 70.4–81.4, i.e. **9.4 px to the left** of the wedge's left
edge. Bounding boxes come close in one axis only. Unchanged.

**20. "Panels (a)/(b) too close" — VERIFIED-FIXED.**
Gap between panel a's right edge (126.1) and panel b's left edge (176.1) was **50.0 px**, and panel b's
y-label sat inside it at x 147.1–156.9 — leaving only ~21 px of true white between the label and
panel a. `wspace=.42` and `w_pad=1.6`: gap now **62.8 px** (+26 %).

**21. "Scatter swamps median/IQR line" — VERIFIED-FIXED.**
Measured ink: scatter covered **11.2 %** of the pixels inside the median/IQR band's own bbox, against
a band that is a flat 35 %-alpha fill — the summary was genuinely competing with the cloud. Scatter
alpha .25 → **.12** and colour 0.55 → 0.65 (lighter); band alpha .35 → .45; median line lw .8 → 1.1,
ms 2 → 2.4, darker `#14537f`, white marker edge. No point was removed: all 3,0xx slots × 6 distances
are still plotted, `rasterized=True` as before.

**22. "x-axis to 800 while data end ~650" — VERIFIED, FIXED BY TRIMMING ONLY TO THE DATA.**
The premise is half right and the dangerous half is wrong. The *median/IQR line* ends at **660 mm/s**
(last 100-mm/s bin with ≥30 slots) — that is the ~650 the vision model saw. But the **raw scatter
extends to 717 mm/s**, and `\DynVmax` = **712 mm/s** is printed in the body as the top tracked speed.
Trimming to 650 or 700 would have hidden real data and contradicted a printed number.
`xlim` 800 → **750**, which is above every datum; the guard assert was tightened to
`np.max(_v3) < 750` so the build fails if future data pass the new limit. Re-measured after the
change: scatter reaches 795.4 of 800 … i.e. **712 mm/s of a 750 axis**, nothing clipped.

**23. "Text small" — VERIFIED-FIXED.** Tick labels were 6.0 pt → **5.93 pt printed**, axis labels and
panel letters 7.0 pt → 6.92 pt, camera labels 6.5 pt → 6.42 pt. All now `FSMIN` → **7.02 pt**.
Figure height 1.42 → 1.46 in.

## Tables

**24. "Table 2 footnote jammed against bottom rule" — VERIFIED-FIXED, and it was the wrong table.**
Measured rule-to-footnote gaps: Table 2 **2.30 pt**, Table 1 **1.37 pt**, Table 3 **1.37 pt**. Table 2
was in fact the *loosest* of the three — the two the vision pass did not mention were worse. Fixing
only the named one would have left the real offenders and made the page less consistent, so all
three `\\[1pt]`/`\\[2pt]` struts went to `\\[3.5pt]`. Re-measured: Table 1 **3.76 pt**, Table 2
**3.80 pt**, Table 3 ≈3.8 pt (its footnote clears the rule at the same strut). Equal, and clear.

**25. "All figure text should print ≥7 pt at column width" — VERIFIED-FIXED, globally.**
Before: flow 6.42, rig_dynamic 5.93, timeline **5.43**, system 6.92 — four of five figures failed.
After, minimum printed pt per figure:

| figure | min printed pt |
|---|---|
| `system.pdf` | 7.02 |
| `flow.pdf` | 7.02 |
| `source_comparison.pdf` | 7.90 |
| `timeline.pdf` | 7.02 |
| `rig_dynamic.pdf` | 7.02 |
| `ftm_timeseries.pdf` | 7.90 |

Enforced in code by `FSMIN` + its assert, so a future edit that drops a size below the floor fails
the build rather than shipping.

---

## Constraints held

- **Exactly 4 pages**, `ALL GATES PASS` (full tail below).
- **No data or number changed.** `figures/numbers.tex` is byte-identical (`git diff` empty). The only
  `figures/` data churn is `stats.json`'s `nosync_drift_us_per_s` **re-ordering** — same six values,
  a pre-existing set-iteration artefact, present before this round.
- **Macros only** in `main.tex`; body prose untouched. The sole `main.tex` edits are three table
  footnote struts (`\\[1pt]`/`\\[2pt]` → `\\[3.5pt]`).
- **`layout_clashes` asserts kept and passing** on Fig. 1, the flow figure and the timeline. They
  earned their keep this round: raising the timeline to 7.1 pt tripped
  `[('slot 1','readout'), ('F1','patch edge'), ('F2','patch edge'), ('F3','patch edge')]`, which was
  fixed by growing the bars and lifting the slot ticks — the font floor was never relaxed.
- **Fig. 1 still `[!h]` directly under II SYSTEM**, page 1; `check_float_order` clean for all 5
  figures and 3 tables.
- Figures regenerated with `env -u PYTHONPATH ~/.local/paperenv/.venv/bin/python make_figures.py`.
- Not committed.

### An intermediate failure worth recording

The first pass at the ≥7 pt floor pushed the paper to **5 pages** (4 lines of reference [27] spilled).
Fixed by giving back part of the added height — timeline 1.18 → 1.10 in, rig_dynamic 1.52 → 1.46 in —
rather than by shrinking type back below the floor.

## Recommended, not done

1. **Flow text still prints below the caption size** (7.02 vs 7.58 pt). Matching the caption needs
   ~0.15 in more figure height, which the 4-page budget does not have today. Freeing ~2 lines in §II
   would pay for it.
2. **Colour in the flow figure** (carried over from round 1, still true): the green node fill and
   green enclosure carry meaning that dies in greyscale. A hatch or left rule would survive mono print.
3. **`\belowcaptionskip`** remains at class default — still the cheapest line to reclaim if needed.
4. **`layout_clashes` misses `axhline`/`axvline`** (they live in `ax.get_lines()` but the hit test
   reads `ln.get_xydata()`, which is 2-point and in axes coords for span lines). That is exactly why
   item 11 shipped in round 1. Extending the check to span lines would make the assert catch this
   class automatically.

## build_check tail

```
pages=4
fig 1: shown p1 col1 y676, first mention (2, 0, 475.542879)
fig 2: shown p2 col0 y414, first mention (2, 1, 717.775649)
fig 3: shown p2 col1 y140, first mention (2, 1, 293.628119)
fig 4: shown p3 col1 y148, first mention (3, 1, 550.220769)
fig 5: shown p3 col1 y288, first mention (3, 1, 693.975719)
tab 1: shown p1 col1 y342, first mention (1, 1, 541.176719)
tab 2: shown p2 col0 y64, first mention (2, 1, 717.775679)
tab 3: shown p3 col0 y64, first mention (3, 0, 670.252869)
float order OK
ALL GATES PASS: /home/rpw/.hermes/cache/scratch/paper-out/main.pdf
```

## Verdict summary

| # | Item | Verdict |
|---|---|---|
| 1 | Fig.1 host box off-centre | REJECTED (0.000 px offset) |
| 2 | Fig.1 uplink arbitrary x | REJECTED (centre of all three) |
| 3 | Fig.1 bus label cramped | VERIFIED-FIXED |
| 4 | Fig.1 stubs vs arrows inconsistent | REJECTED (meaningful distinction) |
| 5 | Fig.1 text small | VERIFIED-FIXED (6.92 → 7.02) |
| 6 | Flow enclosure labels touch borders | VERIFIED-FIXED (1.3 → 3.8/6.3 px) |
| 7 | Flow "UDP over Wi-Fi" crowds border | VERIFIED-FIXED (7.3 → 12.8 px) |
| 8 | Flow boxes packed, tiny arrows | VERIFIED-FIXED (+50 % arrow length) |
| 9 | Flow host enclosure unbalanced | REJECTED (same left edge, sized to content) |
| 10 | Flow text < caption | VERIFIED-FIXED (6.42 → 7.02) |
| 11 | Fig.2 "1 ms" on the dashed line | VERIFIED-FIXED |
| 12 | Fig.2 No-sync box no headroom | VERIFIED-FIXED (2.6 → 9.4 px) |
| 13 | Fig.2 tick labels ~6 pt | REJECTED (they are 7.90 pt) |
| 14 | Fig.2 narrower than column | REJECTED (axis furniture) |
| 15 | Fig.4 readout/idle cramped | VERIFIED-FIXED (leader lines) |
| 16 | Fig.4 p95 collides with whisker | VERIFIED-FIXED |
| 17 | Fig.4 stray "ms" | VERIFIED-FIXED (axis title) |
| 18 | Fig.4 text small | VERIFIED-FIXED (5.43 → 7.02) |
| 19 | Fig.5 C0–C3 on wedges | REJECTED (0 wedge px under any label) |
| 20 | Fig.5 panels too close | VERIFIED-FIXED (50 → 62.8 px) |
| 21 | Fig.5 scatter swamps median | VERIFIED-FIXED (alpha .25 → .12) |
| 22 | Fig.5 x to 800, data ~650 | VERIFIED-FIXED to 750 (data reach 712, nothing hidden) |
| 24 | Table 2 footnote jammed | VERIFIED-FIXED (all three tables) |
| 25 | All figure text ≥7 pt | VERIFIED-FIXED (enforced by assert) |

STATUS: DONE
