"""ws.py — WebSocket broadcast hub.

Single broadcast endpoint `/ws`. The frontend opens one connection and
receives JSON messages tagged by `type`:
  {type: "nodes",       nodes: [...]}     -- full node list snapshot
  {type: "telemetry",   port, ...stats}    -- per-node sync update
  {type: "calibration", port, phase, ...}  -- intrinsic/extrinsic progress
  {type: "frame",       port, jpeg_b64}    -- live preview JPEG (relay)
  {type: "log",         port, line}        -- serial console line

FastAPI's WebSocket support is connection-per-client; this hub fans out
one broadcast to every connected client.
"""
from __future__ import annotations

import asyncio
import json
import logging
from typing import Any

from fastapi import WebSocket

logger = logging.getLogger(__name__)


class Hub:
    """Fan-out broadcast to all connected websocket clients."""

    def __init__(self):
        self._clients: set[WebSocket] = set()
        self._lock = asyncio.Lock()

    async def connect(self, ws: WebSocket) -> None:
        await ws.accept()
        async with self._lock:
            self._clients.add(ws)
        logger.info("ws client connected (%d total)", len(self._clients))

    async def disconnect(self, ws: WebSocket) -> None:
        async with self._lock:
            self._clients.discard(ws)
        logger.info("ws client disconnected (%d total)", len(self._clients))

    async def broadcast(self, message: dict[str, Any]) -> None:
        """Send a JSON message to every connected client. Drops dead clients."""
        if not self._clients:
            return
        payload = json.dumps(message)
        dead: list[WebSocket] = []
        async with self._lock:
            clients = list(self._clients)
        for ws in clients:
            try:
                await ws.send_text(payload)
            except Exception:
                dead.append(ws)
        if dead:
            async with self._lock:
                for ws in dead:
                    self._clients.discard(ws)

    # ---- typed senders ---------------------------------------------------

    async def send_nodes(self, nodes: list[dict]) -> None:
        await self.broadcast({"type": "nodes", "nodes": nodes})

    async def send_telemetry(self, port: str, **stats) -> None:
        await self.broadcast({"type": "telemetry", "port": port, **stats})

    async def send_calibration(self, port: str, phase: str, **extra) -> None:
        await self.broadcast({"type": "calibration", "port": port, "phase": phase, **extra})

    async def send_frame(self, port: str, jpeg_b64: str) -> None:
        await self.broadcast({"type": "frame", "port": port, "jpeg": jpeg_b64})

    async def send_log(self, port: str, line: str) -> None:
        await self.broadcast({"type": "log", "port": port, "line": line})


# Module-level singleton — imported by main.py and every module that broadcasts.
hub = Hub()
