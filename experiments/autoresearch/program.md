# Firmware throughput autoresearch

Adapted from https://github.com/karpathy/autoresearch and its program.md, read 2026-09-09. Use its fixed-budget, stable-evaluator, baseline-first, keep/discard/crash loop for this ESP32 pipeline. The upstream GPU training workload is not used.

## Objective and invariants
Maximize distinct valid full-field tracking observations and decoded UDP preview frames per second on the existing nodes. Keep separate per-resolution and per-mode scores; never hide a regression with an aggregate score. No hardware changes, no UART requirement, no foreground GUI. Preserve GPIO41 timing and GPIO2 identify. Optical accuracy cannot be qualified without a target.

## Experiment procedure
1. Record source hash, firmware build, node IDs, active profiles, current health, hypothesis and exact plan before each round. Archive candidates; preserve the shared dirty worktree rather than using upstream git reset.
2. Establish a matched baseline on the same node, scene, resolution and image. Use 30-second exploratory windows, alternating baseline/candidate where feasible, then three 60-second paired repeats for promising changes. Final sustained qualification is at least 300 seconds plus transitions and loaded external timing.
3. Change one factor. Freeze evaluation code throughout a comparison. If a harness bug is found, version it and rerun both sides. No concurrent builds, OTA or unrelated hardware workloads during measurement.
4. Run exact detector oracle tests and native sensor-pattern checks before crediting throughput. Decodable JPEG alone is insufficient. Reject malformed geometry, wrong build/profile, repeated capture timestamps, resets, new recovery faults, lost control, detector overflow or failed cleanup. Preserve crash evidence before recovery. Existing retained faults must be explicitly documented, not erased to pass a gate.
5. Log all trials to results.tsv and retain the full raw result directory and background Cua screenshots. Use keep only after repeated valid improvement; preliminary passes are candidate. A failed integrity check is discard even if FPS is high. Offline estimates are not device speedups.
6. Restore the selected configuration after discarded experiments. OTA sequentially and verify uncertain uploads by health/build/slot before retrying. Missing nodes exclude fleet qualification, but allow explicitly labelled single-node experiments.

Preview delivery accounting: report whole-session transmitter oversize rejections,
unrecovered send failures, recovered sends and stale-frame drops alongside unique
received FPS and expired receiver assemblies. Passing health/geometry gates does
not mean loss-free delivery. Compare controls and candidates with the same
evaluator; report JPEG quality changes as a lossy preview tradeoff, not an exact
tracking optimization.

## Search order
Qualify conservative copy-path baseline; measure actual buffer depths and detector variants; investigate row/strip pipelining and compact exact threshold runs; compare fused 4-bit packing only with explicit accuracy criteria. Never promote direct raw DMA or shortened VGA JPEG timing without new image-integrity evidence. Compare PSRAM traffic, queue age, detector stage time and delivered FPS separately.

## Evidence
Canonical hardware harness: firmware/ftm_clocksync/tools/test_live_pipeline.py.
Plan runner: firmware/ftm_clocksync/tools/run_fps_plan.py.
Image checks: check_raw_sensor_matrix.py and check_udp_sensor_pattern.py.
Master narrative: docs/FPS_MAXIMIZATION_2026-09-09.md.
Results schema: timestamp, build_id, nodes, mode, resolution, status, evidence, description.
