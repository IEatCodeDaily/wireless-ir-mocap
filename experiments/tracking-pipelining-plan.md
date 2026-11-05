# Tracking pipelining: research + experiment plan

Date: 2026-09-22 · status: PLAN ONLY (no node attached yet) · executor: on-node console + Windows-side harness once UART/OTG is wired.

Predecessors (their falsifications bind this plan):
- `test-output/centroid-pipeline-research/REPORT.md` (2026-09-16)
- `references/tracking-capture-rate.md` (2026-09-17)
- `references/tracking-capability-matrix.md` (slot-skip cliff)

## Question

capture → detect → send as a pipelined, non-blocking, per-core-optimized pipeline. Proposal: capture+compress pinned to one core, detect+send to the other.

## Verdict

**Pipelining already exists in the shipped firmware — the remaining work is evidence-gated, not greenfield.**

1. `esp_camera_fb_get()` waits on a NEW DMA completion, so buffer-level pipelining inside one task cannot overlap anything (measured: fb_count 2/3/4 flat, GRAB_LATEST vs WHEN_EMPTY flat). Overlap must come from the sensor filling buffer N+1 while the CPU works on N — and that is exactly what `cam syncbufs 2` (`camera_set_raw_sync_buffers`, **default 2** in camera_capture.c today) does. Measured VGA, node 0: grab collapses 27.7 ms → 70 µs, 24.6 → 34.7 fps sustained at target 35, 1.00 markers/frame, capture_fail=0. The trigger→grab→detect→send "serial loop" the question assumes is already broken for VGA.
2. **Compress is not a tracking stage.** Tracking ships 38-byte IRP1 centroid packets, not pixels; raw Y8 was chosen deliberately to avoid JPEG encoder cost and compression-dependent displacement (live_track.c header). JPEG preview is a separate exclusive mode (57.9–64.9 fps VGA after the PLL fix). One sensor cannot serve two formats at once in esp32-camera — merging debug video with tracking is a sensor-sharing problem, not a pipeline stage. Rejected unless the requirement becomes "watch video while tracking".
3. **The two-task core split buys jitter isolation and headroom, not throughput.** VGA stage budget: grab (readout) 27.7 ms, detect 6.3 ms, correct 0.02 ms, send 0.6 ms. With syncbufs=2 the sensor period (~28 ms ≈ 36 fps ceiling, PCLK already at the 40 MHz DVP max) is the binding constraint; detect+send (6.9 ms) hides under it inside the existing single task. A capture-task/detect-task split only matters if (a) profiling shows detect jitter on core 1 under load, or (b) HD (detect 16–18 ms) becomes the tracking resolution. Build it only on that evidence.

Expected ceiling after all of this: **~34–36 fps sustained paced VGA** — the DVP readout wall. Going past it = LCD-CAM async driver rewrite (esp32s3-cam-async, parked) or lower resolution (QVGA detects nothing — optics, angular resolution), not more pipelining.

## What exists today (verified in code)

- Core map (`task_cores.h`): **core 0 = CONTROL** (WiFi/lwip, cam_udp tx, console, cmd/lan servers, discovery, ntp, ftm_sync, recovery supervisor, usb_cdc). **core 1 = CAMERA** (esp32-camera cam_task, live_track loop, sync_cap scheduler, camera_server, uvc tasks, cam_init).
- `live_track.c` loop (core 1): wait_next_slot → frex_sync_trigger → camera_grab_gray → centroid_detect → undistort → centroid_packet_send. Paced mode = one FREX trigger per hub-clock slot.
- `s_raw_sync_buffers = 2` default (camera_capture.c:77): comment says two buffers make every node lag by the same constant and uniform offsets cancel in triangulation because packets carry capture timestamps (IRP1 v2, row-0 stamp + row_period). `cam syncbufs 1` reproduces strict one-trigger-one-buffer.
- Per-frame stats already emitted: capture_wait, detection, correction, send, cadence_phase (+max), source_interval (min/mean/max), frame age, tx_drop, skipped slots, truncated, frames_above_threshold. `cam stats` marker totals are cumulative — always divide by frames delta.
- **A frame-ring + detect-task design was built and REVERTED**: delivered corrupted frames (peak 4–56 vs 255) on the same scene; root cause never established. Suspects: DMA/cache coherency on the manual PSRAM copy (missing esp_cache_msync) or fb ownership race (copy while DMA/cam_task still owned the buffer). Any new ring starts by auditing that diff.

## Designs considered

| design | disposition |
|---|---|
| A. Existing knobs only (syncbufs 2 + pace at sustained rate) | shipped; the baseline. Open question: exposure-phase behavior at bufs=2 under IRP1 v2 capture-time grouping |
| B. Two-task split: capture task (trigger+grab, core 1) + detect/send task (core 0 or 1) | evidence-gated — build only if P2 shows jitter or HD arrives. The 09-16 REPORT's "detect-on-core-0" design, minus its corrupted ring |
| C. Send moved to core 0 via queue | 0.6 ms = 1.7% of budget; only if P2 shows lwip blocking (send_us max / tx_drop) |
| D. Detector SIMD/ROI/interframe-diff | skipped at VGA (detect hides under readout); revisit for HD only |
| E. LCD-CAM async driver | the only door past ~36 fps VGA; full rewrite; parked |
| F. capture+compress merged stage | rejected — not a tracking stage (see verdict §2) |

## Experiment & profiling plan

Protocol rules (non-negotiable, from the Sep 15/16 campaigns): every trial **reboots the node first + build-gates** (volatile knob state poisons A/B); qualify on **pixels** (peak luma, markers/frame, cadence_phase distribution) never fps alone; repeat any surprising timing before believing it; `cam rawclock`-style knobs are rejected while a mode is active — stop capture first.

### P0 — static accounting (done; this doc)
Task/core/priority table above; stage budget from prior reports.

### P1 — re-baseline on current build (~30 min, once hardware attached)
- Node 0 + node 2, VGA, `mode live 25/30/35/40`, console `track:` + `cam stats` sampled every 5 s for 60 s per rate.
- Columns: fps, capture_wait mean/max, detection, correction, send, cadence_phase mean/max, source_interval min/mean/max, skipped, tx_drop, truncated, age.
- **Key open question #1:** with default syncbufs=2 + paced FREX, what is the cadence_phase distribution now? The 09-17 measurement (35.4 ms phase error) predates IRP1 v2 capture-time grouping; if capture_us still tracks the trigger slot tightly, design A is already "pipelined and accurate" and B is dead.
- Bimodal-grab census: ≥14 starts, per-start capture_wait/source_interval distribution (open defect from 09-17; measure source_interval, not capture_wait).
- Reconcile the two prior eras (capability-matrix 40 fps QVGA best vs capture-rate 20 fps QVGA) — which one is the current build in?

### P2 — contention profiling (~1 h; decides whether B gets built)
- PSRAM copy cost: esp_timer around a 307 KB memcpy ×1000, PSRAM→PSRAM and PSRAM→internal. Expected ~1.4 ms VGA/copy (QVGA measured 0.35 ms for 76.8 KB).
- **Detect jitter vs core:** run the detector as a standalone task on core 0 vs core 1 over the same 10k frames, mean/p99/max detection_us, under (a) idle radio and (b) UDP preview streaming. Core 0 carries the WiFi stack; if p99 on core 0 > ~1.5× core 1, detect stays on core 1 and only send moves (design C).
- Send blocking: existing send_us/tx_drop stats at 35/40 fps under preview load; IRP1 is one datagram — verify it never blocks >1 ms.
- Instrument: in-loop esp_timer stats (already exist) + one console command dumping a 10 s `vTaskGetRunTimeStats` window (only new firmware code in P2, ~20 lines). GPIO/LA strobe comparison only if esp_timer numbers disagree with the strobe path.

### P3 — prototype two-task build (only if P2 justifies it; default-off runtime flag)
- Step 0: `git log -p` the reverted ring; establish the corruption root cause (cache msync vs fb ownership). No new ring code before that audit.
- Capture task (core 1, high prio): current loop minus detect/send — keeps wait_next_slot + frex_sync_trigger + grab + ring copy + immediate fb_return. Detect task (core per P2): pop newest complete slot, detect, undistort, send, stats. Slot carries seq + capture_us; sequence gaps observable host-side.
- `track pipeline on|off` console knob; off = today's path bit-for-bit. Detector untouched → only the ring layer needs a host-side check (one assert-based test, per REPORT.md step 2).
- Accept: peak 255, markers/frame ≥0.99, truncated=0, cadence_phase_max ≤ P1 bufs=1 baseline + ε, sustained ≥34 fps at target 35, zero unexplained sequence gaps.

### P4 — soak + fleet (~1 h)
- 3-min soak node 0 (precedent: capture_fail=0, truncated=0, heap flat, PSRAM 8 MB intact).
- Fleet A/B via `py -3.11 tools/ota_fleet.py --build-id <elf-sha16>` (build_id gate via /health). Responder node included — radio duty cycle cost ~30% on streaming throughput; must re-measure under tracking. Accept: all healthy nodes ≥32 fps sustained, phase error ≤ paced baseline.

### P5 — FREX global-reset session (CORRECTED: not a global close)
- Physics (RPi/OpenMV engineering analyses + datasheet §2.2 vs §4.10.2 prose): FREX = **global reset only**; no in-pixel storage node exists, so each row integrates until the readout samples it. Without common illumination: row 479 integrates ~12.3 ms longer than row 0 (brightness ramp), and the marker's effective instant still staggers ~½ t_row per row → **strictly worse than rolling + y×row_period correction** for our continuous-LED rig. The old "capture_us becomes the latch instant for ALL markers" claim is FALSE.
- FREX only wins if light is common to all rows: short IR pulse fired AT the global reset (strobe_gpio already derives from the shared clock) in a otherwise-dark room — pulse charge then identical per row, ambient gradient negligible. Requires LED driver mod + dark rig; bench-gate the brightness-ramp claim first (one `mode frame` frex shot under room light: expect visible top-dark/bottom-bright gradient).
- Keep the earlier reliability observation: `shutter_mode: "frex"` flaked once ("dropped a camera"); diagnose only if the pulse-lit FREX route is pursued.

## Transport preference for the experiment sessions

**USB OTG (native CDC)** — `usb_cdc_console` is already in main/. USB CDC (~12 Mbps) absorbs the per-frame telemetry bursts at 35+ fps that 115200 UART (~11.5 KB/s) chokes on, and it leaves the UART bridge free for flash/OTA fallback. Flash stays on the existing COM map (node1=COM7, node2=COM13, node3=COM69); node 3 flash chip is dead for writes — OTA only. WSL cannot reach 192.168.137.x: all OTA and host-side harness runs come from Windows Python.

## Not building this round

No JPEG/compress in the tracking path. No third task. No ring >2 slots. No ROI/SIMD detector work at VGA. No LCD-CAM rewrite. No core-map reshuffle without P2 numbers.
