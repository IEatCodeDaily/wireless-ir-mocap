# Tracking FPS experiment, 8 September 2026

## Final result

All four nodes are installed with **a12710b93010e136**. The selected firmware
preserves full-field 320x240 Y8, the detector and validated CPU frame copy. It
uses 87.5 MHz sensor SCLK / 35 MHz PCLK and initializes the camera interrupts
and camera task on core 1. Direct PSRAM DMA is disabled; the 20-socket recovery
budget is retained. Node 1 improved from 50.135 FPS in the paired control to
52.783 FPS (**5.3%**).

Final simultaneous tracking run `test-output/pipeline/20260908-200255-tracking/`
used a 60-second observation plus startup/stop tails. Rates use each node's
actual MCAP arrival interval, not record count divided by 60 seconds.

| Node | Tracking FPS | Records | Sequence gaps | Mean detection |
| --- | ---: | ---: | ---: | ---: |
| 0 | 53.479 | 3,919 | 0 | 1.888 ms |
| 1 | 52.783 | 3,776 | 0 | 1.889 ms |
| 2 (clock responder) | 50.982 | 3,557 | 0 | 1.929 ms |
| 3 | 52.793 | 3,588 | 0 | 1.889 ms |

The recording finalized with 14,840 records, zero recorder drops/write errors,
zero validation errors and no recovery-count increments. All marker counts
were zero with the cameras aimed at nothing. This qualifies short-run pipeline
throughput, not real-target tracking accuracy or long-run stability. Zero packet
gaps does not mean every sensor frame was delivered: source intervals still
occasionally span two or three nominal frame periods.

Final 30-second preview lifecycle run `test-output/pipeline/20260908-200511-preview/`
received 130/277/127/235 distinct frames on nodes 0/1/2/3, approximately
3.85/8.62/3.86/6.93 preview FPS. It had no frame-request errors, validation
errors or recovery increments, and stopped cleanly. Preview FPS is separate
from centroid tracking FPS. The preview summarizer now excludes the previous
tracking recording left in Studio status so it cannot misattribute that MCAP.

The faster 58–61 FPS direct-DMA trials below were **rejected** because node 0
produced detections strongly dependent on alternating frame buffers. The final
copy-path build avoids that observed anomaly. Analyzer USB ReadTimeout remains
unresolved; these runs provide no new external clock-offset/jitter measurement.
Background Cua window screenshots and raw reports are retained in each run.

Objective: raise firmware-only full-field 320x240 native-Y8 tracking throughput,
retaining the detector, telemetry, GPIO41 clock output and node identities.

Baseline node 1: `test-output/pipeline/20260908-190914-tracking/`, firmware
31359c922f9f1b88, 30-second observation plus startup/stop tails. MCAP contains
1,839 packets at 49.664 FPS, four sequence gaps (0.217%), mean detection
1.898 ms, max 4.591 ms. Camera frames arrive roughly every 19–20 ms; the sensor
cadence is the first bottleneck, not the ~2 ms detector. No visible markers
were present, so this is throughput testing rather than marker accuracy.

Candidate enables the existing experimental FTMCS_TRACKING_FAST_SYSCLK option:
95 MHz sensor clock, 38 MHz DVP output, same 1556x1000 timing envelope and
320x240 output. The arithmetic target is about 61 sensor frames/s; this is not
an observed result. The S3 DVP ceiling is 40 MHz according to
[Espressif camera FAQ](https://docs.espressif.com/projects/esp-faq/en/latest/application-solution/camera-application.html).
The existing code verifies PLL register readback and attempts baseline rollback
if programming fails. The candidate also contains the pending 20-socket fix;
that difference must be disclosed in comparisons with the installed baseline.

Validation: canary node 1 first, then fleet only if the canary shows a useful
throughput increase without resets, capture failures, or major packet loss.
Record the actual image identity, MCAP FPS/gaps, detector duration, and health
counters. Short empty-scene tests cannot qualify centroid accuracy, image
integrity under representative scenes, thermal stability or long-run behavior.
The logic analyzer still reports USB ReadTimeout in the new 3-second 16 MS/s
precheck; throughput runs explicitly use --no-analyzer and make no independent
clock-jitter claim. Existing background Cua screenshots are retained per run.

The test hotspot is back online, with newly discovered node IPs. No old
node-to-IP mapping is assumed for commands or OTA.

## Candidate installation

`08b63a5df00f08b7`, application SHA256
`1e91b0c80d5c6ba9749ef6668b3bdaf2897cb1220fd468506ff20875f491d064`,
compiled successfully and passed node-1 OTA identity/slot/role/pin readback.
Evidence: `test-output/ota-fleet/1788869674951000900/`. Postboot command
readback needed retries; their failures remain in the log. The 60-second
canary run is `test-output/pipeline/20260908-191557-tracking/`.

## Fast clock alone: rejected

The 60-second candidate run recorded 2,591 MCAP packets at **38.658 FPS**,
zero sequence gaps, mean detector 1.895 ms, no capture-failure counters and no
recovery-count increase. Source intervals included 16.391 ms but often doubled
or quadrupled, with measured source rate 38.72 FPS. This is a regression from
49.664 FPS, not a successful 61 FPS result. Zero camera-grab timeouts do not
prove that the driver delivered every sensor frame.

Inspection found CONFIG_CAMERA_PSRAM_DMA disabled. The driver copies DMA
chunks through internal RAM in that mode, while its direct-to-PSRAM path is
available on S3. Next candidate enables direct DMA with the same fast profile.
Node 1 is explicitly rolled back to the archived 662952cc2cfa3bf0 standard
clock/20-socket build for a control run; no rejected profile is deployed to the
other nodes. Detector and image geometry remain unchanged between trials.

The standard-clock control on 662952cc2cfa3bf0 completed in
`20260908-192027-tracking`. Full MCAP node-1 result: {"messages": 1879, "observed_fps": 50.13462602004977, "sequence_gaps": 0, "missing_fraction": 0.0, "marker_frames": 0, "detection_us": {"n": 1879, "mean": 1885.8722724853646, "median": 1848, "rms": 1891.9050222175717, "std": 150.96484677883507, "minimum": 1802, "maximum": 4286, "peak_to_peak": 2484, "p95_abs": 2045, "p99_abs": 2691}, "flags": {"1": 1879}, "source_interval_us": {"n": 1878, "mean": 19954.836528221513, "median": 19451.0, "rms": 20322.016198319245, "std": 3845.626281466539, "minimum": 19283, "maximum": 58301, "peak_to_peak": 39018, "p95_abs": 19521, "p99_abs": 38534}}
The standard profile restores roughly 50 FPS with the same 20-socket budget.

## Fast clock plus direct PSRAM DMA: canary improvement

Build `2a47beee17090a2e`, app SHA256
`2e111a8149da908ea637852849b0c35ccb7638e7e4be063497bfa8ad58021961`,
passed node-1 OTA readback (`1788870200669003200`). The 60-second run
`20260908-192425-tracking` recorded 4,031 MCAP packets at **58.035 FPS**,
zero sequence gaps, mean detector 1.671 ms, max 3.905 ms, capture_fail=0,
detector_overflow=0, TX drop=0 and unchanged recovery count. This is **15.76%**
above the same-socket-budget standard-clock control (50.135 FPS).
Source-interval median was 16.380 ms, p95 32.704 ms: delivery still occasionally
spans two nominal sensor periods. It is not a perfectly uniform 61 FPS stream.

The direct-DMA candidate's post-run free internal heap was 150,963 bytes,
minimum 102,624 bytes. Only capture transport and sensor clocks changed;
the detector algorithm, output resolution and sensor window were retained.
Direct DMA is supported by the
[Espressif camera driver](https://github.com/espressif/esp32-camera/blob/master/README.md?plain=1).
This result is consistent with capture-copy contention, but does not prove
the precise origin of every missed sensor interval without driver/VSYNC traces.

The same candidate is now being installed on nodes 0/2/3 for simultaneous-fleet
qualification. It remains experimental: empty-scene throughput is not a test
of marker accuracy or raw-byte integrity under representative scenes.

## Fleet correctness gate: provisional speed, failed integrity suspicion

`20260908-192741-tracking` reached about 61.0/58.1/61.0/61.0 FPS on nodes
0/1/2/3 with no resets or TX-drop counters. However node 0 had detections on
**every odd sequence and no detections on every even sequence** (2,157 of
4,313 observed packets). Most detections were near the image bottom, and all
other cameras returned no markers. This framebuffer-parity dependence is
suspicious in the empty-scene setup; it is not accepted as valid tracking.
The 58–61 FPS fleet result is therefore provisional, not a production PASS.

Driver inspection found raw PSRAM DMA assigned expected recv_size as frame
length without testing completed EOF-block bytes. A new managed patch rejects
frames whose completed bytes do not match the expected full frame. This is a
hypothesis-driven guard, not yet proof of the parity anomaly's root cause.
The patch helper now operates from the Git root so --directory is not applied
twice; all three patches passed the already-applied check. Node 0 receives the
guarded canary before any further fleet rollout. All tracking is stopped
between tests. Candidate identity: 62bf4db7cda617c3

## First completion guard: failed, corrected before wider rollout

Build 62bf4db7cda617c3 on node 0 (`20260908-193452-tracking`) delivered no
frames. The live-stall supervisor recovered it automatically to OFF with
fault 5 and recovery count 1 -> 2. This was an implementation error in the
first guard: raw PSRAM DMA suppresses EOF interrupts, so its block counter
never advances. It does not establish that every raw frame was incomplete.
The corrected managed patch enables S3 DMA completion interrupts for raw
PSRAM as well as JPEG/copy mode, allowing the block count to be validated.
Both managed source files now pass the patch helper's idempotence check.

## Corrected DMA completion reporting: speed gate failed

Build 3cf8d297b2bf68e2, node-0 run `20260908-193916-tracking`, delivered
656 observed packets at approximately 19.44 FPS with zero marker frames.
The alternating detections disappeared, but useful throughput is substantially
below baseline. This does not prove the exact hardware cause: counting queued
EOF events may also conservatively discard frames. The DMA candidate is rejected
for deployment. All four nodes are rolled back to standard-clock/copy-path
build 662952cc2cfa3bf0 before further trials.

Next controlled experiment preserves the standard sensor clock and validated
copy path, and moves the high-priority camera driver task from core 0 (Wi-Fi)
to core 1 (camera/detector). Direct DMA and fast SYSCLK are disabled. This aims
to improve delivery of the existing roughly 51.4 FPS sensor cadence rather than
counting unvalidated faster frames as an improvement.

## Task affinity alone: no demonstrated gain

Build 1860069f4ef16a17 moved only cam_task to core 1 with the standard clock
and CPU copy path. Node-1 run `20260908-194906-tracking` measured about
49.8 FPS, so this alone did not establish an improvement over the 50.1 FPS
control. During the build, the standard 20-socket firmware also passed a
four-node preview test (`20260908-194252-preview`): 184/221/50/221 distinct
frames on nodes 0/1/2/3, no frame-request errors, and no recovery increments.

Inspection found that camera/DMA interrupts are allocated on the core calling
esp_camera_init, still core 0 for commands. The next candidate runs camera
initialization on core 1 as well as cam_task, restores the fast sensor profile,
and keeps direct DMA disabled. A temporary pinned worker retains the caller's
request until completion, with an independent 30-second recovery lease; task
creation/allocation failures are returned. ESP-IDF's esp_intr_free explicitly
supports freeing an interrupt from another core through its IPC path.
This tests interrupt affinity plus faster sensor timing with the validated
copy path, not the rejected direct-DMA path.

## Full camera affinity, validated copy path

Build 16caa2f1651a74a7 on nodes 0/1 (`20260908-195207-tracking`, 60 seconds)
measured approximately 47.86/46.71 observed FPS with zero marker frames.
It did not beat the standard-clock baseline. Therefore moving both camera
initialization/interrupts and cam_task while using the 95 MHz sensor clock is
not promoted as an improvement either.

The final intermediate trial uses 700 MHz VCO / 87.5 MHz SCLK / 35 MHz PCLK,
full camera affinity on core 1, and the validated copy path. This tests whether
a less aggressive clock balance can improve useful throughput. Candidate:
ede9248fe0556140

## Selected intermediate copy-path candidate

The intermediate trial `20260908-195733-tracking` recorded 54.142 FPS on node 0
and 52.748 FPS on node 1, zero packet gaps and zero marker frames. The latter
is 5.21% above the 50.135 FPS same-socket-budget control. Both test duration
and absence of a real target limit qualification; no external jitter capture
was available.

The final candidate is **a12710b93010e136**, app SHA256
`08cdfdf5d3ab96ce163cebd86461dc42500f05e3b5d21bf6aff2754da49e948a`.
All four nodes passed OTA identity/slot/role/pin readback in
`test-output/ota-fleet/1788872464893419900/`. The clock comments and Kconfig
help now describe 87.5/35 MHz. The rejected raw-DMA completeness patch was
reversed out of managed sources and removed from automatic patch application;
it is retained only as experimental evidence. Direct PSRAM DMA remains disabled.

Reproduction settings are in `firmware/ftm_clocksync/sdkconfig.tracking-fast-copy.defaults`.
The older `sdkconfig.tracking-fps-experiment` is explicitly marked REJECTED.
The flash watcher is stopped and its pin now matches the final candidate.
The final simultaneous four-node tracking run and preview lifecycle check passed;
see the final result at the top of this log.


## Final software verification

Studio release was rebuilt from the canonical final firmware and restarted
hidden; all 37 server tests passed. Final preflight evidence is in
`test-output/timing-preflight/20260908-201049-831080/`: all four nodes online,
matching a12710b93010e136, mode OFF, GPIO41 strobe/GPIO2 identify, no errors.
Nodes 0/1/3 have valid clock models; node 2 is the ready reference responder
and does not require a fitted model. These internal checks are not a substitute
for analyzer measurement.
