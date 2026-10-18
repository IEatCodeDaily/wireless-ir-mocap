# Referee report — IEEE Sensors Letters

**Manuscript:** "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Camera Nodes:
Clock and Capture-Timing Characterization"
**File reviewed:** `paper/review/rev13-figrev2.pdf` (4 pages, 612×792 pt, xdvipdfmx, built 2026-10-18 18:40)
**Sources cross-read:** `paper/main.tex`, `paper/figures/numbers.tex`, `paper/figures/table_capture.tex`, `paper/make_figures.py`

## Verdict summary

No blocking issues. Everything I could falsify, I tried to falsify, and the paper held.
Two cosmetic items are listed as optional polish. Neither changes a claim, a number, or
legibility at print size.

A note on method, because it changed one of my findings. `pdftotext -bbox` reports **14
word-box overlaps on page 3**, nine of them between the Fig. 5 axis labels (`x (m)`,
`marker speed (mm/s)`) and the Fig. 5 caption line 1. Two separate vision passes also
*asserted* a collision. All of it is wrong. A 300-dpi ink-column scan of the rendered page
shows the axis-label ink ends at **y = 279.36 pt** and the caption ink begins at
**y = 288.24 pt**, an 8.9 pt clear band with zero ink in between (scan over x = 314–564 pt,
every row 279.60–288.00 pt reads ink = 0). The overlapping boxes are poppler's font
bounding boxes for STIX glyphs, which are taller than the inked glyph. Same story for the
page-1 and page-2 "overlaps" (10 and 30 bbox hits, zero ink collisions). I report this so
the finding is not re-raised by the next reader running the same bbox check.

---

## 1. Figures and tables: clean, legible, professional

**Pass.**

Five figures, three tables, all present and all referenced.

| Float | Page/col | Drawn at | Min. type |
|---|---|---|---|
| Table 1 (prior work) | p1 col1 y342 | LaTeX `\footnotesize`/`\scriptsize` | 7.0 pt |
| Fig. 1 system | p1 col1 y676 | `system.pdf`, 252×70.56 pt | 7.1 pt |
| Table 2 (GPIO offsets) | p2 col0 y64 | LaTeX | 7.0 pt |
| Fig. 2 source comparison | p2 col0 y414 | `source_comparison.pdf`, 252×115.2 pt | 7.1 pt body |
| Fig. 3 flow | p2 col1 y140 | `flow.pdf`, 252×70.56 pt | 7.1 pt body |
| Table 3 (capture timing) | p3 col0 y64 | LaTeX | 7.0 pt |
| Fig. 4 timeline | p3 col1 y148 | `timeline.pdf`, 252×79.2 pt | 7.1 pt |
| Fig. 5 robot arm | p3 col1 y288 | `rig_dynamic.pdf`, 252×105.12 pt | 7.1 pt |

Figures are drawn at `figsize=(3.5, h)` and included at `width=\columnwidth`, so scale is
1:1 and the matplotlib point size is the printed point size. `make_figures.py` pins
`FSMIN = 7.1` and asserts `FSMIN * (249/252) >= 7.0`, which is the right guard and it holds.

**The only sub-7 pt text in the whole document is mathematical superscript/subscript, which
is correct typesetting, not a legibility fault:**

- `source_comparison.pdf` has three glyphs at **5.6 pt**: the exponent digits `0`, `2`, `4`
  of the y-tick labels `10^0`, `10^2`, `10^4`. The `10` base is at 7.1 pt. A 600-dpi read of
  the axis confirms all three labels render correctly as `10⁴ / 10² / 10⁰` with the exponent
  properly raised and attached.
- `flow.pdf` has five glyphs at **4.97 pt**: the subscripts `0` (×2) and `r`, `o`, `w` in the
  host box's `$t_0 + y\,t_\mathrm{row}$`. A 300-dpi crop confirms both subscripts are legible
  and correctly positioned.

A 5.6 pt exponent on a 7.1 pt base is the normal LaTeX/mathtext ratio (≈0.7) and is
standard in IEEE figures. I would not ask for a change. The alternative — forcing exponents
to 7 pt — would look worse.

Other checks, all clean:

- **Fonts:** every font embedded and subsetted. No Type 3 anywhere (all Type 1C or CID
  TrueType), so IEEE PDF eXpress will not reject it.
- **Fig. 5 internal spacing:** 600-dpi scan of `rig_dynamic.pdf` shows the last figure ink at
  y = 105.00 pt of a 105.12 pt canvas, i.e. the axis labels sit flush at the canvas edge with
  nothing clipped and nothing spilling. Combined with the 8.9 pt page-level gap to the
  caption, the float is tight but correct.
- **Fig. 4 timeline:** nine distinct ink bands between 3.72 and 76.80 pt on a 79.2 pt canvas,
  no band abutting another — the slot/sensor/CPU/Wi-Fi rows are cleanly separated.
- **Table 2** spans x = 48.96–297.00 pt against a column of 48.93–297.00 pt. Exactly full
  measure, no overflow. No overfull-box ink outside the text block on any page.
- **Page 4 balance:** left column bottom 749.2 pt, right 746.2 pt, 3.0 pt apart. Well
  balanced; the `\IEEEtriggeratref` comment in the source documents that natural flow beat
  every forced value, which matches what I measure.

## 2. Float appears before first mention

**Pass.** Ran the repo's own `check_float_order.py` against the compiled PDF (reading order
= page, column, y). Output: **`float order OK`**, exit 0. Every float's caption precedes its
first body mention:

```
fig 1: shown p1 col1 y676, first mention (2, 0, 475.5)
fig 2: shown p2 col0 y414, first mention (2, 1, 717.8)
fig 3: shown p2 col1 y140, first mention (2, 1, 293.6)
fig 4: shown p3 col1 y148, first mention (3, 1, 550.2)
fig 5: shown p3 col1 y288, first mention (3, 1, 694.0)
tab 1: shown p1 col1 y342, first mention (1, 1, 541.2)
tab 2: shown p2 col0 y64,  first mention (2, 1, 717.8)
tab 3: shown p3 col0 y64,  first mention (3, 0, 670.3)
```

Table 2 and Fig. 2 are the tightest case — both land on page 2 column 0 while the first
mention is page 2 column 1 — and both are safely ahead. Fig. 1 under `[!h]` immediately
after `\section{System}` is the right placement choice and survives the current float
budget.

## 3. Prose

**Pass.**

- **Paragraph openers:** every body paragraph opens with its point. Eleven of eighteen use an
  explicit `\textbf{}` topic lead (Five clock sources, Repeatability, Timer backends,
  Residuals are not alignment, Software path, Hardware path, Clock and capture terms,
  Row-readout offset, Centroid delivery latency, Rate ceiling, 3-D self-consistency). The
  seven unlabelled ones also lead with the claim, not with setup: "Triangulating a marker
  from several cameras requires simultaneous views…", "What is missing is a separate account
  of the two timing terms…", "Three details proved essential.", "The hardware path reduced
  the variable term of the capture delay to a few microseconds." That last one is the
  strongest kind of opener — the section's result stated before any method.
- **Semicolons:** zero in prose. `grep ";"` returns four hits, all of them inside `%`
  comments (lines 2, 4, 83, 119 — build notes and firmware hashes). Clean.
- **Colons:** two in prose — the title's `Camera Nodes: Clock and Capture-Timing
  Characterization` (line 21) and the Fig. 1 caption `(arrows: optical axes)` (line 182).
  Both are load-bearing and idiomatic. The other `grep` hits are the `\thanks` e-mail, a
  section title, and a comment.
- **Stumbles:** none found. No doubled spaces, no doubled commas, no orphaned clauses. Comma
  chains stay at or under three phrases. Citations sit at sentence end throughout. Coined
  terms are italicised where defined (`\emph{Live FTM}`, `\emph{FTM holdover}`,
  `\emph{delay-removed spread}`, `\emph{spread}`) and used plain thereafter — consistent.
- **Abstract:** 195 words, inside the 150–250 window. No citations. Every abbreviation it
  uses (FTM, IEEE 802.11) is expanded on first use within the abstract itself.

A sentence I want to single out as good referee practice, because most papers omit it:
"The read paths differ, so these ratios are not the time source alone." The paper reports a
32×/30×/108× advantage and then immediately tells the reader why that number is not a clean
attribution. Same for "Over 60 s the fitted rate alone holds the clock, so this does not show
the gain of live updating." The paper argues against its own headline numbers where the data
demand it.

## 4. Numerical agreement across abstract, body, tables, captions, conclusion

**Pass.** Every printed number derived from data flows through `\newcommand` macros in
`figures/numbers.tex`, generated by `make_figures.py` from the dataset. Nothing is typed by
hand, so the four surfaces cannot drift. I verified the macro chain for each headline claim:

| Claim | Macro | Value | Abstract | Body | Table | Caption | Conclusion |
|---|---|---|---|---|---|---|---|
| Clock SD, 4 live-FTM records | `\LiveFourSdLo--Hi` | 0.60–0.67 µs | ✓ L31 | ✓ L131, L135 | ✓ T1 row "This" L62 | — | ✓ L194 |
| Clock max, same | `\LiveFourMaxLo--Hi` | 1.56–1.94 µs | ✓ L31 | ✓ L135 | ✓ T1 L62 | — | ✓ L194 |
| HW delay-removed spread | `\HwJitMed` | 1.4 µs | ✓ L31 | ✓ L162 | ✓ T3 `1.4/2.9` | — | "a few microseconds" |
| SW delay-removed spread | `\SwJitMed` | 14 µs | ✓ L31 | ✓ L160 | ✓ T3 `14/198` | — | — |
| Row uncertainty | `\RowHalfMs` | 1.6 ms | ✓ L31 | ✓ L166 | — | — | "larger than both terms" |
| Arm p95 >500 mm/s | `\DynHiPn` | 1.6 mm | ✓ L31 | ✓ L188 | — | ✓ Fig. 5b | — |
| Run length per path | `\AbDur` | 90 s | ✓ L31 | ✓ L159 | ✓ T3 note | — | — |
| Frame rate | `\AbFps` | 35 | — | ✓ L119, L159 | — | ✓ Fig. 4 | — |

Cross-checks against Table 2 that could have broken and did not:

- Body L131 "the two holdover records (SD `\HoldSdLo--\HoldSdHi`, max `\HoldMax`)" resolves to
  0.63–0.77, max 1.94. Table 2 holdover rows read SD 0.63 / 0.77, max 1.62 / 1.94. Agrees.
- Body L131 "four live-FTM records (SD 0.60–0.67, max 1.94)" against Table 2 live rows C1/H1/H2/H3:
  SD 0.67 / 0.64 / 0.60 / 0.60 (range 0.60–0.67 ✓), max 1.69 / 1.56 / 1.62 / 1.94 (max 1.94 ✓,
  and `\LiveFourMaxLo` = 1.56 is the record minimum ✓).
- Timer-backend SDs 25.7 / 1.08 / 0.52 µs are the one place decimals appear literally in prose,
  and `make_figures.py:183` asserts exactly those three values against the data before the
  build proceeds. The derived ratios 50× (SD) and 24× (IQR) are macros; 25.7/0.52 = 49.4 → 50 ✓.
- `\QuantDiffSd` = 0.41 µs matches √(2/12) = 0.408 ✓. `\QuantRange` = 0.6 µs for four cameras ✓.
- Fig. 2 caption's "6 live-FTM and 14 holdover zeros" are `\ZeroLive` / `\ZeroHold` macros, not
  typed.
- Table 3 is machine-generated (`figures/table_capture.tex`), so its four rows cannot diverge
  from the body text that cites them.

128 of the 207 macros in `numbers.tex` are unused in this revision. That is expected — the
file is the full generated set across revisions, and an unused macro cannot print a wrong
number. No *used* macro is missing or stale.

## 5. Caveats

**All five present, and in the right places.** This is the strongest part of the revision.

| Required caveat | Where | Text |
|---|---|---|
| Wrap fault was a fixed bug | L154, §III | "**Residuals are not alignment.** A clock-domain mix-up and a since-fixed counter-wrap bug each left the fit residuals small while the outputs were off by milliseconds." |
| Cross-camera skew not measured | L31 (abstract), L164 (§IV), L191 (§V) | "Cross-camera skew on the capture build was not measured." / "the two terms come from different builds and are not summed, and cross-camera skew on the capture build was not measured." / "Exposure timing and length and cross-camera skew on the capture build were not measured." |
| Self-consistency, not accuracy | L186 (§IV), L31 (abstract), L188 | "The 3-D output was checked for self-consistency, not accuracy." / "a self-consistency check." / "A distance is unchanged by a common time shift, so this check does not bound synchronization error." |
| Single paired A/B run | L159 (§IV), Table 3 note | "one paired run of two consecutive 90-s tracking recordings (n=1 per path…), and the two paths switched trigger and stamp together" / "Single paired run, 90 s per path." / §V "The capture A/B is one paired run with trigger and stamp switched together." |
| No optical-exposure-alignment claim | L123 (§II-E), L166 | "a slope between t_row/2 and t_row, set by the exposure (**not recorded per run**)" / "the unknown exposure slope leaves up to half of it uncertain in this model" |

Three further things I checked specifically because the brief named them:

- **No MCPWM-vs-GPTimer ranking.** MCPWM appears three times (Table 2 caption as the output
  path, L129 "All run from one firmware image through the same MCPWM output", L135 the
  quantization note) and GPTimer twice (L120 as the HW trigger source, L137 as a *timer
  backend* against `esp_timer` and FreeRTOS — a different comparison entirely). The two are
  never ranked against each other. `make_figures.py:181` enforces this at build time with
  `assert mc[0] < gp[0] and gp[1] < mc[1]` and the comment "neither wins both metrics → not
  ranked in the text". The guard is live and the text respects it.
- **No 3-D accuracy claim.** §IV states "Without an independent reference, the arm and the
  tracker cannot be separated in these numbers." §V states "There is no external 3-D
  reference, the arm's return error limits the absolute check." The conclusion defers it:
  "3-D accuracy against an external reference remain to be measured."
- **No prices.** Zero occurrences of a currency figure, OptiTrack, or any cost claim. "Low-cost"
  appears only as a qualitative descriptor in the title and abstract, with no number attached,
  and §V explicitly lists "power cost and responder capacity are untested."

Table 1's honesty note deserves credit: "Observables differ, so rows are not a ranking", with
per-row footnotes marking the Fine Time Sync entry as "Project claim, not independently
measured" and this work's row as "Cameras idle, earlier firmware, 1-µs output ticks". A
comparison table that refuses to be a leaderboard is the correct call when the observables
genuinely differ.

---

## Blocking issues

**None.**

## Optional polish

1. **Fig. 5, gap to caption (cosmetic, `make_figures.py` ~L447/L457).** The axis-label ink
   ends at y = 279.36 pt and the caption begins at y = 288.24 pt. 8.9 pt is correct and
   non-colliding, but it is the tightest figure-to-caption gap in the paper (Fig. 2's is
   ~18 pt). If a future pass frees vertical room, reducing `rig_dynamic.pdf`'s height from
   105.12 pt by ~2 pt would even it out. **Do not do this now** — the float budget is the
   binding constraint at 4 pages, and the current layout gates clean. Purely a note for a
   later revision.

2. **`figures/numbers.tex` carries 128 unused macros.** Harmless (an unused `\newcommand`
   prints nothing) and arguably useful as a regeneration record. If you want the file to
   document only what ships, `make_figures.py` could emit a second `numbers_used.tex`. Not
   worth a build cycle before submission.

---

## Reviewer notes on method

Commands used, so any finding here is reproducible:

- `pdftoppm -r 110 -png` for page overview, `-r 300` / `-r 600` for every layout claim.
- `pdftotext -bbox` per page, plus an O(n²) word-box intersection scan — **produced 54
  false positives across pages 1–3**; every one was disproved by an ink-column scan.
- PIL per-row ink counts (`px < 128`) over named x-bands for all collision verdicts.
- Raw content-stream `Tf` extraction (zlib-inflate + regex) for true font sizes, rather than
  trusting rendered glyph height.
- `python3 check_float_order.py review/rev13-figrev2.pdf` — the repo's own gate, exit 0.
- `pdffonts` for embedding and Type 3 screening.

Vision inspection was used only to read glyphs after coordinates had been established, and
it was wrong about Fig. 5 twice, in opposite directions, before the pixel scan settled it. The
ink scan is the authority for every layout statement above.

VERDICT: ACCEPT
