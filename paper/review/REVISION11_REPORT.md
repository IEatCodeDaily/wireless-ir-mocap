# Revision 11: response to F. Mukhlish's review (2026-10-15)

Source: WhatsApp notes and the annotated PDF `REVIEW_faqihza_2026-10-15.pdf`. Pre-revision copies: `main.pre-revision11.tex`, `make_figures.pre-revision11.py`.

| # | Comment (translated) | Action |
|---|---|---|
| 1 | The idea of each paragraph is unclear | Every paragraph now opens with its point: Intro P1 (simultaneous views), P2 (why wireless alignment is hard), P3 (FTM gives better stamps), P4 (what is missing + contributions). The results paragraphs open with their finding. |
| 2 | Use fewer `;` and `:` | Semicolons in the body 45 → 0. Colons in prose 18 → 1 (the build list in the data statement). Table and figure notes use `=` instead of `:`. |
| 3 | Comma clauses kept simple, about 3 phrases max | Long multi-clause sentences split into short ones. Comma lists kept only for real enumerations. |
| 4 | A timing figure is needed to show how it works | Fig. 1(b) is new: one capture slot on one node (slot kP → timer/ISR → FREX write → VSYNC frame start t0 → HW latch vs SW stamp → row readout). Durations are taken from the macros FireLo/Hi, HwDelayLo/Hi, LagLo/Hi and RowSpanMs. Positions are schematic and labelled "not to scale". |
| p1 | "I don't like semicolons" | See #2. |
| p1 | Citations go at the end of the sentence | "Testbeds [1] and triggered cameras [2]" became "... use trigger wiring [1], [2]". The other in-sentence citations also moved to the end of their clause or sentence. |
| p1 | Is this sentence unfinished? | The run-on list sentence is split into complete sentences. |
| p1 | This paragraph is unclear, needs splitting | The old Intro P2 is split into P2 (difficulty and prior wireless schemes) and P3 (FTM and prior FTM time transfer). |
| p1 | Contributions should be a separate paragraph that starts with the problem statement | New Intro P4 opens with "What is missing is an external measurement ...", then the contributions. |
| p1 | "disciplines" is an unusual word | Replaced by "drives an ESP32-S3 pulse timer". |
| p1 | Fig. 1 is too far away (page 2) | Fig. 1 is now placed at the start of Section II. It lands at the top of page 2, the closest slot the class allows after Table 1. |
| p1 | The FTM model context is unclear here | The FTM-model subsection now opens with roles and timestamps, then the model, then the fit. |
| p2 | Fig. 1 better at the start of Ch. II | Done (see above). |
| p2 | Is "deadline" a standard term? | Replaced by "local time ℓ*" / "local trigger time". |
| p2 | Split the scheduling/capture paragraph per process | Split into II-C "Scheduling a shared instant", II-D "Triggered capture" and II-E "Row-readout correction". |
| p3 | "Up to here, a timeline/timing depiction is needed" | Fig. 1(b) (see #4). |
| p3 | Mark the coined names (different font or quotes) | The defined terms *hardware path*, *software path*, *delay-removed spread*, *trigger-to-frame-start delay* and *spread* are italicised where they are defined. |
| p4 | Brace on ref [16] (Gundall), handwriting unclear ("cite judul"?) | The title was checked against Crossref ("Benchmarking OpenWiFiSync on ESP32: Towards Cost-Effective Wireless Time Synchronization"): the bib entry matches. The intent of the note is unclear, so ask him. |

**Checks**
- 4 pages; last-page columns at 749.2/746.2 pt.
- 0 unresolved references.
- No new numeric literals and no macros dropped (scripted diff against the pre-revision text).
- The LaTeX zip rebuilds to identical text.
- Caveats kept: cross-camera skew not measured, self-consistency not accuracy, single paired run, frozen model.

**Trims needed to stay within 4 pages**
- Removed "Nearest-edge matching cannot detect integer-second epoch errors."
- Removed "Pulses are serially dependent."
- Removed the per-node I²C-error wording.
- Shortened future work to "trigger and exposure skew".

## Follow-up (same day, after review of rev11)
- **Citations mid-sentence**: 6 remaining cases fixed. The citation is now at the end of the sentence, or the sentence is split. A scripted check found 0 mid-sentence `\cite` in the prose (tables excluded).
- **Timing diagram**: Fig. 1(b) is redrawn as a four-node diagram on one time axis. Each node triggers at its own estimate of slot kP (clock SD), waits the trigger-to-frame-start delay, and the VSYNC edges line up within the measured spread (9 µs, 2.1 µs delay-removed). The rolling readout (rows 0–479, 12.36 ms, t = t0 + y t_row) follows. Node 0 is marked as the reference. Offsets are exaggerated and labelled.
- **Layout guard**: make_figures.py now asserts that Fig. 1 has no text/text overlap, no line or arrow crossing text, and no text straddling a shape edge.

## Follow-up 2: Fig. 1 reworked to match his intent
- **Placement**: Fig. 1 is the first float of Sec. II, top of page 2.
- **Timing diagram**: the reviewer meant the whole system end to end, not one capture slot. Fig. 1 is now:
  - (a) system and test setup;
  - (b) end-to-end flow of one slot: FTM clock model → timer at slot kP → FREX trigger → readout/stamp t0 → threshold/centroids → UDP over Wi-Fi → host group by t0 + y t_row → triangulate/filter;
  - (c) latency of one frame, to scale.
- **Numbers in (c)**: hardware-path A/B run at 35 frames/s (dataset `tracking/ab/latency_ab.stats.json`), all as macros `Ee*`:
  - trigger 1.2 ms before t0;
  - readout 12.36 ms;
  - frame ready 27.9 ms;
  - detect 351 µs;
  - all four cameras at host 32.5 ms median, p95 48.7 ms (excluding the unknown minimum Wi-Fi delay);
  - the next slot (28.6 ms period) fires before the frame is ready, so frames overlap.
- One new sentence in Sec. II cites (b) and (c).
- **Trims to stay within 4 pages**: residual-bug sentence shortened; edge-matching and statistic wording shortened; node hardware sentence shortened; quantisation range sentence and the record-L n removed.
