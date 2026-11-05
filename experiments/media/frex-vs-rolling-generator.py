#!/usr/bin/env python3
"""Time-graph v4: step-by-step exposure vs readout, rolling vs FREX.

Datasheet-validated (OV5640 v2.03):
  SS2.2    rolling: rows precharged & sampled IN SERIES; exposure is the
           per-row precharge->sample interval.
  SS4.10.2 FREX: "whole frame pixels start integration at the same time ...
           after the user-defined exposure time the shutter closes, preventing
           further integration, and the image begins to read out."
  Units:   t_row = HTS/PCLK = 2060/80MHz = 25.75us; exposure 78 rows = 2.008ms;
           frame = VTS*t_row = 984*25.75 = 25.34ms (measured 25.30-25.57).
Design: 9 representative rows drawn THICK; every row carries its own exposure
segment AND its own readout segment, with per-row open/read timestamps.
"""
OUT = "/mnt/e/Projects/wireless-ir-mocap/experiments/media/frex-vs-rolling.svg"

T_MAX = 25340.0
X0, X1 = 260, 1140
SX = (X1 - X0) / T_MAX
def tx(t): return X0 + t * SX

EXPOSURE = 2008.0          # 78 rows x 25.75us
ROW_PERIOD = 25.75
SWEEP = 479 * ROW_PERIOD   # 12334 us, row 0 -> row 479
READOUT_W = 12             # drawn per-row data-out width (real ~30us, not to scale)
FREX_OPEN, FREX_CLOSE = 5000.0, 5000.0 + EXPOSURE   # 5000 .. 7008 us

ROWS = [0, 60, 120, 180, 240, 300, 360, 420, 479]
ROW_H, GAP = 22, 4

W, H = 1200, 894
A_Y0 = 110                                  # rolling: 9*26-4 = 230 tall -> ends 340
B_Y0 = 495                                  # frex block 198 tall -> ends 693
BLUE, DARK, GRAY, GREEN = "#7aa6c2", "#23364e", "#dcdcdc", "#5aa46f"
GREEN_D = "#0a7a3a"

def fmt_ms(t): return f"{t/1000:.2f}"

p = []
p.append(f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" '
         f'viewBox="0 0 {W} {H}" font-family="DejaVu Sans, sans-serif">')
p.append(f'<rect width="{W}" height="{H}" fill="white"/>')

def axis(y):
    p.append(f'<line x1="{X0}" y1="{y}" x2="{X1}" y2="{y}" stroke="#333" stroke-width="1.5"/>')
    for ms in range(0, 26, 5):
        x = tx(ms * 1000)
        p.append(f'<line x1="{x:.0f}" y1="{y}" x2="{x:.0f}" y2="{y+6}" stroke="#333"/>')
        p.append(f'<text x="{x:.0f}" y="{y+22}" font-size="13" text-anchor="middle">{ms}</text>')
    p.append(f'<text x="{(X0+X1)/2}" y="{y+42}" font-size="13" text-anchor="middle">'
             f'time within one frame period (ms)</text>')

def legend(y):
    items = [(BLUE, "exposure (precharge\u2192sample)", 20),
             (DARK, "data-out (row read off-chip)", 290),
             (GRAY, "FREX readout sweep window", 560)]
    for color, lab, x in items:
        stroke = ' stroke="#999" stroke-width="0.5"' if color == GRAY else ''
        p.append(f'<rect x="{x}" y="{y}" width="18" height="12" fill="{color}"{stroke}/>')
        p.append(f'<text x="{x+24}" y="{y+11}" font-size="13">{lab}</text>')
    p.append(f'<text x="838" y="{y+11}" font-size="12" fill="#444">data-out not to '
             f'scale (real \u224830 \u00b5s)</text>')

# ================= PANEL A: ROLLING =========================
p.append(f'<text x="20" y="52" font-size="19" font-weight="bold">ROLLING SHUTTER '
         f'(current default) \u2014 one sweep, step by step: expose a row, read it '
         f'out, next row</text>')
legend(70)
for k, i in enumerate(ROWS):
    y = A_Y0 + k * (ROW_H + GAP)
    s = i * ROW_PERIOD
    p.append(f'<rect x="{tx(s):.1f}" y="{y}" width="{EXPOSURE*SX:.1f}" '
             f'height="{ROW_H}" fill="{BLUE}"/>')
    p.append(f'<rect x="{tx(s+EXPOSURE):.1f}" y="{y}" width="{READOUT_W}" '
             f'height="{ROW_H}" fill="{DARK}"/>')
    p.append(f'<text x="{X0-10}" y="{y+16}" font-size="13" text-anchor="end" '
             f'fill="#333">row {i}</text>')
    p.append(f'<text x="1186" y="{y+16}" font-size="12" fill="#555" text-anchor="end">'
             f'opens {fmt_ms(s)} ms</text>')
p.append(f'<text x="{X0}" y="352" font-size="13" fill="#333">'
         f'each step exposes for 2.0 ms, streams out, then the next row starts '
         f'\u2014 25.75 \u00b5s later.</text>')
p.append(f'<text x="{X0}" y="370" font-size="13" fill="#333">'
         f'Row 479\u2019s exposure instant lags row 0\u2019s by {SWEEP/1000:.1f} ms.</text>')
axis(384)

# ================= PANEL B: FREX =============================
p.append(f'<text x="20" y="470" font-size="19" font-weight="bold">FREX GLOBAL RESET '
         f'\u2014 starts align; ends follow the sampling staircase</text>')
# gray readout sweep window behind bars (readout starts AT close)
rx0 = tx(FREX_CLOSE)
rx1 = tx(FREX_CLOSE + SWEEP + 345.0)   # +345us: drawn tick width at this scale
p.append(f'<rect x="{rx0:.0f}" y="{B_Y0}" width="{rx1-rx0:.0f}" height="198" '
         f'fill="{GRAY}" stroke="#999" stroke-width="0.5"/>')
p.append(f'<text x="{(rx0+rx1)/2:.0f}" y="{B_Y0-10}" font-size="13" fill="#555" '
         f'text-anchor="middle">sampling staircase \u2014 each row\u2019s integration '
         f'ENDS when readout reaches it</text>')
for k, i in enumerate(ROWS):
    y = B_Y0 + k * ROW_H
    r = FREX_CLOSE + i * ROW_PERIOD   # row i sampled when readout reaches it
    p.append(f'<rect x="{tx(FREX_OPEN):.1f}" y="{y}" width="{(r-FREX_OPEN)*SX:.1f}" '
             f'height="{ROW_H}" fill="{GREEN}"/>')
    p.append(f'<rect x="{tx(r):.1f}" y="{y}" width="{READOUT_W}" '
             f'height="{ROW_H}" fill="{DARK}"/>')
    p.append(f'<text x="{X0-10}" y="{y+16}" font-size="13" text-anchor="end" '
             f'fill="#333">row {i}</text>')
    p.append(f'<text x="1186" y="{y+16}" font-size="12" fill="#555" text-anchor="end">'
             f'samples {fmt_ms(r)} ms</text>')
for t, lab, anchor, dx in ((FREX_OPEN, "global reset: all rows start", "end", -6),
                           (FREX_CLOSE, "row 0 sampled \u2014 readout begins", "start", 6)):
    x = tx(t)
    p.append(f'<line x1="{x:.0f}" y1="{B_Y0-6}" x2="{x:.0f}" y2="{B_Y0+198+8}" '
             f'stroke="{GREEN_D}" stroke-width="2.5"/>')
    p.append(f'<text x="{x+dx:.0f}" y="{B_Y0+222}" font-size="13" fill="{GREEN_D}" '
             f'text-anchor="{anchor}">{lab}</text>')
p.append(f'<text x="{X0}" y="{B_Y0+238}" font-size="13" fill="{GREEN_D}">'
         f'no global close: row 479 integrates {SWEEP/1000:.1f} ms longer than row 0 '
         f'\u2014 brightness ramps down the frame</text>')
p.append(f'<text x="{X0}" y="{B_Y0+256}" font-size="13" fill="{GREEN_D}">'
         f'under continuous light. Marker instant still staggers ~\u00bd row period '
         f'per row.</text>')
axis(B_Y0 + 275)   # 770

# ---- datasheet citation footnote ----
p.append(f'<text x="20" y="842" font-size="12" fill="#444">OV5640 v2.03 \u00a72.2 '
         f'(sequential precharge/sample) + RPi/OpenMV engineering analyses: FREX is '
         f'a GLOBAL RESET only \u2014 no in-pixel storage node exists,</text>')
p.append(f'<text x="20" y="860" font-size="12" fill="#444">so each row keeps '
         f'integrating until readout samples it. The datasheet\u2019s \u201cshutter '
         f'closes\u201d (\u00a74.10.2) = the row\u2019s own sampling instant.</text>')
p.append(f'<text x="20" y="878" font-size="12" fill="#444">Exposure = rows \u00d7 '
         f'25.75 \u00b5s (HTS/PCLK); a common end requires an external shutter or '
         f'synchronized illumination.</text>')
p.append('</svg>')

with open(OUT, "w") as f:
    f.write("\n".join(p))
print("wrote", OUT, f"| rows shown={len(ROWS)} | exp_us={EXPOSURE} | sweep_us={SWEEP:.0f}")
