# ESP32 S3 camera firmware

Reviewed 5 September 2026 against `c67ae5c`. One image supports runtime node IDs, a designated FTM responder, camera preview, native-Y8 centroid detection, IRP1 telemetry and USB CDC/UVC. The 8 August two-board FTM milestone is historical; this project is no longer a clock-only implementation.

## Network roles

Nodes join the Windows/server-managed hotspot for control and camera data. Set a unique `node_id` on every board. Set `ftm_role 1` on the designated responder and `ftm_role 0` on initiators, then restart as instructed by the console. The responder remains joined to the hotspot and also provides the FTM responder interface. Initiators range against its announced BSSID. The PC relays MLAN and collects data; ordinary hotspot support alone does not make the PC a validated FTM responder.

Lowest-ID election is no longer the implemented role-selection rule. Configure exactly one responder and record its node ID/BSSID. In the 5 September discovery, nodes 0 and 1 were initiators and node 2 was RESPONDER; this is a three-node setup, not four-node validation.

## Modes and clock domains

The 8 September dedicated-output configuration uses **GPIO41 for timing strobes**
and **GPIO2 for the identify LED**. `mode` reports both configured pins. `identify`
blinks GPIO2 without changing the GPIO41 timing mode. Verify the live build/pin
response before moving probes; earlier builds used GPIO2 for both functions.
See [measurement evidence and wiring](../../docs/TIMESYNC_MEASUREMENT_2026-09-08.md).
The corrected 1HZ test uses the Wi-Fi MAC clock domain: responder node 2 emits
the reference second and initiators map it with their FTM fit. `mode` reports
`clock_ready` and `reference`; an invalid initiator model is distinct from a
ready responder reference. Measure all four pins to include reference jitter.

The firmware-only experiment commands are `timing config BACKEND SOURCE`
(while mode is OFF), `mode 1hz --nomesh`, `mode off --nomesh`, then `timing dump`.
Backends: `task`, `high`, `esp`, `gpt`, `gptpair`, `mcpwm` (default).
Sources: `ftm` (default), `frozen` (holdover experiment), `tsf` (hotspot clock
comparison, not FTM validation), `mac` (unsynchronized negative control).
Settings are volatile. The epoch repair extends 48-bit FTM timestamps using
a fresh coarse responder MAC epoch; this avoids the 281.475-second rollover
phase bug. The coarse packet does not supply fine synchronization.
See [experiment log](../../docs/TIMESYNC_EXPERIMENT_LOG_2026-09-08.md) and
[complete method inventory](../../docs/TIMESYNC_METHOD_RESULTS_2026-09-08.md).

| Mode/path | Timing and data |
|---|---|
| `mode live 0` | Free-running native-Y8 capture, RLE centroids, UDP IRP1. This is what Studio Tracking currently starts. |
| `mode live <fps>` with nonzero cadence | FTM-model-gated slot scheduler, FREX software trigger and local framebuffer timestamp. Requires a valid model; responder self-clock behavior needs validation. |
| Frame and UDP synchronized previews | FREX triggered on hotspot STA TSF cadence in `sync_capture.c`. Preview metadata reports TSF-domain tick/capture estimates. |
| `mode 1hz` (alias `mode timesync`) | Model-gated strobe pulse for external measurement. The console accepts both names; Studio provides the timesync control. |
| USB UVC | Composite camera plus CDC console. Available formats/resolutions are constrained by descriptors and firmware profile validation. |
| `mode off` | Stop the active camera/test path. Use `--nomesh` for one-node commands. |

Use the [current status](../../docs/CURRENT_STATUS.md) and [known issues](../../docs/KNOWN_ISSUES.md) when interpreting these modes. Preview synchronization is not a validation of the live path.

## Build

Build outside OneDrive. From this directory, run `tools\build_flash.bat build` under `cmd.exe`. The helper sources `tools\ftmcs_env.bat` if needed, applies managed-component patches idempotently, and builds `build-perf` with Ninja using one job. It does not flash unless the first argument is `flash`.

The environment helper names `C:\tmp\esp-idf-5.5.1`; during this audit that checkout reported **IDF 5.5.5**. The directory name is not reliable version evidence. Record `idf.py --version`, the IDF revision, toolchain version, sdkconfig and application binary hash for a result. The old 5.3 instructions describe the August milestone.

Example explicit flash command, only when a new image is intended: `tools\build_flash.bat flash COM12 COM7 COM13`. Port numbers are session-specific. The normal helper and refreshed Studio UART bundle both use `build-perf`. Rebuild Studio after rebuilding firmware; old executables still embed stale build-lan artifacts. The [8 September OTA repair](../../docs/OTA_REPAIR_2026-09-08.md) requires a one-time UART installation on boards with the crashing older receiver. Check the bundle and application identity before using UART or OTA.

## Timing interpretation

The affine model fits FTM pairs `(T2, T1 + RTT/2)` in picoseconds. A small residual shows consistency of the fitted samples; it is not an independent clock-error or exposure-skew measurement. The mapping between FTM local timestamps and `esp_timer` must be validated before applying the fit to that timer for a thesis claim.

The camera driver's framebuffer timestamp is assigned from `esp_timer_get_time()` in `cam_start_frame` after the low-level start/VSYNC calls. It is a software capture timestamp. Its relationship to optical exposure start/midpoint and rolling-shutter row timing needs measurement. FREX-command GPIO edges also do not, by themselves, measure optical exposure.

IRP1 carries node-local `capture_us`, bounded stage durations, model revision/uncertainty, boot nonce and centroid coordinates. It does not currently carry a globally mapped timestamp or the full clock transform. See `main/centroid_packet.h` for authoritative offsets. The legacy Python viewer still accepts obsolete short-v1/v2 layouts and is not the current 34-byte-v1 decoder.

## Verification and known limitations

Run the software checks listed in [TESTING](../../docs/TESTING.md). `tools/frame_sync_test.py` consumes an older `T` JPEG stream and must not be assumed compatible with native-Y8 or SCF1. `tools/usb_sync_test.py` needs serial frame logging enabled and non-conflicting port ownership. `tools/analyze_timesync.py` needs a real logic-analyzer export; generating a report without edges is not a passing synchronization test.

No logic analyzer was available during the audit. Three nodes were discovered, but control/stream failures prevented their integration suites from establishing throughput or synchronized exposure. A fresh firmware build does not qualify the flashed hardware.

The MLAN firmware currently emits `0xff` in byte 9 while the Rust relay requires sender ID for announcements. This protocol mismatch remains unresolved; see the [protocol contract](../../docs/MOCAP_LAN_PROTOCOL.md).

## Loaded pipeline and recovery experiment (8 September)

`timing monitor on` starts the configured 1 Hz clock output on GPIO41 while
LIVE tracking continues; `timing monitor off` restores frame-grab pulses.
This measures clock-output timing under detection load, not optical exposure
alignment. Start camera mode before enabling the monitor.

Run from the repository root on the current experiment laptop:

```powershell
& ./test-output/saleae-automation-env/Scripts/python.exe firmware/ftm_clocksync/tools/test_live_pipeline.py --mode tracking --seconds 60 --monitor --nodes 0 1 2 3
```

Studio must be running on port 3001 and Logic automation on 10430. The script
records MCAP, raw analyzer data when capture succeeds, health before/after,
statistics and background Cua screenshots under `test-output/pipeline/`.
`--sample-rate` defaults to 16000000; record any fallback explicitly. An analyzer
ReadTimeout is a failed measurement, never a zero-error clock result.
For image preview use `--mode preview --transport udp --seconds 30` without
`--monitor`. Analyze a saved run with `tools/summarize_live_pipeline.py RUN_DIR`
using the same Python environment.

`recovery status` and HTTP `/health` expose retained fault/count, reset reason
and safe-boot state. Guarded stalls restart into OFF; recovery does not silently
resume a failed stream. `recovery test stall` intentionally reboots a node;
`recovery test cancel` checks that cancelling a deadline prevents a reset.
Faults: 1 command connection, 2 mode transition, 3 camera stream, 4 injected stall,
5 uncapped live capture stalled, 6 control probe. RTC evidence survives software
reboot but not power loss. Keep socket capacity at least the tested configuration:
preview and the loopback probe exceed the old ten-socket budget.

See [loaded pipeline evidence and limitations](../../docs/PIPELINE_TIMESYNC_2026-09-08.md)
for actual results. Earlier audit limitations above refer to the earlier audit,
not the subsequently attached logic analyzer.


Tracking throughput profile: `sdkconfig.tracking-fast-copy.defaults` records
the selected 87.5 MHz sensor / 35 MHz pixel clock and camera core-1 settings
with validated CPU frame copy (direct PSRAM DMA disabled). The installed
`a12710b93010e136` firmware measured 51.0â€“53.5 FPS across four nodes; paired
node-1 improvement was 5.3%. See the [FPS experiment log](../../docs/TRACKING_FPS_2026-09-08.md)
for reproduction settings and qualification limits. The older direct-DMA
experiment profile is rejected and must not be used as the validated profile.

The [9 September FPS experiment log](../../docs/FPS_MAXIMIZATION_2026-09-09.md)
records newer candidates, including rejected sensor timings. To run the complete
four-node, five-resolution tracking and UDP preview matrix from this repository
root with the existing environment:

```powershell
.\test-output\saleae-automation-env\Scripts\python.exe firmware/ftm_clocksync/tools/run_fps_plan.py firmware/ftm_clocksync/tools/fps_qualification_plan.json
```

This command changes active camera modes and stops at the first failed gate. It
does not flash firmware. It records the installed identity, validates every
preview JPEG, measures distinct source frames and capture timestamps, and saves
background Cua screenshots. The plan omits analyzer capture, so its FPS results
alone do not qualify clock jitter. Add a separate `test_live_pipeline.py` run
with `--monitor --sample-rate 24000000 --analyzer-seconds 5` for physical timing;
the requested sample rate must be accepted by the connected analyzer.

Diagnostic builds can retain a panic in the existing 64 KiB `coredump`
partition. Retrieve it without UART using
`python firmware/ftm_clocksync/tools/fetch_node_crash.py --node 2` from the
repository root. The helper uses the local OTA credential without printing it;
unauthenticated `/crash` requests are refused. Downloads do not erase the dump.
Decode with IDF's `esp-coredump --chip esp32s3 info_corefile -t raw -c DUMP.bin
MATCHING.elf`, using the immutable ELF for the crashed image. A stored dump may
predate the running firmware. The four-task limit and lack of whole-heap capture
bound diagnostic storage; a missing/truncated dump is not evidence of no crash.


### September 9 candidate qualification

The saved four-node plan below is a historical `360aff5add6c74d5` plan, not the current canary. Consult `docs/CURRENT_STATUS.md` before flashing or running it. The qualification plan pins its expected health build ID and explicitly restores all tested volatile settings; edit the ID only after building and archiving a replacement. Run from the repository root with the test Python environment:

```powershell
.\test-output\saleae-automation-env\Scripts\python.exe firmware/ftm_clocksync/tools/run_fps_plan.py firmware/ftm_clocksync/tools/fps_qualification_plan.json
```

This requires all four nodes online on the pinned firmware and Studio running. It stops at the first failed trial and retains evidence. It does not flash nodes. Run `check_raw_sensor_matrix.py --nodes 0 1 2 3 --raw-dma off --perf on` before throughput qualification to check native image integrity at every resolution. `cam framecheck <qvga|vga|hd|sxga|fhd>` owns the camera exclusively, checks sensor-bar consistency, and shuts capture down afterward. A decodable JPEG alone is insufficient proof of correct image contents; use `check_udp_sensor_pattern.py` for JPEG profiles too.

Direct raw DMA and shortened VGA JPEG line timing remain experimental and were rejected by image-content checks. Keep `cam rawdma off` and `cam jpeghts 0` for the selected profiles. Fleet OTA runs sequentially to reduce simultaneous activity. After an interrupted upload, read health/build/slot before retrying. A brownout is distinct from a watchdog or memory fault; software qualification does not prove power stability.


### Automatic tracking profile candidate (not yet fleet-qualified)

The next canary selects the internal raw DMA ring from incoming dimensions:
64 KiB for VGA and 32 KiB for other resolutions, preserving EOF chunk size.
`cam rawring 0` selects this policy; `32`, `48`, and `64` retain explicit
volatile controls. `cam rawclock 0` selects VGA VCO400 and larger-mode VCO560.
QVGA starts with divider8 (100 MHz sensor clock / 25 MHz output clock);
`cam qdiv 0` retains the earlier 87.5/35 MHz comparison profile.
All tuning commands require capture OFF. JPEG preview keeps its existing UDP
path, timing and buffering. Current deployment and qualification evidence are
recorded in `docs/CURRENT_STATUS.md` and the dated FPS log.


### Volatile radio-power stability experiment

Build442f adds `cam radiopower <8..84>` while modeOFF; values are quarter-dBm and the Wi-Fi driver maps them to supported levels. `cam radiopower 52` selects13dBm; `cam stats` reports actual power and RSSI. The firmware does not persist or automatically lower RF power. Performance and timing qualification must record the actual setting. After a brownout, automatic camera boot modes are held OFF; explicit host commands remain available. This holds the load after a reset and does not prevent the voltage event itself.
