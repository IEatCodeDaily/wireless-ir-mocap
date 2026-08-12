"""main.py — FastAPI app for Mocap Studio.

Lifespan starts the node registry poll loop and wires its change callback
to broadcast over the websocket hub. REST routes expose node actions; the
/ws endpoint streams live updates to the frontend.

Run (dev):
  uv run uvicorn mocap_studio.main:app --reload --port 8000
"""
from __future__ import annotations

import asyncio
import logging
from contextlib import asynccontextmanager

from fastapi import FastAPI, HTTPException, WebSocket, WebSocketDisconnect
from fastapi.middleware.cors import CORSMiddleware

from .node_registry import NodeRegistry
from .node_discovery import DiscoveryService
from .telemetry import TelemetryListener
from .ws import hub
from . import config_io
from . import intrinsic
from . import extrinsic
from .tracking import engine as tracking_engine
from .playback import engine as playback_engine
from .recording import CSVRecorder, RerunRecorder, ensure_recording_dir

logging.basicConfig(
    level=logging.INFO,
    format="%(asctime)s %(levelname)-7s %(name)s: %(message)s",
)
logger = logging.getLogger("mocap_studio")

registry = NodeRegistry()
telemetry = TelemetryListener()
discovery = DiscoveryService(on_discovered=registry.merge_discovered)


@asynccontextmanager
async def lifespan(app: FastAPI):
    # Wire registry changes -> websocket broadcast.
    registry.set_change_callback(hub.send_nodes)
    await registry.start()
    await telemetry.start()
    await discovery.start()
    logger.info("mocap studio backend up")
    try:
        yield
    finally:
        await discovery.stop()
        await telemetry.stop()
        await registry.stop()
        logger.info("mocap studio backend down")


app = FastAPI(title="Mocap Studio", version="0.1.0", lifespan=lifespan)

# Next.js dev server runs on :3000; allow it.
app.add_middleware(
    CORSMiddleware,
    allow_origins=["http://localhost:3000", "http://127.0.0.1:3000"],
    allow_credentials=True,
    allow_methods=["*"],
    allow_headers=["*"],
)


# ---- node IP resolution ---------------------------------------------------
# Nodes join the PC's Wi-Fi AP and appear in the ARP table by their ESP MAC.
# We map USB serial port -> MAC -> IP so the calibration/preview endpoints
# know where to connect for the TCP stream.

import subprocess
import re as _re

def _arp_table() -> dict[str, str]:
    """Return {mac_lower: ip} from the system ARP table."""
    try:
        out = subprocess.check_output(["arp", "-a"], text=True, timeout=5)
    except Exception:
        return {}
    table: dict[str, str] = {}
    # Lines like: "192.168.137.250   e0-72-a1-d3-7c-f4    static"
    for m in _re.finditer(r"(\d+\.\d+\.\d+\.\d+)\s+([0-9a-fA-F]{2}[-:][0-9a-fA-F]{2}[-:][0-9a-fA-F]{2}[-:][0-9a-fA-F]{2}[-:][0-9a-fA-F]{2}[-:][0-9a-fA-F]{2}[-:][0-9a-fA-F]{2})", out):
        ip, mac = m.group(1), m.group(2).replace("-", ":").lower()
        table[mac] = ip
    return table


def resolve_node_ip(port: str) -> str | None:
    """Best-effort: resolve a node's Wi-Fi IP from its USB serial port.

    The CH343 USB serial doesn't directly expose the ESP32's Wi-Fi MAC, so
    we fall back to the node registry's stored ip_address (set by the user
    or discovered). If none, try the ARP table for any ESP MAC.
    """
    node = registry.get_node(port)
    if node and node.ip_address:
        return node.ip_address
    return None


@app.post("/api/nodes/{port}/ip")
async def set_node_ip(port: str, ip: str):
    """Manually set a node's Wi-Fi IP (for the TCP stream connection)."""
    node = registry.get_node(port)
    if not node:
        raise HTTPException(404, f"node {port} not found")
    node.ip_address = ip
    if node.online:
        node.connection = "both"
    await hub.send_nodes(registry.list_nodes())
    return {"port": port, "ip": ip}


# ---- camera streaming + calibration --------------------------------------

@app.post("/api/nodes/{port}/calibrate/intrinsic")
async def calibrate_intrinsic(
    port: str,
    cols: int = 7, rows: int = 5,
    square_size_mm: float = 27.0,
    resolution: str = "vga",
    num_frames: int = 20,
    ip: str = "",
):
    """Run one-click intrinsic calibration on a node.

    Requires the node's Wi-Fi IP (set via /api/nodes/{port}/ip first, or pass
    ?ip=...). The backend connects to node_ip:8080, grabs frames, calibrates,
    pushes the result to the node's NVS and writes config/camera-intrinsic.json.
    """
    ch = registry.get_channel(port)
    if ch is None:
        raise HTTPException(404, f"node {port} not found or no transport")
    node = registry.get_node(port)
    host = ip or (node.ip_address if node else None)
    if not host:
        raise HTTPException(400, "node IP unknown. Set it via /api/nodes/{port}/ip or ?ip=")
    camera_id = node.node_id if node else 0

    cfg = intrinsic.CalibrationConfig(
        cols=cols, rows=rows, square_size_mm=square_size_mm,
        resolution=resolution, num_frames=num_frames,
    )
    try:
        result = await intrinsic.calibrate_node(ch, host, 8080, cfg, camera_id)
    except Exception as e:
        await hub.send_calibration(port, "error", message=str(e))
        raise HTTPException(500, str(e))
    return intrinsic._result_summary(result, camera_id)


@app.get("/api/nodes/{port}/frame")
async def get_frame(port: str, ip: str = ""):
    """Grab a single JPEG frame from a node's TCP stream (for live preview).

    Returns the raw JPEG bytes with image/jpeg content-type.
    """
    node = registry.get_node(port)
    host = ip or (node.ip_address if node else None)
    if not host:
        raise HTTPException(400, "node IP unknown")
    from .tcp_stream import grab_frames
    from fastapi import Response
    frames = await grab_frames(host, 8080, count=1, max_fps=0)
    if not frames:
        raise HTTPException(502, "no frame from node")
    return Response(content=frames[0].jpeg, media_type="image/jpeg")


# ---- USB UVC intrinsic calibration ----------------------------------------

@app.get("/api/intrinsic/usb/devices")
async def list_usb_devices():
    """List available USB video devices (UVC webcams)."""
    devices = await asyncio.to_thread(intrinsic.list_usb_cameras)
    return {"devices": devices}


@app.post("/api/intrinsic/calibrate_usb")
async def calibrate_intrinsic_usb(
    device_index: int,
    port: str = "",
    cols: int = 7, rows: int = 5,
    square_size_mm: float = 27.0,
    resolution: str = "vga",
    num_frames: int = 20,
):
    """Calibrate intrinsic via USB UVC webcam, write result to node via UART.

    device_index: USB camera index (from /api/intrinsic/usb/devices).
    port: serial port for UART write-back (e.g. 'COM7'). Required for NVS write.
    """
    cfg = intrinsic.CalibrationConfig(
        cols=cols, rows=rows, square_size_mm=square_size_mm,
        resolution=resolution, num_frames=num_frames,
    )

    # Get the session for UART write-back.
    session = None
    camera_id = 0
    if port:
        session = registry.get_session(port)
        if session:
            node = registry.get_node(port)
            camera_id = node.node_id if node else 0

    try:
        if session:
            result = await intrinsic.calibrate_usb(
                session, device_index, cfg, camera_id)
        else:
            # No UART session — just capture + calibrate, skip NVS push.
            from .intrinsic import capture_from_usb, run_calibration
            frames = await asyncio.to_thread(
                capture_from_usb, device_index, num_frames,
                capture_fps=3.0, resolution=resolution)
            result = await asyncio.to_thread(run_calibration, frames, cfg)
            result.pushed_to_node = False
            # Still write to config.
            config_io.upsert_intrinsic(camera_id, result.K, result.dist, rotation=0)
            result.saved_to_config = True
    except Exception as e:
        await hub.send_calibration(port or "usb", "error", message=str(e))
        raise HTTPException(500, str(e))

    return intrinsic._result_summary(result, camera_id)


@app.get("/api/intrinsic/usb/preview")
async def usb_preview(device_index: int):
    """Grab a single JPEG frame from a USB webcam for live preview."""
    def grab():
        cap = cv2.VideoCapture(device_index, cv2.CAP_DSHOW)
        if not cap.isOpened():
            cap = cv2.VideoCapture(device_index)
        if not cap.isOpened():
            return None
        for _ in range(3):
            cap.read()  # warm up
        ret, frame = cap.read()
        cap.release()
        if not ret or frame is None:
            return None
        # Encode as JPEG.
        _, jpeg = cv2.imencode(".jpg", frame, [cv2.IMWRITE_JPEG_QUALITY, 80])
        return jpeg.tobytes()

    jpeg_bytes = await asyncio.to_thread(grab)
    if jpeg_bytes is None:
        raise HTTPException(502, "could not capture from USB camera")
    from fastapi import Response
    return Response(content=jpeg_bytes, media_type="image/jpeg")


# ---- extrinsic calibration ------------------------------------------------

@app.post("/api/extrinsic/calibrate")
async def calibrate_extrinsic(rig_points: str, frames_per_cam: int = 5):
    """Run multi-camera extrinsic calibration.

    rig_points: JSON-encoded 3D marker constellation [[x,y,z], ...] in mm.
    Uses all online cameras with known IPs.
    """
    import json
    rig = json.loads(rig_points)
    cameras = []
    for n in registry.list_nodes():
        if n.get("online") and n.get("ip_address") and n.get("node_id") is not None:
            cameras.append((n["node_id"], n["ip_address"]))
    if len(cameras) < 2:
        raise HTTPException(400, "need ≥2 cameras with IPs for extrinsic calibration")
    try:
        results = await extrinsic.run_extrinsic_calibration(cameras, rig, frames_per_cam)
    except Exception as e:
        raise HTTPException(500, str(e))
    return {"results": [{
        "camera_id": r.camera_id, "R": r.R, "t": r.t,
        "reproj_error": r.reproj_error, "n_points": r.n_points_matched,
    } for r in results]}


@app.post("/api/extrinsic/rig")
async def set_rig(rig_json: str):
    """Save the calibration rig constellation to config/objects.json."""
    import json
    rig = json.loads(rig_json)
    # Store as a "calibrator" object in objects.json.
    data = config_io.read_objects()
    entry = {
        "name": "calibrator_studio",
        "type": "calibrator",
        "dimensions": 3,
        "metadata": {"units": "mm"},
        "points": rig,
    }
    for i, e in enumerate(data):
        if e.get("name") == "calibrator_studio":
            data[i] = entry
            break
    else:
        data.append(entry)
    # Write back.
    from .config import OBJECTS_FILE
    import json as _json
    with OBJECTS_FILE.open("w") as f:
        _json.dump(data, f, indent=4)
    return {"status": "saved", "points": len(rig)}


# ---- live tracking --------------------------------------------------------

@app.post("/api/tracking/start")
async def start_tracking(mode: str = "synced"):
    """Start live tracking from all online calibrated cameras."""
    cameras = []
    for n in registry.list_nodes():
        if n.get("online") and n.get("ip_address") and n.get("node_id") is not None:
            cameras.append((n["node_id"], n["ip_address"]))
    if len(cameras) < 2:
        raise HTTPException(400, "need ≥2 cameras for tracking")
    ok = await tracking_engine.start(cameras, mode=mode)
    if not ok:
        raise HTTPException(500, "failed to start tracking")
    return {"status": "started", "mode": mode, "cameras": len(cameras)}


@app.post("/api/tracking/stop")
async def stop_tracking():
    await tracking_engine.stop()
    return {"status": "stopped"}


@app.get("/api/tracking/status")
async def tracking_status():
    return {
        "running": tracking_engine.running,
        "mode": tracking_engine.mode,
        "cameras": list(tracking_engine._cameras.keys()),
    }


@app.post("/api/tracking/mode")
async def set_tracking_mode(mode: str, stagger_ms: float = 30.0, fps: float = 15.0):
    tracking_engine.set_mode(mode, stagger_ms, fps)
    return {"status": "set", "mode": mode}


# ---- footage playback + historical recording ------------------------------

@app.post("/api/playback/start")
async def start_playback(max_frames: int = 0, stride: int = 1, mode: str = "synced"):
    """Process recorded footage. mode: 'synced' (spatial) or 'async' (spatiotemporal)."""
    ok = await playback_engine.start(max_frames=max_frames, stride=stride, mode=mode)
    if not ok:
        raise HTTPException(500, "failed to start playback")
    return {"status": "started", "total_frames": playback_engine.total_frames}


@app.post("/api/playback/stop")
async def stop_playback():
    await playback_engine.stop()
    return {"status": "stopped"}


@app.get("/api/playback/status")
async def playback_status():
    return {
        "running": playback_engine.running,
        "current_frame": playback_engine.current_frame,
        "total_frames": playback_engine.total_frames,
        "recording": playback_engine.recording_path,
        "csv": str(playback_engine.csv_path) if playback_engine.csv_path else None,
    }


@app.get("/api/recordings")
async def list_recordings():
    """List all saved recordings (CSV + Rerun .rrd)."""
    rec_dir = ensure_recording_dir()
    recordings = []
    for f in sorted(rec_dir.iterdir()):
        recordings.append({
            "name": f.name,
            "type": "rrd" if f.suffix == ".rrd" else "csv",
            "size": f.stat().st_size,
            "modified": f.stat().st_mtime,
        })
    return {"recordings": recordings}


# ---- health ---------------------------------------------------------------

@app.get("/api/health")
async def health():
    return {"status": "ok"}


# ---- nodes ----------------------------------------------------------------

@app.get("/api/nodes")
async def get_nodes():
    return {"nodes": registry.list_nodes()}


@app.post("/api/scan")
async def trigger_scan():
    """Trigger an immediate subnet scan for network nodes."""
    await discovery.trigger()
    return {"status": "scan triggered"}


@app.get("/api/nodes/{port}/channel")
async def node_transport(port: str):
    """Report which transport (usb/network/none) is available for a node."""
    ch = registry.get_channel(port)
    if ch is None:
        return {"transport": "none"}
    from .serial_bus import NetworkSession
    return {"transport": "network" if isinstance(ch, NetworkSession) else "usb"}


@app.post("/api/nodes/{port}/assign-id")
async def assign_id(port: str, node_id: int):
    return await registry.assign_node_id(port, node_id)


@app.post("/api/nodes/{port}/restart")
async def restart_node(port: str):
    return await registry.restart_node(port)


@app.post("/api/nodes/{port}/command")
async def raw_command(port: str, cmd: str = ""):
    """Send an arbitrary console command to a node (USB or network)."""
    if not cmd:
        return {"error": "cmd required"}
    ch = registry.get_channel(port)
    if ch is None:
        raise HTTPException(404, f"node {port} not found or no transport")
    out = await asyncio.to_thread(ch.command, cmd, 5.0)
    return {"port": port, "output": out}


@app.post("/api/nodes/{port}/cam/detect")
async def cam_detect(port: str):
    """Probe the node's attached camera (works over USB or network)."""
    ch = registry.get_channel(port)
    if ch is None:
        raise HTTPException(404, f"node {port} not found or no transport")
    out = await asyncio.to_thread(ch.cam_detect)
    return {"port": port, "output": out}


@app.post("/api/nodes/{port}/cam/on")
async def cam_on(port: str, res: str = "vga"):
    """Start the node's JPEG TCP stream server (works over USB or network)."""
    ch = registry.get_channel(port)
    if ch is None:
        raise HTTPException(404, f"node {port} not found or no transport")
    out = await asyncio.to_thread(ch.cam_on, res)
    return {"port": port, "output": out}


@app.post("/api/nodes/{port}/cam/off")
async def cam_off(port: str):
    ch = registry.get_channel(port)
    if ch is None:
        raise HTTPException(404, f"node {port} not found or no transport")
    out = await asyncio.to_thread(ch.cam_off)
    return {"port": port, "output": out}


# ---- config (read-through to irtracking JSON files) ----------------------

@app.get("/api/config/intrinsics")
async def get_intrinsics():
    return {"intrinsics": config_io.read_intrinsics()}


@app.get("/api/config/extrinsics")
async def get_extrinsics():
    return {"extrinsics": config_io.read_extrinsics()}


@app.get("/api/config/objects")
async def get_objects():
    return {"objects": config_io.read_objects()}


# ---- websocket ------------------------------------------------------------

@app.websocket("/ws")
async def websocket_endpoint(ws: WebSocket):
    await hub.connect(ws)
    # Send the current node snapshot immediately on connect.
    await hub.send_nodes(registry.list_nodes())
    try:
        while True:
            # We don't expect client messages; just keep the pipe open.
            await ws.receive_text()
    except WebSocketDisconnect:
        await hub.disconnect(ws)
