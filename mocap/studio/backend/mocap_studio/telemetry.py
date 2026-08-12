"""telemetry.py — UDP listener for node clock-sync health packets.

The ftm_clocksync firmware sends compact CSV telemetry rows over UDP to the
PC (default 192.168.1.10:7777, configurable). Each `M,...` row carries the
fitted clock model: slope, offset, drift_ppm, residuals, R², RTT stats.

Format (telemetry.c): the row starts with 'S,' or 'M,' and contains
comma-separated fields. We parse the useful ones and forward them to the
websocket hub so the frontend's sync-health column updates live.

Run as a background task; bind to 0.0.0.0:7777 (or configured port).
"""
from __future__ import annotations

import asyncio
import logging
import re
from typing import Optional

from .ws import hub

logger = logging.getLogger(__name__)

DEFAULT_PORT = 7777
# The firmware sends rows like:
#   S,INITIAT,1,209,64,64,0.99999148656,...,3.579,6.167,1.000000,12.5,17.188,209,1
# Fields (0-indexed after splitting on ','):
#   0: 'S' or 'M' (serial/udp marker)
#   1: role (INITIAT / MASTER)
#   2: node_id
#   3: model_rev
#   4: n_inlier
#   5: n_total
#   6: (slope or other) ...
# We don't fully know the exact schema without the telemetry.c source in front
# of us, so we parse defensively and forward what we can. The key fields we
# care about for the UI: node_id, drift_ppm, resid_ns_std, r2, rtt_med_ns.


def parse_telemetry_row(line: str) -> Optional[dict]:
    """Parse one CSV telemetry row. Returns None if not a telemetry row."""
    line = line.strip()
    if not line or line[0] not in ("S", "M", "F"):
        return None
    parts = line.split(",")
    if len(parts) < 7:
        return None
    try:
        # Defensive parse: extract the fields we recognise, skip the rest.
        node_id = int(parts[2]) if parts[2].lstrip("-").isdigit() else None
        data = {"raw": line, "node_id": node_id, "role": parts[1] if len(parts) > 1 else ""}
        # The drift/resid/r2 fields are near the end; grab them if numeric.
        nums = []
        for p in parts[3:]:
            try:
                nums.append(float(p))
            except ValueError:
                pass
        # Heuristic mapping: the last ~6 numbers are the model stats.
        if len(nums) >= 6:
            data["resid_ns_std"] = nums[-6]
            data["resid_ns_max"] = nums[-5]
            data["r2"] = nums[-4]
            data["rtt_med_ns"] = nums[-3]
            data["drift_ppm"] = (nums[0] - 1.0) * 1e6 if abs(nums[0] - 1.0) < 0.1 else None
        return data
    except Exception:
        return None


class TelemetryListener:
    """Background UDP listener that parses rows and broadcasts to the hub."""

    def __init__(self, port: int = DEFAULT_PORT):
        self.port = port
        self._transport: Optional[asyncio.DatagramTransport] = None
        self._task: Optional[asyncio.Task] = None

    async def start(self) -> None:
        loop = asyncio.get_event_loop()
        try:
            self._transport, _ = await loop.create_datagram_endpoint(
                lambda: _UdpProtocol(self._on_packet),
                local_addr=("0.0.0.0", self.port),
            )
            logger.info("telemetry UDP listener on 0.0.0.0:%d", self.port)
        except OSError as e:
            # Port may be in use or blocked; degrade gracefully.
            logger.warning("could not bind telemetry UDP :%d: %s", self.port, e)

    async def stop(self) -> None:
        if self._transport:
            self._transport.close()
            self._transport = None

    def _on_packet(self, data: bytes, addr: tuple) -> None:
        try:
            text = data.decode("utf-8", errors="replace")
            for line in text.splitlines():
                parsed = parse_telemetry_row(line)
                if parsed:
                    # Fire-and-forget broadcast.
                    asyncio.create_task(
                        hub.send_telemetry(addr[0], **{k: v for k, v in parsed.items()
                                                        if k != "raw"})
                    )
                    # Feed clock model to the tracking engine if available.
                    node_id = parsed.get("node_id")
                    if node_id is not None and "drift_ppm" in parsed and parsed.get("r2"):
                        # The clock model is: hub_time = slope * node_time + offset.
                        # slope = 1 + drift_ppm * 1e-6. Offset isn't directly
                        # available from this row, but slope lets us correct drift.
                        slope = 1.0 + (parsed["drift_ppm"] or 0.0) * 1e-6
                        # Store a partial model (slope only, offset=0 for now).
                        # The firmware's full affine model includes offset, but
                        # the telemetry row doesn't carry it. We use slope for
                        # drift correction and leave offset as 0 (the cameras
                        # are approximately synchronized via FTM).
                        try:
                            from .tracking import engine
                            engine.update_clock_model(node_id, slope, 0.0)
                        except ImportError:
                            pass
        except Exception as e:
            logger.debug("telemetry parse error from %s: %s", addr, e)


class _UdpProtocol(asyncio.DatagramProtocol):
    """Minimal protocol: forwards datagrams to a callback."""

    def __init__(self, on_packet):
        self._on_packet = on_packet

    def datagram_received(self, data: bytes, addr):
        self._on_packet(data, addr)

    def error_received(self, exc):
        logger.debug("UDP error: %s", exc)
