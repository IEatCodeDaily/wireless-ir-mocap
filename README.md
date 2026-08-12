# wireless-ir-mocap

Fully Wireless Asynchronous Infrared Multi-Camera Tracking Using Wi-Fi FTM-Assisted Clock Synchronization — firmware + PC studio for an ESP32-S3 based IR mocap system (thesis project).

> Status (Aug 2026): in progress. Composite CDC+UVC on USB OTG verified enumerating; sub-ms FTM clock sync + on-node RLE centroid detection working on hardware.

## Repository layout

| Path | What |
|---|---|
| `firmware/ftm_clocksync/` | Unified ESP32-S3 firmware image (one binary, runtime role via `node_id` in NVS). Wi-Fi FTM clock sync, ESP-NOW config mesh, on-node RLE centroid detector, FREX Mode 2 hardware-synced exposure, and a **composite CDC+UVC** USB OTG device (UVC webcam + CDC serial console on one cable). |
| `mocap/` | PC studio: IR tracking pipeline, intrinsic/extrinsic calibration, multi-camera solver, and the `studio` web backend/frontend. |

The `simulation/` (Blender synthetic scenes + datasets) and `experiments/outputs/` (generated results) are kept locally but are gitignored — this repo holds code only.

## Firmware highlights

- **Wi-Fi FTM** raw T1–T4 timestamps → affine clock model (`hub = a·node + b`) fit by least-squares over a sliding window; ~2–5 ns residuals across nodes.
- **Modes** (one strobe GPIO, runtime via `mode`): `live` (on-node centroid extraction → IRP1 UDP), `frame` (synced JPEG streaming via FREX Mode 2), `1hz` (validation pulse), `uvc` (composite USB webcam + CDC console), `off`.
- **Composite CDC+UVC**: one USB OTG cable carries UVC video (OpenCV-visible) **and** a CDC ACM serial console that mirrors the full `esp_console` command registry. Flashing works over the same port via ROM download (BOOT+RESET).
- Build with ESP-IDF v5.5.x. Key config (in `sdkconfig.defaults`): `CONFIG_USJ_ENABLE_USB_SERIAL_JTAG=n` (frees the shared PHY for USB OTG), VGA MJPEG UVC.

## PC studio highlights

- Python (Poetry/uv) backend: camera discovery (serial + Wi-Fi), telemetry ingestion, intrinsic/extrinsic calibration, multi-view IR tracking.
- Web frontend under `mocap/studio/`.

## Clone & build

```bash
git clone https://github.com/IEatCodeDaily/wireless-ir-mocap.git
cd wireless-ir-mocap/firmware/ftm_clocksync
idf.py set-target esp32s3
idf.py build
```

See `firmware/ftm_clocksync/README.md` for flashing, node-id assignment, and the command console.
