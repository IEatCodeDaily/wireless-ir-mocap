# Revision 10: response to REVIEW_journal_r9.md

**Scope.** This revision changes wording and re-analyses existing data only. There are no new experiments, no firmware changes and no node or studio commands.

**Backups** (in `review/`):
- `main.pre-revision10.tex`
- `make_figures.pre-revision10.py`
- `refs.pre-revision10.bib`
- `make_graphical_abstract.pre-revision10.py`

**Output.** `review/main.rev10.pdf`.

**Status.** Nothing was committed or pushed. The dataset repo has two modified files: `paper/make_figures.py` and `paper/make_graphical_abstract.py`.

## New macros (all computed in make_figures.py from dataset files and asserted)

| Macro | Value | Source / assert |
|---|---|---|
| `\LiveFourSdLo`/`Hi` | 0.60 / 0.67 | the four live-FTM records (C1, H1–H3) in `offsets.csv`; asserted |
| `\LiveFourMaxLo`/`Hi` | 1.56 / 1.94 | same |
| `\QuantDiffSd` | 0.41 | `sqrt(2/12)`; asserted `round(...,2)==0.41` (this replaces the old `0.29` assert) |
| `\HoldSD` / `\HoldMax` | 0.70 / 1.94 | campaign holdover, n=357; asserted `abs(hold.sd-live.sd)<0.1` |
| `\LiveMax` | 1.69 | campaign live FTM |
| `\FireLo` / `\FireHi` | 2 / 68 | `fire_us` in `tracking/ab/tracking-hw.json` hwtrig lines |
| `\DynInSeg` | 1{,}858 | `dynamic.json` rows at slope 1.0 inside `seg-speed*.json` segments (the ±0.3 s guard already used) |
| `\DynExcl` | 102 | in-segment slots minus kept slots (filter 20 < v < 600 mm/s, unchanged) |
| `\DynBig` | 3 | kept slots with any \|Δd\| > 5 mm |
| `\DynErrMax` | 187 | max \|Δd\| over kept slots (mm) |
| `\DynNoise` | 0.55 | median of `static_d_sd_mm` (0.86/0.49/0.55) |
| `\DynSkewDetMs` | 1.0 | `DynNoise / vmax(566 mm/s)`; asserted 0.5 < x < 5 ms |

All of these are asserted against the values listed. The rev9 asserts all still pass.

**Removed from make_figures.py:**
- The `DynShear*` macros, the `_fast()` helper, and the monotonic-shear assert (M4c).
- The NTP > 10⁴ assert (M2).
- The whole latency block (M8). Those numbers remain in `tracking/ab/latency_ab.stats.json` and `tracking/latency/`.

**Table 2** labels now read "AP TSF (API)" and "NTP-style (naive)". This is a display mapping (`SHOW`) in the table writer.

Fig. 2 height was reduced from 2.4 to 2.0 in to fit the page budget. The data are unchanged.

## M1: the cross-camera "bound"

| Where | Old | New |
|---|---|---|
| Abstract | "cross-camera skew is bounded by it plus the externally measured clock term, from a different firmware build." | "Clock alignment was measured separately, on earlier firmware with cameras idle … Cross-camera skew on the capture firmware was not measured." |
| §IV | "**Cross-camera budget.** No external skew was measured on the capture build, so skew is bounded only by the sum of two terms from different firmware builds: … plus the capture-delay term …" | "**Clock and capture terms.** Cross-camera skew on the capture build was not measured; the two terms come from different builds and are not summed. Clock term, measured externally with cameras running only in record L (≈50 frames/s; reference node 2): SD 0.89 µs, max 2.75 µs (n=180, provisional). Capture-delay term (hardware path; reference node 0): delay-removed spread 2.1/4.1 µs median/p95." |
| Intro | "…with a timing budget that keeps the externally measured clock term separate from the capture term." | "…reported separately from the clock term." |
| Conclusion | "…remains the dominant term." | "Cross-camera skew on the capture build was not measured, and the residual row-readout uncertainty after host correction (up to 2.5 ms median) exceeds both measured terms." |

The words "bound" and "bounded" no longer appear in the PDF (checked with pdftotext grep).

**Left open:** the reviewer's preferred logic-analyzer capture of `strobe_gpio_fire()` on build 68cee260. It is a new experiment and outside this revision.

## M2: the TSF read path

**§III, inserted text:** "The read path differs: no-sync, holdover and FTM take the MAC clock as the narrowest of eight timer-bracketed reads and reject the sample if the bracket exceeds 10 µs, whereas AP TSF takes one `esp_wifi_get_tsf_time()` call between two timer reads. The AP-TSF row is thus the hotspot beacon clock as exposed by the ESP-IDF API, read latency included (software-side stamps limit WLAN sync [mahmood2014])."

This was verified in the archived `timesync-2026-09-09/firmware/3939b066398cec36/main/strobe_gpio.c`:
- `sample_mac_clock` uses 8 reads, keeps the narrowest bracket, and rejects at `best_span > 10`.
- The `s_source==2` branch makes a single `esp_wifi_get_tsf_time` call.

**Other §III changes:**
- The old sentence "only the time mapping changes" was deleted.
- The ratios are kept, with the caveat: "32× lower SD and 30× lower p95 than AP TSF through this API (… 108× by maximum, over unequal counts …); with different read paths these ratios cannot be attributed to the time source alone."
- "over four orders for NTP-style (55.5 ms)" was deleted. NTP keeps its numbers in Table 2 as "NTP-style (naive)".

**Abstract and conclusion:** the 32×/30×/108× ratios and "32× below beacon timing" are gone.

**Graphical abstract:** the TSF label now reads "AP TSF via ESP-IDF API".

**Left open:** option (a), a span-gated TSF re-run, which would be a new experiment, and the reviewer's request for a bootstrap CI on the ratio (M7). The ratios are now explicitly non-attributable, so an interval would add precision to a number the text no longer leans on.

## M3: live FTM vs holdover

- **Old:** "Holdover was comparable to live FTM over 60 s (1.937 µs)."
- **New:** "Over 60 s, holdover (SD 0.70, max 1.94 µs) and live FTM (SD 0.67, max 1.69 µs) were indistinguishable: the result characterizes the fitted affine model and output path, not live updating."
- **Abstract:** "With the clock model updated live," was removed. Added: "Over 60 s, a live and a frozen clock model performed alike."
- **Conclusion:** "a frozen model did as well."
- The "after ≈8 h … clock-not-ready" fault was cut (see M8).

**Left open:** a ≥10-min holdover record (new experiment).

## M4: robot arm

**(a) Sensitivity, and "self-consistency" instead of "check".**
- **Old:** "**3-D check.** The L-wand that set the scale gave … (*self-consistency*)."
- **New:** "**3-D self-consistency.** … registered to the tracker on 12 poses, 18 held-out stops gave a tracked-minus-reported tool error of 1.5 mm median (max 2.7 mm), a self-registered residual, not accuracy; … A skew Δt moves a marker by v Δt, so with 0.55-mm static distance noise at 570 mm/s this test detects timing errors only above about 1.0 ms: it shows only that timing is not worse than that."

**(b) The 1.2 mm figure.**
- **Old:** "within the open-loop arm's repeatability (1.2 mm)"
- **New:** "the tracker's own measurements of one commanded pose approached from opposite directions differed by 1.2 mm median."

The text no longer says "within". The Dobot ±0.2 mm spec is omitted because no manufacturer page was fetched and cited. The code comment and assert rationale in make_figures.py were also reworded, since the old one said "arm repeatability bound".

**(c) Row-slope conclusion.**
- **Deleted:** "Pairing opposite-direction passes cancels calibration bias; the remaining shear in the fastest sweeps was 0.14/0.12/0.09 mm with no/half/full row correction, consistent with the full slope."
- The `DynShear*` macros, `_fast()` and their assert are gone from make_figures.py.
- `paired.json` is still loaded, because it supplies `DynVmax`.

**(d) Exclusions.** New text: "over 1,756 of 1,858 in-sweep slots: 102 slots at ≤20 or ≥600 mm/s (near-static or label jumps) were excluded, and 3 slots above 5 mm (max 187 mm) from LED mislabelling remain." The counts are computed with the same filters as before and asserted (1858/1756/102/3/187).

**(e) Abstract.**
- **Old:** "On a robot arm, rigid inter-LED distances held to 0.5 mm median in sweeps up to 570 mm/s."
- **New:** "A robot-arm test showed three-dimensional self-consistency of the calibrated rig."

## M5: two factors switched together; stamp lag

**§IV intro, added:** "The two arms switched the trigger and the stamp together, so their effects are not separated." (`tracking/tracking_ab.py` line 34 sends `cam hwstamp {on}` and `cam hwtrig {on}` together.)

**Software path.**
- **Old:** "…far above the clock term. The hardware stamp exposes the cause: the software stamp lagged…"
- **New:** "With each camera's run median delay removed (in-sample), the software path left a median delay-removed spread of 41 µs. It is dominated by the software stamp's variable lag behind the VSYNC edge, 101–489 µs (node means 178–211 µs), seen by the hardware stamp."

**Hardware path.**
- **Old:** "With the latched VSYNC stamp and the timer-started trigger, the spread fell to …"
- **New:** "A frame-start (VSYNC) stamp latched in hardware, with the timer-started trigger, measured a trigger-to-frame-start delay consistent to about 2 µs in each node's own clock estimate: the spread was median/p95 9/12 µs, …"

**Abstract** now says: "each node's trigger-to-frame-start delay was consistent to 2.1 µs (median cross-camera spread with each camera's median delay removed, in each node's own clock estimate; one 600-s run), against 41 µs with software triggering and stamping, dominated by the software stamp's variable lag."

**Limitations** add: "the capture A/B is one paired run with trigger and stamp switched together."

**Left open:**
- The hwstamp-only factorial arm (new experiment).
- The QVGA wrap-run A/B as replication. It is AP-TSF-timed and has the same two-factor confound; there was no space for it.

## M6: shutter model and title

**Title.**
- **Old:** "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Tracking: From Node Clocks to Rolling-Shutter Capture"
- **New:** "Wi-Fi FTM Clock Alignment for Low-Cost Wireless Infrared Camera Nodes: Clock and Capture-Timing Characterization" (15 words)

**Index terms:** "rolling shutter" was replaced by "capture timing".

**Abstract.**
- **Old:** "…shifts marker times by 2.5–5.0 ms (median), the dominant term."
- **New:** "Sequential row readout after the sensor's global reset adds a deterministic marker-time offset that the host corrects; the residual uncertainty is up to 2.5 ms (median)."

**§IV paragraph renamed** from "Row-readout magnitude" to "Row-readout offset". It now reads: "…the per-marker row offset at the full slope had a median of 5.0 ms … 468 µs median. This offset is deterministic and corrected by the host; the residual is the slope ambiguity, up to half of it (2.5 ms per marker, 234 µs across cameras, median), still over ten times the hardware-path spread p95."

**§II-C** adds "…so up to half of the row offset remains uncertain after correction."

**Exposure length.** I checked the firmware and **did not** use the brief's "auto-exposure tuning" wording, because the firmware does not do that.
- `frex_sync_tuned_exposure_lines()` (identical at capture-path commit aa63951 and HEAD) reads the node's stored tuning profile (`camera_get_tuning`, persisted in NVS).
- If that setting is automatic (-1), it returns the 400-line cap. Otherwise it returns `min(setting, 400)`.
- No AEC loop runs under FREX. The per-node setting was not logged in the run JSON.

**Old:** "depending on exposure, whose length was not logged"
**New:** "the FREX exposure is taken at runtime from each node's stored exposure setting and was not recorded per run."

No value was invented. A ceiling of 400 lines exists in code, but it is not stated, because the applied value per node is unknown.

**Graphical abstract:** the "full slope" row was removed. Panel 2 now shows "row-readout residual after host correction, med. (up to)" at 2.5 ms.

## M7: consistent ranges, quantization, 9/15

**Max range** now reads 1.56–1.94 µs (with SD 0.60–0.67 µs) everywhere:

| Place | Old | New |
|---|---|---|
| Table 1 "This work" | "max, 1.7–1.9 µs" | "SD 0.60–0.67 µs, max 1.56–1.94 µs" (also satisfies minor 7) |
| Abstract | "SD 0.67 µs and a largest value of 1.7 µs (one 60-s record; 1.6–1.9 µs over four)" | "standard deviation of 0.60–0.67 µs and a maximum of 1.56–1.94 µs over four 60-s records" |
| Conclusion | "SD of 0.67 µs (largest observed below 2 µs)" | "SD of 0.60–0.67 µs (maximum 1.56–1.94 µs) in 60-s records with cameras idle" |
| §III Repeatability | already 0.60–0.67 / 1.56–1.94 | unchanged; now macros |
| Discussion | "1.7–1.9 µs" | sentence removed (see M8) |

**Quantization.**
- **Old:** "the 1-µs MCPWM tick contributes 0.29 µs SD under a uniform-phase model,"
- **New:** "follower and reference outputs both snap to the 1-µs MCPWM tick, and the difference of two independent 1-µs quantizers has SD √(2/12)=0.41 µs under a uniform-phase model, a leading term set by the output timer;" (`\QuantDiffSd`, asserted)

**9/15.** Moved to §III Method: "nine of fifteen planned 60-s comparison records completed (analyzer time-outs), and source order was only partially counterbalanced." Source: `timesync_report.md` §4.2. It was removed from the Discussion.

**Left open:** a block-bootstrap interval on the SD ratio. The ratio is no longer a headline (see M2).

## M8: scope and space

**Cut:**
- The Latency paragraph in the Discussion. The data stay in the dataset, and `tracking/latency/` is named in the Data statement.
- The 40-min AP-TSF run sentence (minor 3).
- The record-L sentence in Repeatability. Record L now appears only in "Clock and capture terms".

**"Faults invisible to fit residuals"** is now one sentence: "A MAC-domain model applied to OS-timer stamps (fixed 3.6–7.5-ms biases) and a counter-wrap bug, since fixed (≈50–475-ms jumps), both kept FTM residuals small while outputs were wrong: fit residuals indicate health, not alignment." The 8-h clock-not-ready fault was dropped.

**Timer backends** is kept but tightened. All the same numbers and macros remain, and the sentence "The clock model was identical, so…" was trimmed.

**Discussion** was renamed **Limitations** and reduced to the list of limitations.

**Abstract** was rewritten:
- It leads with the sensing outcome (the capture-timing result in the tracker), then gives the clock layer, the not-measured statement, the row residual and the arm.
- It is 205 words, has no references, and defines FTM and "standard deviation".
- "general-purpose input/output" was replaced by "output pulse", so GPIO is not used undefined.
- The rebuttal phrases "blind to clock error" and "bounded by" are gone.

**Other trims for the page budget:** the intro first sentence, the node description, the §II-C hardware/software path description, the Fig. 1 and Fig. 2 captions, and the Data statement (build SHA prefixes shortened to 8 hex characters).

## Minors

| # | Old → New |
|---|---|
| 1 | "arms a hardware timer, so that no software latency sits between deadline and output." → "arms a hardware timer: a GPIO pulse is a timer compare output, and a capture trigger is started by the timer's alarm interrupt, so only interrupt latency (2–68 µs observed) sits between deadline and trigger start." (`\FireLo`/`\FireHi`) |
| 2 | "Of 20,995–21,011 timer-started writes per node, 11–26 were late (no I²C error)." → "Per node, 20,995–21,011 timer-started writes landed (no I²C error) and 11–26 were skipped because the timer could not be armed in time; a skipped slot has no frame from that camera and is not full." This matches `hw_trigger_owned`: `late++; return false`, and `live_track.c` then does `continue` without a frame. |
| 3 | 40-min run sentence deleted (see M8). |
| 4 | Table 3 note: "delay-removed spread: after subtracting each camera's median delay from the same run (in-sample)". §IV: "With each camera's run median delay removed (in-sample)". |
| 7 | Table 1 "This work" now gives SD as well as max (see M7). |
| 9 | "In the tracking session, the L-wand that set the scale read 150.10/200.34/249.44 mm for its 150/200/250-mm legs. The robot-arm test used a separate rig, calibration and calibrator (Fig. 3a)." The arm calibrator geometry (149.5/196.5/246.9) is not quoted, so the text no longer implies the L-wand check was done on the arm rig. |
| 10 | "Reference node" is defined in Fig. 1 ("Responder (reference node)") and used in §IV, the abstract and Table 1. "Delay-removed spread" is used uniformly; the abstract spells it out once. "Frame-start (VSYNC) stamp" is used in §IV, and the abstract says "frame-start stamp". |
| 12 | refs.bib `fts` note: "main branch at commit 5d6ea2b (2026-01-04), accessed 2026-10-06". From `git ls-remote https://github.com/abbbe/fts`: HEAD = refs/heads/main = 5d6ea2bfcd51…. The GitHub API shows it is the latest main commit as of 2026-10-06. The repo has no tags. |
| 14 | §IV: "FTM-timed, node 0 as responder and reference node". The Fig. 1 caption says "node 0 in the capture-layer runs". |

**Not addressed:**

| # | Reason |
|---|---|
| 5 | Fig. 2 zeros are disclosed in the caption, not replotted. A symlog axis would need a layout change and new review. |
| 6 | Record L is not re-analysed. It is still labelled provisional and no longer carries any bound. |
| 8 | Archiving the 68cee260 sources is a dataset-content change, outside this wording revision. |
| 10 | The quantization share of the delay-removed range (E[range] ≈ 0.6 µs) was not added: no space, and it would need its own derivation and assert. |
| 11 | Resolved by cutting the latency paragraph. |
| 13 | "channel skew was not calibrated" is kept. No vendor figure was fetched, so no number is claimed. |

## References

Two references were added. Both were checked against `api.crossref.org/works/<doi>`, and title, authors and venue match:
- **mahmood2014:** A. Mahmood, R. Exel, T. Sauter, "Impact of hard- and software timestamping on clock synchronization performance over IEEE 802.11," WFCS 2014, pp. 1–8, doi:10.1109/WFCS.2014.6837584. It supports the M2 read-path sentence.
- **akhmetyanov2021:** A. Akhmetyanov, A. Kornilova, M. Faizullin, D. Pozo, G. Ferrer, "Sub-millisecond video synchronization of multiple Android smartphones," IEEE Sensors 2021, pp. 1–4, doi:10.1109/SENSORS47087.2021.9639782. It is cited beside [ansari2019] in the intro phone-camera sentence.

The BibTeX was fetched with `/transform/application/x-bibtex` and normalized to refs.bib style: double-braced titles, `--` pages, DOI in the note, no url.

## Hard-rule checks

- No measured number was changed. Every new number is a macro computed and asserted in make_figures.py, and all earlier asserts still pass.
- None of the following is claimed: optical exposure alignment, 3-D accuracy, an MCPWM-vs-GPTimer ranking, or any price.
- The MAC/counter wrap is mentioned only as "a counter-wrap bug, since fixed". The §II-B epoch-extension text is unchanged.
- The graphical abstract was updated. The TSF label is now "via ESP-IDF API". The full-slope row was dropped in favour of the residual. The caption now says "trigger + stamp switched together" and "separate build". A vision check found no overlapping or clipped labels.
- `\IEEEtriggeratref` stays disabled. The natural flow already balances the last page (see below).

## Build and verification

- `pdfinfo review/main.pdf`: **Pages: 4**.
- `pdftotext | grep -c '??'`: **0**.
- `pdffonts | grep -ci 'type 3'`: **0**.
- Last-page columns, measured with `pdftotext -f 4 -l 4 -bbox` (max yMax): **left 749.24 pt, right 746.19 pt** (3 pt apart).
- **Abstract word count:** 205 (`pdftotext`, from "Abstract" up to "Index Terms").
- **Clean-clone reproduction:**
  - Method: `rsync` the dataset (without .git) to `$TMPDIR/r10/ds`, then run `paper/make_figures.py` there.
  - Result: `numbers.tex`, `table_records.tex` and `table_capture.tex` are **byte-identical** (`cmp`) to the paper repo's `figures/`.
  - `cmp` also confirms that the dataset's `paper/make_figures.py` is identical to the paper repo copy.
  - `make_graphical_abstract.py` was synced too.
- A remaining build warning (Underfull vbox/hbox) is cosmetic. There is no overfull hbox.
