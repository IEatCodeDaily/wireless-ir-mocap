# Test coverage and reproduction

Reviewed 5 September 2026 against `c67ae5c` plus the compatibility repairs described below. Overall status is **not green**. The detailed evidence is retained outside the code checkout at `E:/OneDrive/College/Thesis v2/experiments/audit/2026-09-05`; each executed job has its command, working directory, exit code, duration and log. The thesis detailed-verification report contains the research evaluation.

| Check | Result and interpretation |
|---|---|
| Rust `cargo test --workspace --all-targets --offline` | **55 passed:** 17 I/O, 37 server, 1 Tauri. Local OpenCV/LLVM DLL environment required. |
| Python `pytest tests` | **43 passed, 1 failed.** New simple-marker detector regression returns 8 detections instead of 2. |
| Standalone triangulation regression | Passed; same regression also included in pytest. Do not double-count. |
| JS end-to-end metrics unit tests | **4 passed.** Coverage/delivery/sequence accounting fixtures only. |
| Python centroid viewer unit tests | **3 passed**, but the separate current-firmware fixture fails. Legacy tests do not establish interoperability. |
| Current IRP1 viewer compatibility probe | **Failed:** 34-byte version-1 header rejected. |
| Additional actual-source Rust audit probes | **3 failed:** 500 ms stale rays accepted; missing-camera fallback stalls; firmware MLAN announcement rejected. |
| Frontend production build | Passed TypeScript and Vite; large output-chunk warning remains. |
| Frontend lint script | Passed; the script is `tsc --noEmit`, not a separate lint engine. |
| ESP-IDF firmware build | Passed full build, then archived incremental verification. IDF reports 5.5.5; app 1,032,016 bytes, 75% partition space free. No flashing performed. |
| Tracking hardware end-to-end, 30 seconds / requested 30 FPS | **Failed:** serial access denied and Wi-Fi command timeout. Recording finalized with zero observations. Requested cadence is not achieved cadence. |
| UDP camera end-to-end | **Failed:** repeated frame-read timeouts during warm-up. No valid throughput result. |
| Camera profile matrix, 14 profiles × 3 rounds | **33 failures; 9 passes are expected HD rejections.** No successful image-stream profile was demonstrated. |
| Legacy USB frame-sync reader, three ports / 10 seconds | Inconclusive: zero frames, prints “need at least 2 nodes,” exits 0. Nodes were not armed into the legacy FS-log mode. This is a reader/connectivity attempt, not a synchronized trial. |
| Legacy TCP frame-sync reader, three IPs / requested 10 frames | Inconclusive: all connections time out, zero frames, exits 0. No skew measurement. |
| Legacy crossmatch and Kalman simulation entry points | Both fail importing removed `mocap_studio`. |
| Historical calibration website tests | **2 failed:** missing generated server and removed preview component. |
| Saved algorithm comparison integrity | **6/6 SHA-256 hashes match.** Confirms file integrity, not a fresh full benchmark reproduction. |
| Electrical/optical synchronization and physical accuracy | Not completed: no logic analyzer, no usable capture/calibrated reference dataset. Fourth camera unavailable. |


## Repeat supported software checks

From `mocap/studio`, run `cargo test --workspace --all-targets --offline`. The tested Windows installation needs the stable Rust toolchain, LLVM and OpenCV DLL directories on PATH and these bindings:

```powershell
$env:OPENCV_DIR='C:/tools/opencv/build/x64/vc16'
$env:OPENCV_LINK_LIBS='opencv_world4130'
$env:OPENCV_LINK_PATHS='C:/tools/opencv/build/x64/vc16/lib'
$env:OPENCV_INCLUDE_PATHS='C:/tools/opencv/build/include'
$env:LIBCLANG_PATH='C:/Program Files/LLVM/bin'
$env:PATH='C:/Users/raisa/.rustup/toolchains/stable-x86_64-pc-windows-msvc/bin;C:/Program Files/LLVM/bin;C:/tools/opencv/build/x64/vc16/bin;'+$env:PATH
cargo test --workspace --all-targets --offline
node --test tools/e2e-metrics.test.mjs
```

From `mocap/studio/frontend`, run `pnpm build` and `pnpm lint`. From `firmware/ftm_clocksync`, run `tools\build_flash.bat build`. Building does not flash boards, and the `build-perf` result is not automatically the `build-lan` image embedded by Studio.

The existing Python virtual environment is WSL/Linux. From the WSL `mocap` directory, run:

```sh
MPLBACKEND=Agg PYTHONPATH=. .venv/bin/python -m pytest tests -ra
MPLBACKEND=Agg PYTHONPATH=. .venv/bin/python tests/test_triangulation_noneguard.py
```

Pytest 9.1.1 was installed into that existing environment to run the full suite. From firmware `tools`, run Python `-m unittest -v test_centroid_viewer`. The durable audit runner and probes live with the thesis evidence; edit their machine-specific paths for another checkout. Actual subprocess exit codes, rather than the runner's own exit status, determine pass/fail.

## Changes needed to execute the existing suites

- Corrected pytest import path to the actual package root.
- Replaced obsolete `core` imports and empty camera/reconstruction tests with meaningful current-API cases.
- Updated extrinsic fixtures from old `rotation,position` to current `R,t` fields.
- Made the triangulation none-guard regression discoverable by pytest.
- Updated the Tauri recording call sites and return type to the current MCAP record/status API.

These repairs restored collection/build coverage. They do not fix the temporal estimator, protocol or detector failures. Before-repair Python and Rust logs are retained alongside the final logs.

## Hardware and scope

The audited server was the already running release executable, whose SHA-256 is retained in `artifact-hashes.json`. It was not replaced with the newly tested debug build. Installed board firmware identity was not independently matched to the new build. Three discovered IDs were 0 (COM12), 1 (COM7), and responder 2 (COM13). The final API snapshot reports tracking stopped, all cameras stopped, and zero recorded observations.

The three current Studio end-to-end scripts were run. The two old synchronization readers were also attempted but cannot certify success from their exit codes: they return zero with no frames. No timing instrument was available, so electrical or optical skew was not measured. A retained 1,908-byte MCAP has valid outer record framing and a finalized footer; it is an empty failed-run artifact, not a successful capture.

This inventory covers first-party test entry points discovered in the code and thesis projects, plus firmware compilation. Vendored TinyUSB tests under `test-output`, managed-component/dependency test suites, interactive indefinite viewers, destructive flash/OTA trials, and complete historical Blender/Monte Carlo reruns are outside this execution pass. Their absence must not be described as “every possible test passed.” Human-assisted calibration and physical measurement remain explicit completion gates.
