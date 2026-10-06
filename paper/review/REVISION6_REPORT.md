# Revision 6: measured capture-path improvement (hardware VSYNC stamp + timer-started trigger)

Backup: `review/main.pre-revision6.tex`. Output: `review/main.rev6.pdf`.
Build: `make_figures.py` (all asserts pass), `make_graphical_abstract.py`, then `tectonic -X compile main.tex -o review`. No overfull boxes, no undefined references.

## Changes
- **Abstract** (238 words, no references): the capture-layer sentences now say that the timer-started trigger plus the latched frame-start edge cut the tracking cross-camera spread from median 48 µs (p95 243 µs) on the software path to 9 µs (12 µs), in the same session. They also cover the 40-min hardware-path run: 8 wraps, no step, no late frame. The caveat now reads "Capture timestamps are frame-start (vertical-sync) edges, not optical exposure instants". VSYNC is spelled out.
- **Sec. II-C, Scheduling and FREX-triggered capture**: added two sentences. (1) The FREX write is preloaded into the I²C controller command list and started by a GPTimer alarm interrupt at the slot. (2) The VSYNC edge is latched by an 80-MHz MCPWM capture timer and paired with the system timer. Both are runtime switches on one build. I²C and MCPWM are now defined here, because their previous first uses moved or were removed.
- **Sec. IV, Capture layer**: rewritten.
  - The intro paragraph names both data sets and says the timestamp is a VSYNC edge, a fixed sensor delay after the trigger, and not the exposure instant.
  - **Table 3** was restructured to Tracking (VGA) SW/HW × 40-min (QVGA) SW/HW, with these rows: delay; spread med./p95; delay-removed jitter; full slots; late frames. The footnote gives the logger error counts and the all-slot yields for both runs.
  - The **Software path** paragraph gives jitter of 41 µs (tracking) and 67 µs (40-min). It names the cause: the software stamp lagged the edge by 101–489 µs. The earlier-session 3.3–3.6 ms delay caveat is kept as one sentence.
  - The **Hardware path** paragraph gives spread 9/12 µs, jitter 2.1/4.1 µs (p99 5.4 µs), "within a few microseconds of the live-FTM GPIO error". It says the residual is VSYNC-edge to VSYNC-edge, so it includes sensor start latency. It also gives the trigger counters (20,995–21,011 ok, 11–26 late, no I²C error, no missed edge). It states honestly that the QVGA spread fell less (35/69 µs) for an unidentified reason.
  - The **Long run** paragraph covers both runs. It discloses the node-2 transient FTM gaps (11 of 12 sync-loss reports, sync age up to 6.8 s) and that node 2's delay stayed at 1599–1602 µs per 5-min bin.
  - The **Rolling-shutter** and **Tracking performance** paragraphs keep their numbers, now explicitly attributed to "an earlier 296-s software-path tracking recording (`tracking/stats.json`)". The second wand-recording sentence was compressed, not dropped.
- **Discussion**: the capture-path term is now reduced to single-digit microseconds in tracking by hardware timing on the same commodity chip. The rolling-shutter sweep remains, and only a global-shutter sensor removes it. The "hardware FREX pin driven by the timer" sentence is removed. The limitation now reads "timestamps are VSYNC edges".
- **Conclusion**: hardware-timed triggering and frame-start stamping brought the capture-path spread to within a few µs of the clock error, which leaves the rolling shutter as the dominant term.
- **Data statement**: adds `tracking/ab/`, `wrap-run/` including `wrap-40min-hw`, and build `68cee2605ffadeb1` (capture-path comparison).
- **Graphical abstract**: the capture panel now shows the software path's spread (median 48, p95 243 µs) against the hardware timing's (median 9, p95 12 µs), plus the rolling-shutter row offset (5.0 ms). The note reads "frame-start (VSYNC) edge timestamps, not optical exposure; spread = max−min across 4 cameras per slot, VGA 35 frames/s". It asserts `[48, 243, 9, 12, 4986]` from the files.
- **Not changed**: no 3-D or optical-exposure claims, no MCPWM-vs-GPTimer pulse-backend ranking, no new MAC/counter-wrap limitation text. The existing "counter-wrap bug, since fixed" fault item is unchanged. The ab-base2/ab-hw3 5-min A/B (C) was omitted for space.

## New numbers → source (all emitted as macros in `figures/numbers.tex` and asserted in `make_figures.py`)
| Macro | Value | File / key |
|---|---|---|
| AbDur | 600 | `tracking/ab/tracking-hw.json` `dur` (sw also 600, asserted) |
| AbFps | 35 | `tracking_ab.stats.json` `hw.per_camera_fps` (every camera rounds to 35, asserted for sw+hw) |
| SwDelayLo/Hi | 1815–1837 | `tracking_ab.stats.json` `sw.per_camera_offset_from_slot_us` min/max |
| HwDelayLo/Hi | 1178–1187 | `hw.per_camera_offset_from_slot_us` min/max |
| SwSpMed/Pn/Max | 48/243/556 | `sw.spread_us.{median,p95,max}` (Max not printed) |
| HwSpMed/Pn/Pnn/Max | 9/12/13/75 | `hw.spread_us.{median,p95,p99,max}` (p99, max not printed) |
| SwJitMed/Pn | 41/236 | `sw.jitter_fixed_removed_us.{median,p95}` (40.71 → 41) |
| HwJitMed/Pn/Pnn | 2.1/4.1/5.4 | `hw.jitter_fixed_removed_us.{median,p95,p99}` |
| SwYield/HwYield | 99.9/99.6 % | `sw.full_yield`, `hw.full_yield` |
| LagLo/Hi | 101–489 µs | `tracking-hw.json` `node_stats[*]` "hwstamp … sw_lag_us=a..b" min a / max b |
| LagMeanLo/Hi | 178–211 µs | same lines, `mean=` |
| TrigOkLo/Hi | 20,995–21,011 | `node_stats[*]` "hwtrig … ok=" (asserted within 20,900–21,100) |
| TrigLateLo/Hi | 11–26 | "hwtrig … late=" |
| (asserted 0) | — | hwstamp `misses`, hwtrig `nack`+`timeout` summed over nodes = 0 ("no I²C error, no VSYNC edge missed") |
| WhMin | 40 | `wrap-run/wrap-40min-hw.jsonl.stats.json` `duration_s`/60 (= WrMin, asserted) |
| WhDelayLo/Hi | 1600–1629 | `per_node_median_delay_us` |
| WhSpMed/Pn | 35/69 | `spread_us.{median,p95}` (p99 148, max 342 asserted, not printed) |
| WhJitMed/Pn | 30/68 | `jitter_spread_us.{median,p95}` |
| WhStepLo/Hi | 6.5–15 | `per_node_1min_median_range_us` |
| WhWraps | 8 | `ftm_wraps_crossed` |
| WhLate / WhFrames | 0 / 84,315 | `late_frames`, `frames` |
| WhLost / WhLostTwo / WhChecks | 12 / 11 / 1,335 | `sync_lost_checks`, `sync_lost_by_node["2"]` (dict asserted = {1:0,2:11,3:1}), `sync_checks` |
| WhAgeS | 6.8 s | `max_sync_age_ms`/1000 |
| WhNtwoLo/Hi | 1599–1602 | computed from raw `wrap-40min-hw.jsonl` "f" records: node 2, on-time (<10 ms) delay median per 5-min bin (8 bins, asserted) |
| WhYieldLogged / WhYield / WhErr | 91 / 83 % / 12 | `full_yield_of_logged`, `full_slot_yield`, `logger_errors` |

Claim-direction asserts:
- hw p95 spread < sw median spread.
- HW 40-min jitter < SW 40-min jitter.
- hw median spread − live-FTM max < 10 µs, and hw jitter p95 − live-FTM max < 5 µs ("within a few µs").
- Cross-camera row-time diff > 10× hw p95 spread ("far above the hardware-path spread").
- sw jitter median > 20× live-FTM max ("far above the clock error").

All existing asserts are unchanged and pass. Existing macros (TrkDur, JitMed, WrJitMed, …) are still read from the same files. JitMed and JitOverClk are no longer printed: the old 33 µs tracking jitter came from the earlier session and was superseded by the same-session A/B.

## Page count and balance
- `pdfinfo review/main.rev6.pdf`: **Pages: 4**.
- `\IEEEtriggeratref{3}`. Page-4 `pdftotext -bbox` max yMax: **left (x<300) 675.8 pt, right (x≥300) 699.9 pt**, so the right column is 24 pt (~2 ref lines) longer.
- Sweep results:
  - N=4: left 703.5 / right 672.2 (left 31 pt longer).
  - N=5: 731.3 / 644.4.
  - No trigger: 749.2 / 644.4.
  - N≥18 pushes the paper to 5 pages.
  - N=3 is the closest balance.

## Vision QA (pdftoppm -r 80, final PDF)
- p1: OK. The abstract block, Index Terms and Table 1 are clear of the body. There is no overlap or clipping.
- p2: OK. Fig. 1, Table 2 and the extended Sec. II-C text stay within their columns.
- p3: OK. The new 5-column Table 3 (SW/HW subcolumns with cmidrules) fits the right column. Figs. 2–3 are clean.
- p4: OK. No overlap or margin overrun. Cosmetic only: some loose inter-word spacing in the Data statement, caused by the unbreakable hash strings.
- Graphical abstract: OK, with no clipped or overlapping labels. Values: 48 µs, 243 µs, 9 µs, 12 µs, 5.0 ms.
