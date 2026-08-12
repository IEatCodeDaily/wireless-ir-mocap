"""tcp_stream.py — client for a node's TCP:8080 JPEG stream.

The ftm_clocksync firmware exposes one TCP server per node (port 8080 by
default, see Kconfig CONFIG_FTMCS_CAM_PORT) intended for intrinsic
calibration. Protocol (firmware/main/camera_server.c):

  On connect:    "FTMCS1 <width> <height>\n"
  Then frames:   [4-byte big-endian length][raw JPEG bytes]
  Paced at ~15 fps; one client at a time.

This module connects, parses the header, and yields decoded cv2 grayscale
mats. Used by intrinsic.py (grab N frames) and by the live-preview relay
(frontend websocket).
"""
from __future__ import annotations

import asyncio
import logging
import socket
import struct
from dataclasses import dataclass
from typing import AsyncIterator, Optional

import numpy as np

logger = logging.getLogger(__name__)

DEFAULT_PORT = 8080
HEADER_PREFIX = b"FTMCS1"
RECV_CHUNK = 8192


@dataclass
class Frame:
    """One decoded JPEG frame from a node."""
    jpeg: bytes       # raw JPEG bytes (useful for relaying to frontend)
    gray: np.ndarray  # decoded grayscale cv2 mat (for calibration / preview)
    width: int
    height: int


class StreamError(RuntimeError):
    pass


async def _recv_exact(reader: asyncio.StreamReader, n: int) -> bytes:
    """Read exactly n bytes or raise StreamError on short read / EOF."""
    buf = await reader.readexactly(n)
    return buf


async def _read_header(reader: asyncio.StreamReader) -> tuple[int, int]:
    """Read the 'FTMCS1 <w> <h>\\n' greeting line."""
    try:
        line = await reader.readline()
    except asyncio.IncompleteReadError:
        raise StreamError("connection closed before header")
    if not line:
        raise StreamError("connection closed before header")
    line = line.strip()
    if not line.startswith(HEADER_PREFIX):
        raise StreamError(f"unexpected header: {line!r}")
    parts = line.split()
    # ["FTMCS1", "<w>", "<h>"]
    if len(parts) < 3:
        raise StreamError(f"malformed header: {line!r}")
    return int(parts[1]), int(parts[2])


async def _read_frame(reader: asyncio.StreamReader, width: int, height: int) -> Optional[Frame]:
    """Read one length-prefixed JPEG frame. Returns None on clean EOF.

    If the JPEG bytes don't decode (the firmware can emit a corrupt first
    frame while the sensor stabilises), we return a Frame with gray=None
    rather than raising — callers skip undecodable frames.
    """
    try:
        hdr = await _recv_exact(reader, 4)
    except asyncio.IncompleteReadError:
        return None
    (length,) = struct.unpack(">I", hdr)
    if length == 0 or length > 4_000_000:
        raise StreamError(f"implausible frame length {length}")
    jpeg = await _recv_exact(reader, length)
    try:
        gray = _decode_jpeg_gray(jpeg)
    except StreamError:
        gray = None
    return Frame(jpeg=jpeg, gray=gray, width=width, height=height)


def _decode_jpeg_gray(jpeg: bytes) -> np.ndarray:
    """Decode JPEG bytes to a grayscale cv2 mat (lazy import to keep startup fast)."""
    import cv2
    buf = np.frombuffer(jpeg, dtype=np.uint8)
    img = cv2.imdecode(buf, cv2.IMREAD_GRAYSCALE)
    if img is None:
        raise StreamError("failed to decode JPEG")
    return img


async def open_stream(host: str, port: int = DEFAULT_PORT,
                      connect_timeout_s: float = 5.0) -> tuple[asyncio.StreamReader, asyncio.StreamWriter, int, int]:
    """Connect to a node and read the greeting. Returns (reader, writer, w, h)."""
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection(host, port), timeout=connect_timeout_s)
    except (OSError, asyncio.TimeoutError) as e:
        raise StreamError(f"could not connect to {host}:{port}: {e}") from e
    width, height = await _read_header(reader)
    logger.info("stream open: %s:%d %dx%d", host, port, width, height)
    return reader, writer, width, height


async def grab_frames(host: str, port: int = DEFAULT_PORT,
                      count: int = 20, max_fps: float = 4.0,
                      connect_timeout_s: float = 5.0) -> list[Frame]:
    """Connect, grab `count` frames, close. Used by the intrinsic calibrator.

    `max_fps` throttles below the firmware's 15fps so the caller (a human
    repositioning the calibration pattern) has time between captures.
    """
    reader, writer, w, h = await open_stream(host, port, connect_timeout_s)
    frames: list[Frame] = []
    interval = 1.0 / max_fps if max_fps > 0 else 0.0
    try:
        while len(frames) < count:
            frame = await _read_frame(reader, w, h)
            if frame is None:
                break
            if frame.gray is None:
                # Skip undecodable frames (corrupt first grab while sensor warms up).
                continue
            frames.append(frame)
            if interval and len(frames) < count:
                await asyncio.sleep(interval)
    finally:
        writer.close()
        try:
            await writer.wait_closed()
        except Exception:
            pass
    logger.info("grabbed %d/%d frames from %s:%d", len(frames), count, host, port)
    return frames


async def stream_until_cancelled(host: str, port: int = DEFAULT_PORT,
                                 on_frame=None, connect_timeout_s: float = 5.0) -> None:
    """Continuously read frames, calling `on_frame(frame)` for each.

    Intended for the live-preview relay: run in a task, cancel to stop.
    Reconnects on disconnect with a short backoff.
    """
    import cv2  # noqa: F401  (ensures available)
    backoff = 1.0
    while True:
        try:
            reader, writer, w, h = await open_stream(host, port, connect_timeout_s)
            backoff = 1.0
            try:
                while True:
                    frame = await _read_frame(reader, w, h)
                    if frame is None:
                        break
                    if on_frame:
                        res = on_frame(frame)
                        if asyncio.iscoroutine(res):
                            await res
            finally:
                writer.close()
                try:
                    await writer.wait_closed()
                except Exception:
                    pass
        except (StreamError, OSError, asyncio.TimeoutError) as e:
            logger.warning("stream %s:%d error: %s (reconnect in %.1fs)",
                           host, port, e, backoff)
        await asyncio.sleep(backoff)
        backoff = min(backoff * 1.5, 5.0)
