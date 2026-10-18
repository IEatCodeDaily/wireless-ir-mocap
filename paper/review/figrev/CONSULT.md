# Figure / layout consult — rev12-final-v3 → current build

Gate: `cd paper && sh build_check.sh` → `ALL GATES PASS` (pages=4, no overfull boxes, float order OK).
`make_figures.py` run with `env -u PYTHONPATH ~/.local/paperenv/.venv/bin/python make_figures.py`; the
`layout_clashes` asserts on Fig. 1 and the flow figure both pass. No number, macro, dataset or body
prose was touched — only the two figure blocks, their figsize, one caption, and one preamble length.

## Renders

| What | Before | After |
|---|---|---|
| Full PDF pages (110 dpi) | `before-1..4.png` | `after-1..4.png` (+ `after.pdf`) |
| Page crops used for review | `b1_right.jpg`, `b1_lowright.jpg` | `a1_L/R.jpg` … `a4_L/R.jpg` |
| Fig. 1 artwork (300 dpi) | `before_system-1.png`, `before_system.jpg` | `after_system-1.png`, `after_system.jpg` |
| Flow figure artwork (300 dpi) | `before_flow-1.png`, `before_flow.jpg` | `after_flow-1.png`, `after_flow.jpg` |

## Flow figure (`fig:flow`, `figures/flow.pdf`)

Rebuilt from a snake into two stacked, dashed, *labelled* enclosures — the problem was that the group
labels were free-floating text with nothing to scope them.

- **Enclosures instead of floating labels.** "camera node (×4), every slot" (green) and "host" (grey)
  are now the corner labels of dashed rectangles that actually contain their boxes, so the reader
  never has to guess what "host" applies to.
- **Left-to-right only.** The host row now starts at the same left edge as the node row and reads
  left→right like the top row. The right-to-left bottom row and the dead space at bottom-left are gone.
- **Uniform box geometry.** One `W, G, H` for both rows (was 1.72-wide top vs 2.4-wide bottom), so the
  two chains share a column grid and the rows look like the same diagram.
- **Link redrawn.** Node→host is one routed polyline from the centre of the last node box, along the
  gap between the enclosures, into the *centre* of the first host box — no more off-centre down arrow.
  "UDP over Wi-Fi" now labels that link (it was a box before, which implied the network was a
  processing stage and cost a slot in the chain).
- **There is an output.** An arrow leaves "triangulate, filter 3-D" to the label "3-D track"; the old
  diagram just stopped.
- **Host enclosure is sized to its content** (two boxes wide), so the "3-D track" output sits outside
  it where it belongs rather than in a stretch of empty dashed box.
- Text stays at 6.5 pt in a 3.5-in-wide figure → ≈7.3 pt printed in a 3.5-in column (figure is drawn
  at column width, scale 1), above the 7 pt floor. Same serif family as the body (STIXGeneral).
- Caption extended to "End-to-end flow of one slot, node to host." — one line, still fits the 4-page gate.

## Fig. 1 (`fig:system`, `figures/system.pdf`)

Kept the structure (host / Wi-Fi / four nodes / logic analyzer), fixed the geometry:

- **Host box centred** on the column (`(10-HOSTW)/2`, was hard-coded at x=2.6 → visibly off-centre).
- **Host arrow at x=5**, i.e. the centre of both the host box and the figure, instead of x=8.3.
- **Wi-Fi dashed line spans the full drawing width** (0.15–9.85, was 0.5–9.5 with arbitrary ends that
  matched neither the node row nor the box edges).
- **Wi-Fi label moved above the line**, no longer cramped between the line and the host box.
- **"GPIO41" named once**, in the analyzer box ("logic analyzer, 16 MS/s (GPIO41 of each node)"),
  instead of four repeats cluttering the node→analyzer arrows. II.A/III still read correctly since the
  body text names GPIO pin 41 explicitly.
- **Even vertical rhythm**: analyzer and host boxes are both 0.95 tall, the node row sits at y=2.1 with
  equal gaps to the arrows below and the Wi-Fi line above.
- **One font size** for all box text (7.5 pt) and 7 pt for the Wi-Fi annotation; the 6.5 pt GPIO labels
  are gone.
- Placement unchanged: `[!h]` directly after `\section{System}`, so it lands on page 1 col 2 right under
  "II. SYSTEM" and before II.A's `Fig.~\ref{fig:system}` mention (check_float_order confirms:
  fig 1 shown p1 col1, first mention p2).

## Page level

- `\abovecaptionskip` 2 pt → **3 pt**. At 2 pt the caption line was optically touching the frame of
  Fig. 1 and the timeline figure. 3 pt still keeps caption-to-figure much tighter than
  caption-to-following-text (`\textfloatsep` 8 pt), which is the grouping cue you want, and it costs
  nothing against the page gate.
- `\textfloatsep` 8 pt / `\floatsep` 6 pt / `\intextsep` 6 pt **left as set**. Reviewed pages 2–4 at
  110 dpi: Table 2, Fig. 2 (sources), Table 3, Fig. 4 (timeline) and Fig. 5 (robot arm) all keep clear
  caption/text separation, nothing jams. Tighter than the class default but not cramped.
- Figure heights were trimmed (Fig. 1 1.0→0.98 in, flow 0.95→0.98 in) to absorb the taller flow figure;
  the first version of the new layout at 1.15/1.30 in pushed the paper to 5 pages.
- No float was moved. Float order is still clean for all 5 figures and 3 tables.

## Recommended, not done (outside the edit scope you set)

1. **Colour in the flow figure.** The green node fill and green enclosure carry meaning that is lost in
   greyscale print. A hatch or a left rule on the node boxes would survive B/W; it touches only the flow
   block, so it is a safe follow-up if the venue prints mono.
2. **Fig. 2 (`source_comparison`) tick labels are 6 pt-ish** in places. Out of scope here (other figure
   code), but they are the smallest type in the paper and worth a pass.
3. **Flow caption could name the correction term** ("grouped at $t_0+y\,t_\mathrm{row}$") to pre-empt a
   reviewer asking what the host box means. It did not fit in the 4-page budget as a second caption
   line; it would fit if ~1 line is freed elsewhere in §II.
4. **`\belowcaptionskip`** is untouched at class default. If you ever need another line, dropping it to
   0 pt is the cheapest remaining spacing saving and is visually invisible for bottom-placed captions.

STATUS: DONE
