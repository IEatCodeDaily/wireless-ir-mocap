# wireless-ir-mocap

Wireless IR multi-camera motion capture: ESP32-S3 + OV5640 camera nodes with Wi-Fi FTM clock sync, synchronized frame capture, and a Rust PC studio (thesis project).

> Status (Sep 2026): protocol v1 — firmware + IRP telemetry both v1, MLAN (UDP) coordination replacing ESP-NOW, standalone Rust studio server. Verified on hardware 2026-08-27 (3 nodes UART-flashed, 47 backend tests green).

## Repository layout

| Path | What |
|---|---|
| `firmware/ftm_clocksync/` | Unified ESP32-S3 firmware image (one binary, runtime role via `node_id` in NVS). Wi-Fi FTM clock sync, MLAN UDP coordination (protocol doc: `docs/MOCAP_LAN_PROTOCOL.md`), on-node RLE centroid detector, FREX Mode 2 synchronized exposure, composite CDC+UVC USB OTG, OTA server (token-authenticated). |
| `mocap/` | Offline IR tracking pipeline + experiments (Python: `irtracking/`, `scripts`, `tests`). |
| `mocap/studio/` | PC studio: standalone Rust HTTP server (`server/`, port 3001: REST + WebSocket + static frontend + MLAN relay), `crates/mocap-io/` (IRP1 parser, node registry, serial/network sessions, MCAP recording), Vite + React frontend, Tauri desktop shell. |

The `simulation/` (Blender synthetic scenes + datasets) and `experiments/outputs/` (generated results) are kept locally but are gitignored — this repo holds code only.

## Firmware highlights

- **Wi-Fi FTM** raw T1–T4 timestamps → affine clock model (`hub = a·node + b`) fit by robust least-squares (MAD LOS filter) over a sliding window; ~2–5 ns residuals across nodes.
- **Modes** (one strobe GPIO, runtime via `mode`, broadcast fleet-wide over MLAN): `live` (on-node centroid extraction → IRP1 UDP), `frame`/`udp` (synchronized capture via FREX Mode 2, TCP gray or UDP MJPEG), `timesync` (1 Hz validation pulse), `uvc` (composite USB webcam + CDC console), `off`.
- **Composite CDC+UVC**: one USB OTG cable carries UVC video (OpenCV-visible) **and** a CDC ACM serial console mirroring the full `esp_console` registry. Flashing works over the same port via ROM download (BOOT+RESET).
- Build with ESP-IDF v5.3.x. See `firmware/ftm_clocksync/README.md`.

## PC studio highlights

- **Standalone server** (`cargo build -p studio-server`, run `launch-studio.ps1`): serves the API + frontend on `http://127.0.0.1:3001`, relays MLAN coordination, receives IRP1 centroids (UDP 7777), records MCAP sessions with loss accounting, flashes UART + OTA.
- **Frontend** (`mocap/studio/frontend`, pnpm): Nodes / Tracking / Camera / Intrinsic / Extrinsic / Pattern / Firmware pages.
- **Offline pipeline** (Python, Poetry, `mocap/`): association, triangulation, multirate fusion, benchmarks.

## Clone & build

```bash
git clone https://github.com/IEatCodeDaily/wireless-ir-mocap.git
cd wireless-ir-mocap

# firmware
cd firmware/ftm_clocksync && idf.py set-target esp32s3 && idf.py build

# studio server (Windows target for launch-studio.ps1)
cd mocap/studio && cargo build -p studio-server

# frontend (Windows toolchain required: node_modules holds Windows rollup natives)
cd frontend && pnpm install && pnpm build
```

See `firmware/ftm_clocksync/README.md` for flashing, node-id assignment, and the command console; `docs/MOCAP_LAN_PROTOCOL.md` for the coordination protocol.
