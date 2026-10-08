# Citation-integrity review, rev 9 (IEEE Sensors Letters draft)

**Scope.** `paper/main.tex` (163 lines), `paper/refs.bib` (27 entries) and `paper/main.pdf` (4 pages, built). Reviewed on 2026-10-09. I did not open the earlier `paper/review/*.md` files and made no edits to the paper or the bib.
**Sources used.** CrossRef `api.crossref.org/works/<doi>` (all 27 DOIs returned HTTP 200), OpenAlex abstracts (`api.openalex.org/works/https://doi.org/<doi>`), Semantic Scholar `graph/v1/paper/DOI:<doi>`, and the open full texts I could fetch:
- arXiv 2511.14457 (Gundall), arXiv 2401.16517 (Barral), arXiv 2111.03552v3 (Faizullin)
- Rutgers PDF (Ibrahim), the VISAPP camera-ready (Šmíd)
- rfc-editor.org RFC 5905 text
- GitHub API, README and `docs/fts-presa-20251203.pdf` (fts)
- PubMed 27230474 (Eichelberger abstract), the PolyU record (FTM survey abstract), the IEEE 802.1 webinar slides (802.1AS)

Raw downloads are in `~/.hermes/cache/scratch/citer9/`, which is pruned after 24 h.

Verdict scale: SUPPORTED / PARTIALLY / NOT SUPPORTED / CANNOT VERIFY.

## Summary table

| # (PDF) | bib key | exists | metadata OK | claims checked | worst verdict |
|---|---|---|---|---|---|
| 1 | deng2020 | Y | Y | 1 | CANNOT VERIFY ("wired links") |
| 2 | castillo2023 | Y | Y (CrossRef has "Negre"; the bib's "Nègre" matches OpenAlex) | 1 | SUPPORTED |
| 3 | siaw2023 | Y | Y | 1 | PARTIALLY (camera–IMU, not camera streams) |
| 4 | li2025 | Y | Y | 1 | SUPPORTED |
| 5 | aakanksha2025 | Y | Y (CrossRef splits the name wrongly; the bib is right) | 1 | SUPPORTED |
| 6 | maswoswere2026 | Y | Y | 1 | SUPPORTED |
| 7 | ansari2019 | Y | Y | 1 | SUPPORTED |
| 8 | faizullin2022 | Y | Y | 1 | PARTIALLY ("wireless software sync": the system is hardware-triggered) |
| 9 | rfc5905 | Y (rfc-editor 302→200; DOI 200) | Y | 2 | PARTIALLY ("absorbs queueing delay … above the Wi-Fi stack" is inference) |
| 10 | mahmood2017 | Y | Y | 1 | CANNOT VERIFY ("TSF … coarse") |
| 11 | mahmood2017survey | Y | Y | 1 | CANNOT VERIFY ("TSF … coarse") |
| 12 | ptpwlan2009 | Y | Y | 1 | PARTIALLY |
| 13 | elson2002 | Y | Y | 1 | SUPPORTED |
| 14 | gundall2025 | Y | Y | 3 (text + Table 1 row) | **PARTIALLY** (±30 µs is the *estimated*-offset range; GPIO-observed max is ±25 µs) |
| 15 | ieee80211 | Y | Y? (year 2021 not in CrossRef) | 1 | SUPPORTED (via [16],[18]) |
| 16 | ibrahim2018 | Y | Y | 1 | CANNOT VERIFY ("MAC layer near radio event") |
| 17 | ftmsurvey2025 | Y | Y | 1 | CANNOT VERIFY (full text paywalled) |
| 18 | barral2022 | Y | **N**: 2nd author surname | 2 | SUPPORTED |
| 19 | ieee8021as | Y | Y (standard is now superseded) | 1 | SUPPORTED via secondary source; standard text not accessed |
| 20 | mohan2022 | Y | Y | 2 (text + Table 1) | SUPPORTED |
| 21 | ftmfreq2026 | Y | Y | 1 | SUPPORTED |
| 22 | song2025 | Y | Y | 2 (text + Table 1) | PARTIALLY ("<1 µs" vs source "within 1 µs") |
| 23 | fts | Y (github 200) | Y | 5 (text ×3, Table 1, footnote) | SUPPORTED |
| 24 | rollingsync2017 | Y | Y | 1 | SUPPORTED |
| 25 | eichelberger2016 | Y | Y | 1 | CANNOT VERIFY ("rigid-bar") |

**Structural checks** (all pass except the uncited entries):
- Every `\cite` key resolves.
- 3 bib entries are never cited.
- No duplicate keys or DOIs.
- The PDF prints 24 DOIs; they match refs.bib exactly, plus the fts URL.
- Numbering follows order of first citation.

## Structural checks (evidence)

- **Cites → bib.** `grep -o '\\cite[a-z]*{[^}]*}' main.tex` found 25 distinct keys, and every key is present in refs.bib.
- **Uncited bib entries:** `mahmood2014` (10.1109/ISPCS.2014.6948529), `aurand2017` (10.1016/j.jbiomech.2017.05.006), `zhang2000` (10.1109/34.888718). IEEEtran drops them, so the PDF is unaffected. The comment `% Kept for possible use; currently uncited.` sits above `zhang2000`, but the cited entries `ieee8021as`, `mahmood2017survey`, `ansari2019` and `faizullin2022` follow it. The comment is therefore misleading.
- **Duplicates:** `Counter(dois)` shows no repeated DOI. No repeated keys either.
- **PDF DOIs vs bib** (Python set diff of `pdftotext main.pdf` against refs.bib): `in pdf not bib = set()`; `bib not pdf = {zhang2000, aurand2017, mahmood2014}`. These are exactly the uncited three.
- **Rendered order:** [1] deng … [25] eichelberger, which is the order of first `\cite` in the source (Table 1 floats after the intro text that first cites [14], [20], [22], [23]). Page count is 4.

---

## Per-reference evidence

### [1] deng2020 (10.1109/TIM.2019.2928615)
- **Metadata.** CrossRef: "Indoor Multi-Camera-Based Testbed for 3-D Tracking and Control of UAVs", IEEE TIM 69(6) 3139-3156, issued 2020-06. Authors: Deng, Fu, Quan, Yang, Cai (Kai-Yuan). All fields match the bib.
- **Claim** (l.36): "Commercial systems and testbeds \cite{deng2020} use wired links or a trigger line". Verdict: **CANNOT VERIFY.** The abstract (OpenAlex) mentions "smart cameras with field-programmable gate array (FPGA) modules … frame rate of 100 Hz" but says nothing about wired links or synchronization. The full text is paywalled: there is no OA PDF (S2 `openAccessPdf.url=""`) and ResearchGate returned 403.

### [2] castillo2023 (10.1109/LSENS.2023.3300823)
- **Metadata.** CrossRef: IEEE Sens. Lett. 7(8) 1-4, 2023-08, nine authors in the bib's order. CrossRef spells "Amaury Negre"; OpenAlex spells "Nègre". The bib's `N{\`e}gre` is the author's real spelling, so OK.
- **Claim** (l.36): "… or a trigger line \cite{castillo2023}". Verdict: **SUPPORTED.** Abstract: "A trigger conditioning circuit permits synchronization of the LEDs light and an Intel RealSense d455 camera" (title: "External-Triggered Camera").

### [3] siaw2023 (10.1109/LSENS.2023.3239360)
- **Metadata.** Matches (7(2) 1-4, 2023).
- **Claim** (l.36): "low-cost alternatives align streams after the fact \cite{siaw2023}". Verdict: **PARTIALLY.** Abstract: "uses a smartphone camera … The method to synchronize inertial measurement units and camera data is also described … as the starting time and sampling rate of the two systems are most likely different." The source aligns one camera with an IMU, not several camera streams. In a sentence about multi-camera mocap, "align streams" reads as camera-to-camera.

### [4] li2025 (10.1109/LSENS.2025.3590157)
- **Metadata.** Matches (9(9) 1-4, 2025).
- **Claim** (l.36): "by motion or epipolar geometry \cite{li2025,aakanksha2025}". Verdict: **SUPPORTED.** Abstract: "2-D tracks are compressed into 1-D motion signals … subsequence dynamic time warping … synchronizes asynchronous video streams."

### [5] aakanksha2025 (10.1109/LSENS.2025.3537116)
- **Metadata.** Matches (9(3) 1-4, 2025). CrossRef has `given "Rajagopalan A.", family "N."`, which is a CrossRef error. The bib's "A. N. Rajagopalan" is correct, as already noted in the bib comment.
- **Claim:** same sentence as [4]. Verdict: **SUPPORTED.** Abstract: "We also propose the use of epipolar geometry for synchronizing the cameras."

### [6] maswoswere2026 (10.1109/LSENS.2026.3680398)
- **Metadata.** Matches (10(5) 1-4, 2026-05).
- **Claim** (l.36): "GPS time stamps with inter-sensor skew up to 40 ms". Verdict: **SUPPORTED.** Abstract: "GPS-disciplined time-stamping yields an inter-sensor skew of ≤40 ms".

### [7] ansari2019 (10.1109/ICCPHOT.2019.8747340)
- **Metadata.** Matches (ICCP 2019, pp. 1-9). arXiv 1812.09366 links this DOI.
- **Claim** (l.36): "wireless software synchronization of phone cameras reaches sub-millisecond alignment". Verdict: **SUPPORTED.** Abstract: "smartphone cameras connected over WiFi … entirely software-based … accuracy of less than 250 µs".

### [8] faizullin2022 (10.1109/JSEN.2022.3150973)
- **Metadata.** Matches (IEEE Sensors J. 22(7) 7043-7052, 2022). The rendered title shows "Sub-Millisecond" broken as "SubMillisecond" across a line by hyphenation (cosmetic, see Fix 6).
- **Claim:** same sentence as [7]. Verdict: **PARTIALLY.** Abstract: "we propose a hardware-software recording system … smartphone and an external depth camera". Full text (arXiv v3, §V-C): "to sync devices on the frame level … the mini PC adjusts the phase of the depth sensor using hardware triggering via the MCU". Time sync is also not over the network but IMU-based: "we apply the IMU data-driven solution". Sub-millisecond holds, but it is not wireless software sync of phone cameras.

### [9] rfc5905 (10.17487/RFC5905)
- **Existence.** `curl https://www.rfc-editor.org/rfc/rfc5905.txt` returns the header "Request for Comments: 5905 … D. Mills … J. Martin, Ed. … J. Burbank, W. Kasch … June 2010".
- **Metadata.** CrossRef omits J. Martin. The bib (Mills, Martin, Burbank, Kasch, 2010) matches the RFC itself, so OK. Optional: mark "J. Martin, Ed.".
- **Claim** (l.38): "Application-layer time transfer (NTP-style exchanges over UDP) timestamps above the Wi-Fi stack and absorbs queueing delay \cite{rfc5905}". Verdict: **PARTIALLY.** RFC §7: "The NTP packet is a UDP datagram". The RFC does not discuss Wi-Fi or say that software timestamps absorb queueing delay; that part is the authors' inference.
- **Claim** (l.86): "NTP-style uses the RFC 5905 offset estimate". Verdict: **SUPPORTED.** RFC §8: `theta = T(B) - T(A) = 1/2 * [(T2-T1) + (T3-T4)]`.

### [10] mahmood2017 (10.1109/TII.2016.2521619)
- **Metadata.** Matches (TII 13(1) 370-379, 2017). CrossRef's title carries `<italic>Sync</italic>TSF`, which is correctly stripped in the bib.
- **Claim** (l.38): "The beacon timing synchronization function (TSF) of the access point (AP) is better but coarse \cite{mahmood2017,mahmood2017survey}". Verdict: **CANNOT VERIFY.** The abstract compares the TA mechanism with SyncTSF "with the help of simulations" and says nothing about TSF resolution or "coarse". The full text is paywalled. (The fts slides, a different source, do say "beacons/TSF (1us resolution)".)

### [11] mahmood2017survey (10.1109/TII.2016.2629669)
- **Metadata.** Matches (TII 13(2) 907-922, 2017; Mahmood, Exel, Trsek, Sauter).
- **Claim:** same as [10]. Verdict: **CANNOT VERIFY.** The abstract is generic ("highlights the different parameters which affect the performance"); full text paywalled.

### [12] ptpwlan2009 (10.1109/ISPCS.2009.5340203)
- **Metadata.** Matches (ISPCS 2009, pp. 1-6; Mahmood, Gaderer).
- **Claim** (l.38): "PTP over WLAN needs hardware timestamps that commodity chips do not expose". Verdict: **PARTIALLY.** Abstract: "investigates … IEEE 1588 over WLAN … shows the difficulties of provision of highly accurate timestamps". The source supports "needs accurate timestamps"; "commodity chips do not expose" is not in the abstract, and the full text is paywalled.

### [13] elson2002 (10.1145/844128.844143)
- **Metadata.** CrossRef: ACM SIGOPS OSR 36(SI) 147-163, 2002. Matches.
- **Claim** (l.38): "reference-broadcast schemes still timestamp in software \cite{elson2002,gundall2025}". Verdict for Elson: **SUPPORTED.** OSDI full text (usenix.org PDF): "timestamped at a low enough level in the host's operating system kernel (e.g., inside of the network driver's interrupt handler)"; "Each reception was timestamped by the Linux kernel".

### [14] gundall2025 (10.1109/ETFA65518.2025.11205729)
- **Metadata.** CrossRef: ETFA 2025, pp. 1-4; Gundall, Herbst, **Robin** Müller, Schotten (Hans D.). The bib matches. (Semantic Scholar's "Robert" is wrong; arXiv 2511.14457 and CrossRef both say Robin.)
- **Claim** (l.38), "still timestamp in software". Verdict: **PARTIALLY.** arXiv full text: "each ESP32-S3 operates in Wi-Fi promiscuous (monitor) mode to capture raw 802.11 beacon frames … The arrival times of these beacons are then used … the gptimer peripheral is used to create a synchronisable clock with an accuracy of 1 µs". The paper never states where the arrival time is taken. "Software" is a fair reading of a promiscuous-callback design but is not stated in the text.
- **Claim:** Table 1 row "ESP32 | RBIS (SW) | GPIO^a | bound, ±30 µs", with footnote "^a Third ESP32 as observer". Verdicts:
  - Observer: **SUPPORTED.** "one additional ESP32 working as an observer (O) … Both M and S are connected to O via one GPIO each".
  - ±30 µs: **PARTIALLY.** The ±30 µs figure is the abstract and conclusion claim ("accuracies within ±30 microseconds"). In the body it describes the *estimated* offset θ̂ (Fig. 3a): "the estimated clock offset follows approximately a normal distribution, with most values falling within a range of ±30 microseconds". The GPIO-observed θ (Fig. 3c/d) is "the maximum observed values remain within ±25 microseconds. The standard deviation … approximately 5.35 microseconds … 99% within ±22 microseconds".
  - Net effect: the row pairs the GPIO observable with a number that is not the GPIO statistic. It also says "bound" for a "most values" range.
- **"n.s.: not stated in abstract"** does not apply to this row. OK.

### [15] ieee80211 (10.1109/IEEESTD.2021.9363693)
- **Metadata.** The DOI resolves. CrossRef title: "IEEE Standard for Information Technology--Telecommunications and Information Exchange between Systems - Local and Metropolitan Area Networks--Specific Requirements - Part 11: Wireless LAN Medium Access Control (MAC) and Physical Layer (PHY) Specifications". `issued: [[null]]`, so I could not confirm the bib's `year=2021` from CrossRef. The bib's short "Part 11: …" title is a legitimate abbreviation.
- **Claim** (l.38): "IEEE 802.11 FTM \cite{ieee80211}, designed for ranging". Verdict: **SUPPORTED** (indirectly; the standard text was not opened). Ibrahim abstract: "The IEEE 802.11-2016 now includes a Fine Time Measurement (FTM) protocol for WiFi ranging". Barral abstract: "ranging estimation … through the so-called fine time measurement (FTM) protocol".

### [16] ibrahim2018 (10.1145/3241539.3241555)
- **Metadata.** CrossRef: title "Verification" plus subtitle "Accuracy Evaluation of WiFi Fine Time Measurements on an Open Platform"; MobiCom '18, pp. 417-427; eight authors in order. The bib matches.
- **Claim** (l.38): "timestamps frames at the medium access control (MAC) layer near the radio event \cite{ibrahim2018,ftmsurvey2025}". Verdict: **CANNOT VERIFY** (and the source arguably cuts against it). The full text (Rutgers PDF) only says "These physical layer algorithms are implemented in the firmware of these cards. As a result, there is no information about how the packet arrival is being detected … Even details about the clock resolution of these cards are not available." No sentence says timestamps are taken at the MAC layer.

### [17] ftmsurvey2025 (10.1016/j.inffus.2025.102992)
- **Metadata.** CrossRef: Information Fusion 118, article 102992, 2025-06; Wu, He, Li, Jian, Yu, Chen L., Chen R. The bib matches.
- **Claim:** same as [16]. Verdict: **CANNOT VERIFY.** The abstract (PolyU record) covers the "working principle, measurement for positioning" but not MAC-layer timestamping. The full text is Elsevier-paywalled; the API returned 400 without a key.

### [18] barral2022 (10.1109/JIOT.2022.3158701)
- **Metadata: wrong second author.** CrossRef has `given "Omar Campos", family "Fernández"`, which renders as "O. C. Fernández". The author's surname is the Spanish compound "Campos Fernández": the paper's bio reads "Omar Campos Fernández received the B.S degree" (arXiv 2401.16517, l.1337), and the byline reads "Omar Campos". Everything else matches (9(19) 18305-18318, 2022).
- **Claim** (l.38): "ESP32-class chips expose it \cite{barral2022}". Verdict: **SUPPORTED.** Abstract: "In early 2021 … the ESP32-XX series, added support for this Wi-Fi standard".
- **Claim** (l.64): "each FTM frame yields picosecond hardware timestamps t1–t4 \cite{barral2022}". Verdict: **SUPPORTED** for "picosecond t1–t4". arXiv text: "t1: Outgoing timestamp … in picoseconds … t4: Timestamp (in picoseconds) of the reception". The word "hardware" is the authors' gloss, not Barral's.

### [19] ieee8021as (10.1109/IEEESTD.2020.9121845)
- **Metadata.** The DOI resolves and the title matches CrossRef; CrossRef has no date. standards.ieee.org now lists IEEE 802.1AS-2020 as "**Superseded Standard**" (an 802.1AS-2025 exists). Citing the 2020 edition is still legitimate if that is the version meant.
- **Claim** (l.38): "IEEE 802.1AS-2020 already specifies generalized PTP time transfer over 802.11 using FTM timestamps". Verdict: **SUPPORTED by secondary source.** The CrossRef/OpenAlex abstract does not mention FTM. IEEE 802.1 webinar (Garner, ieee802.org/1/files/public/docs2022/webinar-garner-synchronization-0222.pdf), "New Features of IEEE Std 802.1AS-2020": "▪ Fine Timing Measurement (FTM) for 802.11 transport". The standard text itself was not accessed.

### [20] mohan2022 (10.1109/WPMC55625.2022.10014703)
- **Metadata.** Matches (WPMC 2022, pp. 357-362; Mohan, Sugandh Huthanahally; Sofia, Rute C.).
- **Claim** (l.38): "FTM has been mapped to PTP in simulation". Verdict: **SUPPORTED.** Abstract: "proposes a time synchronization approach based on an PTP to FTM mapping … evaluation is carried out on a novel ns-3 … framework, and the experiments rely on values that were collected from our … testbed".
- **Claim:** Table 1 "ns-3 | FTM-to-PTP | simulated | n.s.". Verdict: **SUPPORTED.** The abstract gives no number. Note that the simulation used testbed-derived inputs; "simulated" is still accurate.

### [21] ftmfreq2026 (10.1109/ICCC71363.2026.11593339)
- **Metadata.** Matches (ICCC 2026, pp. 390-395; Rádai, Kovácsházy).
- **Claim** (l.38): "used for frequency transfer". Verdict: **SUPPORTED.** S2 abstract: "a novel use of Wi-Fi FTM to estimate and compensate for relative frequency drift between quartz oscillators, enabling Wi-Fi frequency synchronization … demonstrated using ESP32-S3 Wi-Fi MCUs".
- **Reviewer note.** This is **ESP32-S3 prior art**, which the text does not say. It also states FTM's "inherent architectural shortcomings prevent its use for clock and frequency synchronization" without a new architecture. Consider "and used for frequency transfer on the ESP32-S3".

### [22] song2025 (10.1109/TII.2025.3563543)
- **Metadata.** Matches (TII 21(6) 5011-5021, 2025; seven authors in order).
- **Claim** (l.38): "a custom field-programmable gate array (FPGA) MAC reaches sub-microsecond transfer". Verdict: **PARTIALLY.** Abstract: "timestamps are inserted and extracted … as they pass through the MAC synchronization architecture designed in field programmable gate array … with 99% absolute time synchronization errors under 50% and 100% loads within 200 ns and 1 µs, respectively". The source says "within 1 µs" at 100 % load. "Sub-microsecond" is strictly true only for the 50 %-load figure (200 ns).
- **Claim:** Table 1 "FPGA MAC | handshake (HW) | n.s. | p99^b, <1 µs" with footnote "^b 99th percentile at 100 % load". Verdict: **PARTIALLY.** "<1" should be "≤1" ("within 1 µs"). "handshake (HW)" is supported ("handshake messages … timestamps are inserted … in FPGA"). The observable is not stated in the abstract, so "n.s." is correct.

### [23] fts (https://github.com/abbbe/fts)
- **Existence.** `curl -w %{http_code} https://github.com/abbbe/fts` returns 200. GitHub API: `created_at 2025-12-01T08:34:11Z`, `license gpl-3.0`, description "ESP32 Wi-Fi FTM Time Sync & Low-Jitter Disciplined Timers"; owner `abbbe`, user name "Alexandre Bezroutchko".
- **Metadata.** Matches: author A. Bezroutchko, 2025, GPL-3.0. The title "Fine Time Sync: …" combines the README's opening line with the repo description, which is acceptable.
- **Claims:**
  1. l.38, "disciplines an ESP32-S3 pulse timer from an FTM regression model": **SUPPORTED.** README: "slaves build and maintain a (linear regression based) model … Disciplined Timer - slaves fine-tunes (with 25ns granularity) the period of the its local timer"; "Developed on S3, uses MCPWM timer".
  2. l.64, "Following \cite{fts}, … ℓ=t2, r=t1+[(t4−t1)−(t3−t2)]/2": **SUPPORTED.** fts-presa-20251203.pdf p.~13: "RTT = (t4 - t1) - (t3 – t2)", "t2_unwrapped_ps", "t1_unwrapped_ps + rtt/2", "Feed the list of (local_ps, remote_ps) to CRM module".
  3. Table 1 "ESP32-S3 | FTM fit (MAC HW) | oscilloscope | jitter^c, <100 ns", footnote "^c Project claim, not an independently measured offset": **SUPPORTED.** README: "make it fire in sync with the master (<100ns jitter)". Slides: "Picoscope 5204 @ GPIO7"; README: "oscilloscope to GND and GPIO7 … synchronized 2kHz pulses". "MAC HW": slides "T1/T4 – responder's MAC clock … FTM timers: 1ps resolution".
  4. l.110, "our SD exceeds the <100-ns claim of \cite{fts}": **SUPPORTED** (same README phrase).
- **Note.** The README also documents a "Small (few microseconds) fixed phase error" between master and slaves (`DTR_COMPENSATION_NS -200`). That is relevant context for the "<100 ns jitter" vs offset distinction, which the footnote already handles.

### [24] rollingsync2017 (10.5220/0006175402380245)
- **Metadata.** CrossRef: pp. 238-245, 2017, "Proceedings of the 12th International Joint Conference on Computer Vision, Imaging and Computer Graphics Theory and Applications"; authors Matěj Šmíd, Jiri Matas. The camera-ready PDF spells "Jiří", so the bib's diacritics are correct. (An MDPI citing paper gives pp. 607-614. CrossRef is authoritative; keep 238-245.)
- **Claim** (l.74): "the host timestamps each marker at the full slope, t = t0 + y·t_row \cite{rollingsync2017}". Verdict: **SUPPORTED** (the model form). Camera-ready Eq. (2): "s(f, r; α, β) = α t_f + β + r · T_row"; abstract: "every sensor row starts its exposure with a small delay after the onset of the previous row". Šmíd models a rolling shutter, not FREX global reset; the letter already explains the slope choice itself.

### [25] eichelberger2016 (10.1016/j.jbiomech.2016.05.007)
- **Metadata.** CrossRef/PubMed 27230474: J. Biomech. 49(10) 2085-2088, 2016; seven authors in order. Matches.
- **Claim** (l.155): "3-D accuracy with an independent rigid-bar protocol \cite{eichelberger2016}". Verdict: **CANNOT VERIFY "rigid-bar".** PubMed abstract: "A protocol was developed … with standard laboratory equipment and by means of trueness and uncertainty of marker distances … (static and dynamic)". That supports "protocol for 3-D accuracy via known marker distances" but not specifically a rigid bar. The full text was blocked: ScienceDirect returned 403, and the analisedemarcha.com copy is the 1-page abstract only.

---

## Quotes

`grep -nP '[“”‘’]|``|\x27\x27|"' main.tex` returns no matches (exit 1). main.tex contains **no quotation marks**, so no verbatim quotes need checking. Every quoted string in this report is mine, copied from the sources.

---

## Required fixes (smallest change first)

1. **barral2022 author** (metadata). Change `Fern{\'a}ndez, Omar Campos` to `Campos Fern{\'a}ndez, Omar`. This renders "O. Campos Fernández" instead of the wrong "O. C. Fernández".
2. **Table 1, song2025 cell.** Change `p99$^b$, ${<}1$\us{}` to `p99$^b$, ${\le}1$\us{}`. The source says "within 1 µs".
3. **l.38, song2025.** Change "reaches sub-microsecond transfer" to "keeps 99\,\% of errors within 1\us{} at full load" (or "reaches microsecond-level transfer").
4. **Table 1, gundall2025 cell.** Change `bound, $\pm30$\us{}` to `max, $\pm25$\us{}`. This is the GPIO-observed maximum ("the maximum observed values remain within ±25 microseconds"), which matches the "GPIO" observable column. Alternative: keep ±30 and relabel it `claim, $\pm30$\us{}`.
5. **l.36, faizullin2022.** Change "wireless software synchronization of phone cameras reaches sub-millisecond alignment \cite{ansari2019,faizullin2022}" to "software synchronization of phone cameras over Wi-Fi \cite{ansari2019}, or with a hardware-triggered companion camera \cite{faizullin2022}, reaches sub-millisecond alignment".
6. **faizullin2022 title** (cosmetic). The "SubMillisecond" in the PDF is a line-break artifact of "Sub-Millisecond". Optionally write `Sub\-/Millisecond` or leave as is.
7. **l.36, siaw2023.** Change "low-cost alternatives align streams after the fact \cite{siaw2023}" to "low-cost alternatives align camera and sensor streams after the fact \cite{siaw2023}".
8. **l.38, ibrahim2018/ftmsurvey2025.** Neither accessible source says FTM timestamps are taken at the MAC layer; Ibrahim says the timestamping logic is opaque firmware. Either soften to "timestamps frames in the radio firmware/hardware rather than the host stack \cite{ibrahim2018,ftmsurvey2025}", or cite a source that states it (e.g., the 802.11-2020 FTM clause, or Espressif docs for the ESP32 MAC clock).
9. **l.38, mahmood2017/mahmood2017survey "coarse".** Confirm in the full texts that they characterize TSF as coarse (1-µs granularity). If not, rephrase to "has 1-µs resolution" and cite where it is stated, or drop "coarse".
10. **l.38, ptpwlan2009.** Change "needs hardware timestamps that commodity chips do not expose" to "needs highly accurate timestamps that are hard to provide on WLAN hardware \cite{ptpwlan2009}". That is what the abstract says. Or verify the stronger wording in the full text.
11. **l.38, rfc5905.** Separate the authors' inference from the citation: "Application-layer NTP-style exchanges over UDP \cite{rfc5905} timestamp above the Wi-Fi stack and so absorb its queueing delay."
12. **l.36, deng2020.** Confirm in the full text that the testbed's cameras are wire-synchronized or networked. Otherwise move `\cite{deng2020}` to "Commercial systems and testbeds \cite{deng2020}" with a neutral verb, e.g. "rely on dedicated cabling", only if the text supports it.
13. **l.155, eichelberger2016.** Change "rigid-bar protocol" to "marker-distance protocol" (the abstract wording), or confirm "rigid bar" in the full text.
14. **ftmfreq2026** (optional, for fairness to prior art). Change "and used for frequency transfer \cite{ftmfreq2026}" to "and used for frequency transfer on the ESP32-S3 \cite{ftmfreq2026}".
15. **refs.bib hygiene** (no PDF effect). Delete or move `mahmood2014`, `aurand2017` and `zhang2000`, or move the `% Kept for possible use; currently uncited.` comment so it labels only those. Optionally add `note` "superseded by 802.1AS-2025" context for `ieee8021as`, and mark "J. Martin, Ed." in `rfc5905`.

### Out-of-scope observation (not a citation issue, flagged because it affects claim integrity)
l.149 reports a Dobot-registered "independent static reference" test (tracked-minus-reported tool error). However, l.152 ("no 3-D accuracy reference") and the abstract ("3-D accuracy was not measured") say no 3-D accuracy was measured. These statements contradict each other; reconcile them before submission.
