"""node_discovery.py — dynamic subnet discovery of ESP32 nodes.

Scans the local subnet for nodes by probing TCP:8081 (the command server).
For each responsive IP, sends `status` and parses role + node_id. Found nodes
are handed to the NodeRegistry, which merges them with USB-discovered nodes.

Determination of the local subnet: we enumerate non-loopback IPv4 interfaces
and scan the /24 of each. On a typical setup there's one AP interface
(e.g. 192.168.137.x for Windows Mobile Hotspot).

Runs every DISCOVERY_INTERVAL_S seconds in the background.
"""
from __future__ import annotations

import asyncio
import logging
import socket
import struct
from dataclasses import dataclass
from typing import Optional

from .serial_bus import parse_status, PROMPT

logger = logging.getLogger(__name__)

CMD_PORT = 8081
DISCOVERY_INTERVAL_S = 10.0
CONNECT_TIMEOUT_S = 0.3   # per-IP; 256 IPs concurrent → ~0.3s total
CMD_TIMEOUT_S = 1.5


@dataclass
class DiscoveredNode:
    ip: str
    role: str
    node_id: Optional[int]
    raw_status: str


def _local_subnets() -> list[tuple[str, str]]:
    """Return [(ip, netmask), ...] for all non-loopback IPv4 interfaces.

    Uses UDP socket trick (connect to 8.8.8.8 then read sockaddr) to find
    the primary interface, plus socket.gethostbyname_ex for extras. On
    Windows this reliably returns the hotspot/AP interface.
    """
    subnets: list[tuple[str, str]] = []
    seen: set[str] = set()
    try:
        # Primary interface via UDP trick.
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            s.connect(("8.8.8.8", 80))
            ip = s.getsockname()[0]
            if ip and not ip.startswith("127."):
                subnets.append((ip, "255.255.255.0"))
                seen.add(ip)
        finally:
            s.close()
    except Exception:
        pass
    # Also enumerate via getaddrinfo on the hostname for multi-interface hosts.
    try:
        hostname = socket.gethostname()
        for info in socket.getaddrinfo(hostname, None, socket.AF_INET):
            ip = info[4][0]
            if ip not in seen and not ip.startswith("127."):
                subnets.append((ip, "255.255.255.0"))
                seen.add(ip)
    except Exception:
        pass
    return subnets


def _subnet_ips(ip: str, mask: str = "255.255.255.0") -> list[str]:
    """Expand a /24 (or /16 if mask says so) into a list of IPs to probe."""
    ip_parts = [int(x) for x in ip.split(".")]
    mask_parts = [int(x) for x in mask.split(".")]
    base = [ip_parts[i] & mask_parts[i] for i in range(4)]
    # Only /24 scanning (256 hosts) for speed; /16 would be 65536 — too slow.
    if mask_parts == [255, 255, 255, 0]:
        return [f"{base[0]}.{base[1]}.{base[2]}.{i}" for i in range(1, 255)]
    return [ip]


async def _probe_one(ip: str) -> Optional[DiscoveredNode]:
    """Connect to ip:8081, send status, parse the response. None if no node."""
    try:
        reader, writer = await asyncio.wait_for(
            asyncio.open_connection(ip, CMD_PORT), timeout=CONNECT_TIMEOUT_S)
    except (OSError, asyncio.TimeoutError):
        return None
    try:
        # Read initial prompt, send status, read response until prompt.
        await asyncio.wait_for(reader.readuntil(b">"), timeout=CMD_TIMEOUT_S)
        writer.write(b"status\n")
        await writer.drain()
        data = await asyncio.wait_for(reader.readuntil(b">"), timeout=CMD_TIMEOUT_S)
        text = data.decode("utf-8", errors="replace")
        text = text.replace(PROMPT.decode(), "")
        status = parse_status(text)
        return DiscoveredNode(
            ip=ip, role=status.role, node_id=status.node_id, raw_status=text.strip()
        )
    except (asyncio.TimeoutError, asyncio.IncompleteReadError, OSError):
        return None
    finally:
        try:
            writer.close()
            await writer.wait_closed()
        except Exception:
            pass


async def scan_subnet(subnet_ip: str) -> list[DiscoveredNode]:
    """Probe all 254 IPs in a /24 concurrently for the command server."""
    ips = _subnet_ips(subnet_ip)
    results = await asyncio.gather(*[_probe_one(ip) for ip in ips])
    return [r for r in results if r is not None]


async def scan_all() -> list[DiscoveredNode]:
    """Scan all local subnets and return discovered nodes."""
    subnets = _local_subnets()
    if not subnets:
        logger.warning("no local subnet found for discovery")
        return []
    all_found: list[DiscoveredNode] = []
    for ip, mask in subnets:
        found = await scan_subnet(ip)
        if found:
            logger.info("discovery on %s/%s: found %d nodes", ip, mask, len(found))
        all_found.extend(found)
    return all_found


class DiscoveryService:
    """Background loop that scans the subnet and feeds the registry."""

    def __init__(self, on_discovered):
        """on_discovered: async callback(list[DiscoveredNode])."""
        self._on_discovered = on_discovered
        self._stop = asyncio.Event()
        self._task: Optional[asyncio.Task] = None
        self._scan_now: Optional[asyncio.Event] = None

    async def start(self) -> None:
        if self._task is None or self._task.done():
            self._stop.clear()
            self._scan_now = asyncio.Event()
            self._task = asyncio.create_task(self._loop())
            logger.info("node discovery started")

    async def stop(self) -> None:
        self._stop.set()
        if self._scan_now:
            self._scan_now.set()
        if self._task:
            self._task.cancel()
            try:
                await self._task
            except asyncio.CancelledError:
                pass

    async def trigger(self) -> None:
        """Request an immediate scan (don't wait for the interval)."""
        if self._scan_now:
            self._scan_now.set()

    async def _loop(self) -> None:
        while not self._stop.is_set():
            try:
                found = await scan_all()
                cb = self._on_discovered
                res = cb(found)
                if asyncio.iscoroutine(res):
                    await res
            except Exception as e:
                logger.exception("discovery loop error: %s", e)
            # Wait for the interval or an immediate-trigger signal.
            self._scan_now = asyncio.Event()
            try:
                wait_stop = asyncio.create_task(self._stop.wait())
                wait_now = asyncio.create_task(self._scan_now.wait())
                done, pending = await asyncio.wait(
                    {wait_stop, wait_now},
                    timeout=DISCOVERY_INTERVAL_S,
                    return_when=asyncio.FIRST_COMPLETED,
                )
                for t in pending:
                    t.cancel()
            except asyncio.CancelledError:
                break
