# Pipeline optimization and implementation log - 8 September 2026

## Objective and measurement contract

Maximize useful, fresh multi-camera tracking observations while retaining exact geometry, bounded memory, responsive control/OTA and measurable timing. Node-to-Studio preview/video now uses UDP exclusively; the browser still reads the local Studio HTTP bridge. A browser cannot consume arbitrary UDP directly. No network TCP/USB image fallback is selected by Studio. Control and OTA are separate.

FPS means distinct source frames received, not browser redraws. The camera timestamp is a driver timestamp, not an optical exposure measurement. The scene has no calibration target. The analyzer currently fails USB reads; idle Logic screenshots document test state, not captured waveforms. Internal FTM fit residuals cannot establish end-to-end synchronization accuracy.

## References and decisions

- [Espressif camera implementation](https://github.com/espressif/esp32-camera/blob/master/sensors/ov5640.c) and [Zephyr OV5640 implementation](https://github.com/zephyrproject-rtos/zephyr/blob/main/drivers/video/ov5640.c): compare DVP PLL, timing and geometry, preserving the stock crop/scaling for larger Y8 modes. MIPI settings are not interchangeable with DVP.
- [Espressif camera FAQ](https://docs.espressif.com/projects/esp-faq/en/latest/application-solution/camera-application.html): respect the ESP32-S3 camera clock constraint. Candidate uses 35 MHz PCLK; the previously rejected direct-PSRAM-DMA path stays disabled.
- [esp32-camera guidance](https://github.com/espressif/esp32-camera): PSRAM traffic and Wi-Fi compete for resources. Use sensor JPEG for preview and exact Y8 for centroid processing; avoid transmitting large raw video by default.
- [RFC 8085](https://www.rfc-editor.org/info/rfc8085/): bound aggregate UDP load and avoid IP fragmentation. SCF1 uses 1,200-byte datagrams, four-datagram paced bursts, a 500 kB/s per-node ceiling, a latest pending frame and no retransmits. This is fixed pacing, not adaptive congestion control.
- [OpenCV connected-components algorithms](https://docs.opencv.org/doc/doxygen/html/d3/dc0/group__imgproc__shape.html): SAUF/BBDT/Spaghetti are alternatives, but the existing embedded run-length connected-components detector is already compact. Baseline larger-resolution capture was the dominant bottleneck; replacing it blindly would not remove that bottleneck.
- [Dataflow event-time model](https://www.vldb.org/pvldb/vol8/p1792-Akidau.pdf): bound observation groups and distinguish event time from processing time. The host fixes the grouping deadline now, but explicitly labels its arrival-time fallback; a valid common capture clock is still required for physical synchronization.

## Implemented candidate 5a2fa4c4c1f0571a

1. Larger Y8 modes retain geometry and use verified PLL readback for SCLK/PCLK 35 MHz. QVGA retains the previously qualified profile. SXGA tracking is now exposed. Sensor acquisition and detection continue through the existing two-buffer pipeline.
2. Free-running UDP JPEG supports QVGA, VGA, HD, SXGA and FHD. Exact QVGA Y8 is available over UDP for calibration at at most 5 FPS. Free-running frames carry tick=0 and no synchronized flag.
3. Capture releases its driver framebuffer after a bounded copy into two reusable sender buffers. The sender has one pending frame, paces small datagram batches and discards stale work after 500 ms. Receiver assemblies are bounded (three per stream, twelve total, 256 KiB/frame) and expire after 600 ms from the first fragment. Duplicate fragments cannot extend their lifetime. Partial images never publish.
4. Studio defaults and normalizes preview transport to UDP. Legacy saved preferences cannot select TCP or USB for image acquisition. JPEG geometry and raw length are validated; source/session and sequence gates remain active.
5. Host observation storage is bounded by rig size. A missing camera can no longer starve two-view reconstruction indefinitely. Frames outside the 20 ms grouping window cannot be triangulated together. Invalid, ill-conditioned and behind-camera intersections are rejected; Cholesky solves replace matrix inversions.
6. Kalman process noise scales with elapsed time; Joseph covariance updates preserve numerical stability. Missing-frame predictions update state time, avoiding repeated integration of the same interval.
7. Calibration loading happens once at session setup instead of repeatedly inside the UDP receive loop. Tracking selects the requested resolution and rejects ambiguous calibration files. Ambiguous multi-marker and uncorrected pixels are not silently interpreted as a calibrated single-marker ray. Host timing uses a monotonic clock and publishes its timing basis.

## Canary trials

All runs under `test-output/pipeline/`; node 1 only, no analyzer.

| Run | Workload | Received FPS | Outcome |
|---|---|---:|---|
| 20260908-220147-tracking | VGA Y8 | 17.27 | No reset; baseline 4.879 FPS |
| 20260908-220553-tracking | HD Y8 | 17.76 | No reset; baseline 5.028 FPS; scene detections changed |
| 20260908-220932-preview | QVGA JPEG UDP | 25.25 | 738 distinct frames, no request errors |
| 20260908-221030-preview | QVGA Y8 UDP | see raw report | Exact 76,800-byte payload; no request error/reset |
| 20260908-221153-tracking | FHD Y8 | 8.18 | No reset; baseline 2.336 FPS; wire detection timer saturates at 65,535 us |
| 20260908-221311-preview | FHD JPEG UDP | 0.61 | Completed without reset; see raw report |

Node 1's first JPEG and raw QVGA samples were uniformly dark. User was asked whether lighting/view changed; no optical-integrity conclusion follows from valid packet lengths alone. These rates are measured throughput, not qualified marker accuracy.

## Software regression evidence

`cargo test -p mocap-io --quiet`: 21 passed. Includes missed-camera progress, rejection of half-second-separated observations, invalid ray geometry and prediction invariance under subdivision of time.

`cargo test -p studio-server --quiet`: 41 passed. Includes reordered raw fragments, duplicates, ambiguous formats, false sync flags, oversized frames and unchanged assembly deadlines.

Public estimator audit now emits 178 estimates for 400 packets with one of three cameras missing (previously zero); stale and behind-camera pairs emit none (previously accepted); the simultaneous control remains correct.

## Remaining architectural work

A versioned observation contract carrying verified geometry/calibration identity, boot/clock epoch and mapped common capture timestamps is still needed. GPIO dequeue strobes do not measure sensor exposure. Full multi-marker association remains separate from the single-marker estimator. No accuracy or jitter improvement is claimed from these throughput changes. Adaptive UDP rate control and long-duration loaded recovery qualification remain future work; fixed pacing is intentionally bounded but cannot guarantee performance on every network.

Fleet qualification results are below.

## Completed four-node throughput matrix

Evidence index: `test-output/resolution-benchmark/20260908-221552/index.json`. Rates below use distinct received source frames. Follow-up QVGA/VGA tracking replaces the failed initial trials for rate comparison; failures remain part of reliability evidence.

| Workload | Resolution | Node 0 FPS | Node 1 FPS | Node 2 FPS | Node 3 FPS | Outcome |
|---|---|---:|---:|---:|---:|---|
| tracking | qvga | 53.43 | 48.38 | 47.78 | 52.52 | Node 3: reset/recovery during the run |
| tracking | vga | not measured | not measured | not measured | not measured | Node 0: no tracking packets; Node 1: no tracking packets; Node 2: no tracking packets; Node 3: no tracking packets |
| tracking | hd | 17.79 | 17.78 | 17.78 | 17.75 | transport/health pass |
| tracking | sxga | 6.63 | 6.63 | 6.61 | 6.63 | transport/health pass |
| tracking | fhd | 8.25 | 8.21 | 8.23 | 8.22 | transport/health pass |
| preview | qvga | 23.20 | 24.67 | 25.43 | 25.60 | transport/health pass |
| preview | vga | 10.32 | 10.97 | 11.09 | 11.15 | transport/health pass |
| preview | hd | 11.53 | 11.63 | 10.65 | 12.30 | transport/health pass |
| preview | sxga | 3.32 | 1.56 | 4.48 | 3.83 | transport/health pass |
| preview | fhd | 2.12 | 0.64 | 3.53 | 2.02 | transport/health pass |
| preview | qvga | 18.99 | 22.08 | 22.63 | 23.62 | transport/health pass |
| tracking | qvga | 52.98 | 52.61 | 51.60 | 53.51 | transport/health pass |
| tracking | vga | 17.27 | 17.25 | 17.21 | 17.27 | transport/health pass |
| Raw Y8 UDP preview | qvga | 3.46 | 2.77 | 3.57 | 4.24 | transport/health pass |

The QVGA end-of-run JPEG samples remained uniformly dark. FHD decoded but showed substantial dark noise/banding. Packet integrity alone is insufficient to accept optical image quality. The sensor-pattern diagnostic below isolates the data path.

All four-node tracking comparisons are scene-dependent throughput measurements. FHD wire `detection_us` saturates at 65,535 us; the command `cam stats` retains full timing. No 3D accuracy was evaluated.


## Sensor-pattern diagnostic

Diagnostic-only firmware `fdb0d3b4ab514a2d` adds volatile `cam pattern on|off` while a camera is active. It does not change the measured capture, PLL or UDP settings. The helper `tools/check_udp_sensor_pattern.py` initializes a UDP session, captures sensor-generated bars, disables the pattern, captures the optical image and stops the session in a finally block.

Node 1 JPEG diagnostic `20260908-222937-sensor-pattern`: recognizable eight-band sensor bars decoded at 320x240, luminance range 0..255, standard deviation 91.70. Pattern-off returned uniform level 6. Thus this test verifies the sensor-generated JPEG-to-UDP-to-decoder path; it does not identify whether the dark optical image is caused by scene/lighting, exposure or sensor configuration. Do not substitute this test for an IR-target accuracy trial. No hardware change was requested. The pattern was explicitly disabled and preview stopped.


Raw QVGA diagnostic `20260908-223007-sensor-pattern` also passed: exact 76,800-byte Y8, visible intensity bands, range 4..255 and standard deviation 97.72. Pattern-off returned uniform level 4. Both JPEG and Y8 retain real sensor pattern content through UDP. The diagnostic was turned off after each check.

To repeat the software-only path check from the repository root, use the test Python environment with `firmware/ftm_clocksync/tools/check_udp_sensor_pattern.py --node 1` (add `--gray` for Y8). To repeat the whole exposed-resolution matrix, run `firmware/ftm_clocksync/tools/benchmark_resolutions.py` with the same environment. No analyzer measurement is claimed by these throughput-only commands.


## Final state at 22:33

All four nodes verified on `fdb0d3b4ab514a2d`, mode OFF, GPIO41 strobe / GPIO2 identify; Studio release embeds the same image and its frontend defaults to UDP. UART watcher pin also matches. Final preflight `test-output/timing-preflight/20260908-223331-958087` passed with all pulse clocks ready and no software errors. This was after OTA restarts; it does not establish that the earlier long-uptime clock-readiness loss is fixed.

Final builds: ESP-IDF firmware passed size/link checks; Studio release succeeded; frontend `pnpm build` succeeded (existing large-chunk advisory remains). Rust suites passed 21 mocap-io + 41 server tests. Python benchmark helpers compile, and the UDP pattern helper ran successfully for JPEG and Y8. Source whitespace checks passed for changed implementation files. Post-fix public estimator audit is saved as `test-output/architecture-audit-after-20260908.json`.

Final OTA evidence: node 1 `ota-fleet/1788881297417992300`; nodes 0/2/3 `ota-fleet/1788881474402659900`. Sensor diagnostics are off. No UART, rewiring, foreground GUI operation, or TCP image fallback was required. Tests use Cua Driver background screenshots stored alongside each run.
