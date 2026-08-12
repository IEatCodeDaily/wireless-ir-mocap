# Mocap Studio Backend

Node management & calibration server for the ESP32-S3 indoor infrared mocap system.

Talks to ESP32-S3 camera nodes over their USB-serial console (control plane) and
their TCP JPEG stream on port 8080 (data plane). Exposes a REST + WebSocket API
consumed by the Next.js frontend in `../frontend`.

## Run (dev)

```bash
uv run uvicorn mocap_studio.main:app --reload --port 8000
```
