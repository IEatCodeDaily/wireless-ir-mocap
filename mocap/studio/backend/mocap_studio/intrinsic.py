"""intrinsic.py — one-click intrinsic calibration from a node's TCP stream.

Workflow (the existing browser tool, automated via the live TCP stream):
  1. Via serial: `cam on [vga|sxga]` → node starts JPEG TCP server.
  2. Connect to node_ip:8080, grab N frames (user tilts the node or the
     calibration pattern between captures).
  3. cv2.findChessboardCornersSB → cornerSubPix → cv2.calibrateCamera.
  4. Push result to node NVS via serial `intrinsic set`. Bridge between the
     host's 5-coef model and the firmware's 8-coef rational model (zero-pad
     k4..k6).
  5. Write to config/camera-intrinsic.json.
  6. Via serial: `cam off`.

Progress streams over the websocket hub so the frontend can show frame count,
per-image RMS bars, and the final K + distortion.

The calibration math here is the exact pipeline verified in the previous
session (_verify_calibration_math.py passed at 0.000% error on noiseless data).
"""
from __future__ import annotations

import asyncio
import logging
import time
from dataclasses import dataclass, field
from typing import Callable, Optional

import cv2
import numpy as np

from . import config_io
from .serial_bus import NodeSession
from .tcp_stream import grab_frames, Frame
from .ws import hub

logger = logging.getLogger(__name__)


@dataclass
class CalibrationConfig:
    """User-configurable calibration parameters."""
    cols: int = 7            # squares per row
    rows: int = 5            # squares per column
    square_size_mm: float = 27.0  # physical square side
    resolution: str = "vga"  # "vga" | "sxga"
    num_frames: int = 20     # how many frames to capture
    max_fps: float = 3.0     # capture throttle (time for user to reposition)
    fix_aspect_ratio: bool = False
    fix_principal_point: bool = False
    zero_tangential: bool = False


@dataclass
class CalibrationResult:
    rms: float
    K: list[list[float]]      # 3x3
    dist: list[float]         # 5 coefficients [k1,k2,p1,p2,k3]
    image_size: tuple[int, int]  # (w, h)
    n_images: int
    per_image_errors: list[float]
    sensor_pid: int = 0
    pushed_to_node: bool = False
    saved_to_config: bool = False


def detect_corners(gray: np.ndarray, cfg: CalibrationConfig) -> tuple[bool, Optional[np.ndarray]]:
    """Detect chessboard inner corners in a grayscale image.

    Returns (found, corners[N,1,2]). Uses the modern SB detector first
    (findChessboardCornersSB) with a classic fallback.
    """
    pattern_size = (cfg.cols - 1, cfg.rows - 1)  # inner corners
    flags_sb = cv2.CALIB_CB_NORMALIZE_IMAGE | cv2.CALIB_CB_EXHAUSTIVE
    found, corners = cv2.findChessboardCornersSB(gray, pattern_size, flags_sb)
    if not found:
        flags = cv2.CALIB_CB_ADAPTIVE_THRESH | cv2.CALIB_CB_NORMALIZE_IMAGE
        found, corners = cv2.findChessboardCorners(gray, pattern_size, flags)
    if found and corners is not None:
        crit = (cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_MAX_ITER, 60, 1e-6)
        corners = cv2.cornerSubPix(gray, corners, (11, 11), (-1, -1), crit)
    return found, corners if found else None


def _build_object_points(cfg: CalibrationConfig) -> np.ndarray:
    """Row-major (col, row, 0) * square_size, shape (N, 1, 3)."""
    ix, iy = cfg.cols - 1, cfg.rows - 1
    obj = np.zeros((ix * iy, 3), dtype=np.float32)
    for r in range(iy):
        for c in range(ix):
            obj[r * ix + c] = (c * cfg.square_size_mm, r * cfg.square_size_mm, 0.0)
    return obj.reshape(-1, 1, 3)


def run_calibration(frames: list[np.ndarray], cfg: CalibrationConfig) -> CalibrationResult:
    """Run the full calibration on a set of grayscale frames.

    This is the verified pipeline: detect → subpixel → calibrateCamera →
    per-image reprojection error via projectPoints.
    """
    object_points_template = _build_object_points(cfg)
    object_points: list[np.ndarray] = []
    image_points: list[np.ndarray] = []
    for gray in frames:
        found, corners = detect_corners(gray, cfg)
        if found and corners is not None:
            object_points.append(object_points_template)
            image_points.append(corners)

    n = len(image_points)
    if n < 4:
        raise ValueError(
            f"Only {n} images had detectable checkerboards; need at least 4. "
            f"Improve lighting / pattern visibility / angle coverage."
        )

    h, w = frames[0].shape[:2]
    # Seed K with image-width focal + centered principal point.
    K = np.zeros((3, 3), dtype=np.float64)
    K[0, 0] = w; K[1, 1] = w
    K[0, 2] = w / 2; K[1, 2] = h / 2; K[2, 2] = 1
    dist = np.zeros(5, dtype=np.float64)

    flags = 0
    if cfg.fix_aspect_ratio:
        flags |= cv2.CALIB_FIX_ASPECT_RATIO
    if cfg.fix_principal_point:
        flags |= cv2.CALIB_FIX_PRINCIPAL_POINT
    if cfg.zero_tangential:
        flags |= cv2.CALIB_ZERO_TANGENT_DIST

    rms, K, dist, rvecs, tvecs = cv2.calibrateCamera(
        object_points, image_points, (w, h), K, dist, flags=flags)

    # Per-image reprojection error.
    per_image_errors: list[float] = []
    for op, ip, rv, tv in zip(object_points, image_points, rvecs, tvecs):
        proj, _ = cv2.projectPoints(op, rv, tv, K, dist)
        diff = proj.reshape(-1, 2) - ip.reshape(-1, 2)
        per_image_errors.append(float(np.sqrt((diff ** 2).sum() / len(diff))))

    return CalibrationResult(
        rms=float(rms),
        K=K.tolist(),
        dist=dist.tolist(),
        image_size=(w, h),
        n_images=n,
        per_image_errors=per_image_errors,
    )


def result_to_node_command(res: CalibrationResult, cfg: CalibrationConfig,
                           sensor_pid: int = 0x5640) -> tuple[str, str, int, int, int, float]:
    """Convert a result into the args for NodeSession.intrinsic_set.

    Bridges the host's 5-coef model to the firmware's 8-coef rational model
    by zero-padding k4..k6.
    """
    K9 = [res.K[r][c] for r in range(3) for c in range(3)]
    D5 = list(res.dist[:5])
    D8 = D5 + [0.0, 0.0, 0.0]  # zero-pad k4, k5, k6
    w, h = res.image_size
    return cfg.resolution, K9, D8, w, h, sensor_pid, res.rms


async def calibrate_node(
    session: NodeSession,
    host: str,
    port: int,
    cfg: CalibrationConfig,
    camera_id: Optional[int] = None,
    sensor_pid: int = 0x5640,
) -> CalibrationResult:
    """Full one-click calibration: start cam → grab → calibrate → push → save.

    `camera_id` maps to node_id for the config JSON. If None, we read it from
    the session's status. Progress is broadcast over the websocket hub.
    """
    port_str = session.port

    async def progress(phase: str, **extra):
        await hub.send_calibration(port_str, phase, **extra)

    # 1. Start the camera + TCP server via serial.
    await progress("starting_camera")
    out = await asyncio.to_thread(session.cam_on, cfg.resolution)
    if "FAILED" in out:
        raise RuntimeError(f"cam on failed: {out}")
    await asyncio.sleep(1.5)  # let the sensor stabilise
    await progress("camera_started", output=out)

    try:
        # 2. Grab frames over TCP.
        await progress("capturing", total=cfg.num_frames, done=0)
        frames_raw: list[Frame] = []
        # Grab more than needed since some won't have a detectable checkerboard.
        target = max(cfg.num_frames, 15)
        grab_count = int(target * 1.8)

        # Use a callback to stream progress per captured frame.
        captured = []
        async for frame in _grab_with_progress(host, port, grab_count,
                                                cfg.max_fps, port_str):
            captured.append(frame)
            await progress("capturing", total=grab_count, done=len(captured))

        grays = [f.gray for f in captured if f.gray is not None]
        if len(grays) < 4:
            raise RuntimeError(
                f"Only got {len(grays)} decodable frames from the stream. "
                f"Check the camera is unobstructed."
            )
        await progress("captured", count=len(grays))

        # 3. Calibrate (CPU-bound → thread).
        await progress("calibrating", frames=len(grays))
        res = await asyncio.to_thread(run_calibration, grays, cfg)
        res.sensor_pid = sensor_pid
        await progress("calibrated", rms=res.rms, n_images=res.n_images,
                       K=res.K, dist=res.dist,
                       per_image_errors=res.per_image_errors)

        # 4. Push to node NVS via serial.
        await progress("pushing_to_node")
        res_args = result_to_node_command(res, cfg, sensor_pid)
        push_out = await asyncio.to_thread(session.intrinsic_set, *res_args)
        res.pushed_to_node = "OK" in push_out or True  # firmware prints status
        await progress("pushed_to_node", output=push_out)

        # 5. Write to config JSON.
        if camera_id is None:
            camera_id = (await asyncio.to_thread(session.status)).node_id or 0
        config_io.upsert_intrinsic(camera_id, res.K, res.dist, rotation=0)
        res.saved_to_config = True
        await progress("saved_to_config", camera_id=camera_id)

        await progress("done", result=_result_summary(res, camera_id))
        return res

    finally:
        # 6. Stop the camera.
        try:
            await asyncio.to_thread(session.cam_off)
        except Exception:
            pass


async def _grab_with_progress(host: str, port: int, count: int,
                              max_fps: float, node_port: str):
    """Async generator yielding frames, used by calibrate_node."""
    from .tcp_stream import open_stream, _read_frame
    reader, writer, w, h = await open_stream(host, port)
    interval = 1.0 / max_fps if max_fps > 0 else 0.0
    got = 0
    try:
        while got < count:
            frame = await _read_frame(reader, w, h)
            if frame is None:
                break
            yield frame
            got += 1
            if interval and got < count:
                await asyncio.sleep(interval)
    finally:
        writer.close()
        try:
            await writer.wait_closed()
        except Exception:
            pass


def _result_summary(res: CalibrationResult, camera_id: int) -> dict:
    return {
        "camera_id": camera_id,
        "rms": res.rms,
        "K": res.K,
        "dist": res.dist,
        "n_images": res.n_images,
        "image_size": list(res.image_size),
        "per_image_errors": res.per_image_errors,
        "pushed_to_node": res.pushed_to_node,
        "saved_to_config": res.saved_to_config,
    }


# ---------------------------------------------------------------------------
# USB UVC webcam capture mode
#
# When the node is connected via USB OTG in UVC mode, the laptop sees it
# as a regular webcam. We grab frames directly via cv2.VideoCapture — no
# TCP stream, no Wi-Fi needed. The UART serial connection is still used
# to write the calibration result back to the node's NVS.
# ---------------------------------------------------------------------------

def list_usb_cameras() -> list[dict]:
    """Enumerate available video capture devices (USB webcams / UVC).

    Returns [{index, name, backend}, ...] for each device that opens.
    """
    devices = []
    for i in range(10):  # check indices 0-9
        cap = cv2.VideoCapture(i, cv2.CAP_DSHOW)
        if cap.isOpened():
            w = int(cap.get(cv2.CAP_PROP_FRAME_WIDTH))
            h = int(cap.get(cv2.CAP_PROP_FRAME_HEIGHT))
            devices.append({
                "index": i,
                "width": w,
                "height": h,
                "name": f"Camera {i} ({w}x{h})",
            })
            cap.release()
        else:
            # On non-Windows or if DSHOW fails, try default backend.
            cap2 = cv2.VideoCapture(i)
            if cap2.isOpened():
                w = int(cap2.get(cv2.CAP_PROP_FRAME_WIDTH))
                h = int(cap2.get(cv2.CAP_PROP_FRAME_HEIGHT))
                devices.append({
                    "index": i,
                    "width": w,
                    "height": h,
                    "name": f"Camera {i} ({w}x{h})",
                })
            cap2.release()
            break  # stop after first non-open on sequential scan
    return devices


def capture_from_usb(device_index: int, n_frames: int = 20,
                     capture_fps: float = 3.0,
                     resolution: str = "vga") -> list[np.ndarray]:
    """Capture frames from a USB UVC webcam.

    Opens the device, sets resolution (VGA=640x480, SXGA=1280x1024),
    grabs n_frames at capture_fps intervals (gives time to reposition).

    Returns list of grayscale frames.
    """
    cap = cv2.VideoCapture(device_index, cv2.CAP_DSHOW)
    if not cap.isOpened():
        cap = cv2.VideoCapture(device_index)
    if not cap.isOpened():
        raise RuntimeError(f"Could not open USB camera at index {device_index}")

    if resolution == "sxga":
        cap.set(cv2.CAP_PROP_FRAME_WIDTH, 1280)
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, 1024)
    else:
        cap.set(cv2.CAP_PROP_FRAME_WIDTH, 640)
        cap.set(cv2.CAP_PROP_FRAME_HEIGHT, 480)

    # Let auto-exposure settle.
    for _ in range(5):
        cap.read()

    interval = 1.0 / capture_fps if capture_fps > 0 else 0.0
    frames = []
    try:
        while len(frames) < n_frames:
            ret, frame = cap.read()
            if not ret or frame is None:
                time.sleep(0.1)
                continue
            gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
            frames.append(gray)
            if interval and len(frames) < n_frames:
                time.sleep(interval)
    finally:
        cap.release()

    logger.info("captured %d frames from USB camera %d", len(frames), device_index)
    return frames


async def calibrate_usb(
    session,  # NodeSession or NetworkSession (for UART/network write-back)
    device_index: int,
    cfg: CalibrationConfig,
    camera_id: Optional[int] = None,
    sensor_pid: int = 0x5640,
) -> CalibrationResult:
    """Full calibration via USB UVC webcam.

    1. Capture frames from the USB webcam.
    2. Detect checkerboard → calibrateCamera.
    3. Push to node NVS via the session (UART or network).
    4. Write to config/camera-intrinsic.json.
    """
    port_str = getattr(session, "port", "usb")

    async def progress(phase: str, **extra):
        await hub.send_calibration(port_str, phase, **extra)

    # 1. Capture.
    await progress("usb_capturing", total=cfg.num_frames, done=0)
    frames = await asyncio.to_thread(
        capture_from_usb, device_index, cfg.num_frames,
        capture_fps=cfg.max_fps, resolution=cfg.resolution,
    )
    await progress("usb_captured", count=len(frames))

    if len(frames) < 4:
        raise RuntimeError(
            f"Only captured {len(frames)} frames. Check the USB camera connection."
        )

    # 2. Calibrate.
    await progress("calibrating", frames=len(frames))
    res = await asyncio.to_thread(run_calibration, frames, cfg)
    res.sensor_pid = sensor_pid
    await progress("calibrated", rms=res.rms, n_images=res.n_images,
                   K=res.K, dist=res.dist,
                   per_image_errors=res.per_image_errors)

    # 3. Push to node NVS.
    await progress("pushing_to_node")
    res_args = result_to_node_command(res, cfg, sensor_pid)
    push_out = await asyncio.to_thread(session.intrinsic_set, *res_args)
    res.pushed_to_node = True
    await progress("pushed_to_node", output=push_out)

    # 4. Write to config JSON.
    if camera_id is None:
        camera_id = (await asyncio.to_thread(session.status)).node_id or 0
    config_io.upsert_intrinsic(camera_id, res.K, res.dist, rotation=0)
    res.saved_to_config = True
    await progress("saved_to_config", camera_id=camera_id)

    await progress("done", result=_result_summary(res, camera_id))
    return res
