# Wireless IR motion capture

ESP32-S3 + OV5640 camera nodes, Wi-Fi FTM clock modeling, FREX capture, native centroid detection, and a Rust/React Studio. This is an experimental thesis system. Sub-millisecond **exposure** synchronization, end-to-end latency, physical 3D accuracy and live rigid-body pose are not yet established.

Reviewed 5 September 2026 against revision `c67ae5c` plus the audit compatibility fixes. Start with [current status](docs/CURRENT_STATUS.md), [test results and commands](docs/TESTING.md), and [known issues](docs/KNOWN_ISSUES.md).

## Layout

| Directory | Purpose |
|---|---|
| `firmware/ftm_clocksync/` | Unified ESP-IDF firmware; runtime node ID and designated `ftm_role` responder; native Y8 detection and IRP1 telemetry; separate synchronized preview paths. |
| `mocap/irtracking/`, `mocap/scripts/`, `mocap/tests/` | Offline Python tracking and simulation experiments. |
| `mocap/studio/server/` | Standalone Rust HTTP/WebSocket server, calibration subprocesses and device control. |
| `mocap/studio/crates/mocap-io/` | Parsing, discovery, recording and single-marker reconstruction. |
| `mocap/studio/frontend/` | React/Vite frontend served by the standalone server. |
| `mocap/studio/src-tauri/` | Optional desktop prototype; compiles after recording API repair, but is not the supported browser-runtime path. |

The thesis notes, heavy simulation scenes and historical result corpus remain in `E:/OneDrive/College/Thesis v2`. They are not reproduced by cloning this code repository. Code builds belong on `E:/Projects/wireless-ir-mocap`, outside OneDrive.

## Start Studio

**Desktop app (one exe, UI included):** `powershell -ExecutionPolicy Bypass -File mocap\\studio\\package-portable.ps1` produces `mocap/studio/target/portable/mocap-studio-windows.zip`. Unzip anywhere and run `mocap-studio.exe` for the Tauri desktop app, or `mocap-studio.exe --headless` for just the web server on http://127.0.0.1:3001. The package ships no calibration: calibrate each rig on site (intrinsics already stored on a camera are adopted automatically). Headless-only builds (Linux/Pi/Jetson): `cargo build -p studio-server --no-default-features`.

From `mocap/studio/frontend`, run `pnpm install --frozen-lockfile` and `pnpm build`. From `mocap/studio`, run `cargo build -p studio-server`, then run the resulting `target/debug/studio-server.exe`. Open `http://127.0.0.1:3001`.

For frontend development, run `pnpm dev` in `frontend`; port 3002 proxies API and WebSocket requests to the server on 3001. No FastAPI backend is used. Intrinsic/extrinsic solves still require Python with NumPy and OpenCV; set `MOCAP_PYTHON` to that interpreter if `python` does not resolve correctly.

`launch-studio.ps1` manages Windows Mobile Hotspot and replaces an existing Studio instance. It prefers a release binary when one exists, so a new debug build does not automatically become the running server. Check the executable path and hash when collecting evidence.

The server UART bundle now embeds `firmware/ftm_clocksync/build-perf`, matching the firmware helper. Rebuild Studio after firmware changes and verify bundle identity before any flash. Older Studio executables still embed the stale build-lan image. See [the 8 September OTA repair](docs/OTA_REPAIR_2026-09-08.md). See the [firmware guide](firmware/ftm_clocksync/README.md).

## Actual timing behavior

Studio Tracking starts `mode live 0 --nomesh`: free-running native-Y8 capture. Paced `mode live <fps>` has an FTM-model scheduler, while frame/UDP previews use hotspot TSF. IRP1 `capture_us` is node-local; the live Rust estimator currently groups by host receipt time and takes only the first marker. These are implementation limits, not validated synchronized multi-marker tracking. [Details](docs/KNOWN_ISSUES.md).

## Verification

The 5 September audit exercised Rust workspace tests, the complete Python test directory, JavaScript metrics tests, frontend builds, firmware tools, firmware compilation and available three-node hardware suites. It found both passing checks and unresolved failures. Consult the dated [test ledger](docs/TESTING.md) before making performance claims. Historical FTM fit residuals are not exposure-skew measurements.

Latest measured work: [pipeline optimization and UDP implementation](docs/PIPELINE_OPTIMIZATION_2026-09-08.md), [resolution baseline](docs/RESOLUTION_BENCHMARK_2026-09-08.md), and [architecture review](docs/ARCHITECTURE_REVIEW_2026-09-08.md).
