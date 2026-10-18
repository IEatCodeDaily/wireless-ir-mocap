# Referee report — rev14-sec4, Section IV and Fig. 4

Scope: `paper/review/rev14-sec4.pdf`, source `paper/main.tex`, generator `paper/make_figures.py`,
compared against `git show HEAD:paper/main.tex`. Both replacements below were applied to a scratch
copy and run through `build_check.sh`: 4 pages, no overfull boxes, float order OK.

## What the rewrite got right

**Readability.** Every paragraph in Section IV now opens with its point, and the good result leads.
"The hardware path cut the variable part of the capture delay to a few microseconds." /
"Removing each camera's fixed median delay left a delay-removed spread of 1.4 µs …" /
"The rolling readout shifts each marker by more than both terms." /
"A pose was ready 29.2 ms after frame start" / "Relative distances agreed with the arm to 1.8 mm RMS."
/ "The marker's shape held during motion." The self-consistency paragraph now puts the relative
result first, states "This is self-consistency, not accuracy" in sentence two, and only then
"Absolute positions agreed less well." That is the ordering the author asked for.

**Fig. 4 arithmetic is sound.** The chain closes exactly: 18.2 + 0.4 + 10.5 + 0.1 = 29.2 ms, and the
generator asserts the stages are contiguous and start at 0. `EePoseMed` /`EePosePn` are
`capture_to_last_camera_at_host_us` median/p95 plus `SOLVE_MS` (make_figures.py:493–495) — as
specified. `SOLVE_MS` reads `campaign-2026-10-17/host_bench.log`, keeps the two 4-marker rows, takes
the worse of pixel/point mode on `parse us/pkt + handle us/pkt` (0.18 + 31.18 = 31.36 µs), and
multiplies by 4 packets per slot → 0.125 ms. I reproduced 29.247 and 60.742 ms from the raw files.
The ×4 over-counts if anything (the bench logged 715 poses from 757 packets), so the error is in the
honest direction. The "next frame, 28.6" line is correct on a frame-start axis, since consecutive
frame starts are one slot period apart.

**House style.** Zero semicolons in Section IV. The only real colons are "arrows: optical axes" and
the table-caption definitions. No long sentences (none over 40 words). Figures precede their first
mention — `check_float_order.py` on rev14 gives fig 4 shown p3 col1 y159 vs first mention y501, same
column, and all five figures and three tables pass.

**Caveats kept.** "they measure delay consistency, not cross-camera alignment" and "cross-camera skew
was not measured" (§IV opener and HW-vs-SW paragraph), "This is self-consistency, not accuracy",
"one paired run … switched trigger and stamp together" (§IV opener and Limitations), and the
Conclusion still defers 3-D accuracy to an external reference.

## Blocking issues

### B1. The arm paragraph now asserts a cause it then says it cannot resolve

The rewrite changed the meaning of the repeatability sentence. The previous version claimed only that
the numbers could not be separated. The new version claims the arm and the registration *dominate*,
which is an attribution this experiment cannot make, and it contradicts its own next clause.

Current (main.tex:181, last sentence):

> Tracked positions moved by \ArmRepeat{} and \ArmRepeatB\,mm median between visits to the same pose, so the arm's return error and the registration dominate, and these data cannot separate them from the tracker.

Replace with:

> Tracked positions moved by \ArmRepeat{} and \ArmRepeatB\,mm median between visits to the same pose, a return error of the arm and the tracker together that these data cannot split.

Shorter, keeps the comparison that matters (3.4 mm of between-visit motion against a 3.6 mm
residual), and drops the unsupported "dominate".

### B2. Fig. 4 carries no end-to-end number and hides the solve bar's provenance

Two problems in one caption. First, the complaint being fixed was that latency had no single
end-to-end number, and the figure still does not print one — a reader sees 18.2, 0.4, 10.5, 0.1 and
has to add them. Second, the caption presents all four bars as "shipped mode, 35 frames/s, 90-s run",
but the solve bar is not from that run at all, it is a replay benchmark. The body text says so, the
caption does not, and a figure has to stand alone. The literal "90-s" is also the one number in the
rewritten material that is not a macro.

Current (main.tex:166):

> \caption{End-to-end latency of one slot, frame start to pose (shipped mode, \AbFps{} frames/s, 90-s run). Bars are medians, the whisker is the p95 arrival of the last camera.}

Replace with:

> \caption{End-to-end latency of one slot, frame start to pose in \EePoseMed\,ms (shipped mode, \AbFps{} frames/s). Bars are medians, the whisker is the p95 arrival of the last camera. The solve bar comes from a replay benchmark, not this run.}

Verified: with both B1 and B2 applied, `./build_check.sh` reports pages=4, no overfull, float order OK.

## Optional polish

1. `EeSolveMs` is printed through `max(SOLVE_MS, .1)` (make_figures.py:490). The floor is not binding
   today (0.125 rounds to 0.1 anyway), but it would silently inflate a genuinely faster solve. Drop
   the clamp and let the assert `SOLVE_MS < .5` carry the sanity check.
2. "ping minimum \EeRttLo\,ms round trip" calls a p5 a minimum. `EeRttLo` is
   `max(v['p5'] for v in icmp_rtt_ms.values())`. "ping p5" would be exact and costs one character.
3. "above 500\,mm/s" in the Motion paragraph is a bare number in text. Pre-existing, not a regression,
   but it is the last non-macro figure in the section.
4. The figure's whisker reads 60.6 and the text reads p95 60.7, because one is arrival and the other
   is pose. The caption now distinguishes them, so this is survivable, but a reader who only glances
   will see two p95s.
5. The rewrite dropped "fitted to 10-s minima" from the drift-removal sentence and `\DynHiN` from the
   Motion paragraph. Both are defensible cuts for length. `\EeHostPn`, `\EeProcUs`, `\EeDelivMed`,
   `\EeHostLo`, `\EeHostHi`, `\EeRttMed`, `\EeRateLo` and `\HwJitPnn` are now unreferenced in
   main.tex. Harmless, but worth a prune pass before submission so nobody mistakes a stale macro for
   a reported value.

VERDICT: FIX
