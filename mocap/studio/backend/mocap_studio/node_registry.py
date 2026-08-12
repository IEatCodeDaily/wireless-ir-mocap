"""node_registry.py — live registry of discovered nodes.

Polls USB-serial ports every few seconds, opens a session to each new port,
queries `status`, and maintains a list of NodeState objects. When the set
changes (port added/removed, node_id changed, sync stats updated), it
notifies the websocket hub so the frontend table updates live.

A node's "connection" is derived: `usb` if the serial port is open,
`wifi` if we have an IP for it, `both` if both. Today the IP is not yet
discovered (no discovery protocol in firmware), so wifi is None until the
user provides it or we add ARP/mDNS probing later.
"""
from __future__ import annotations

import asyncio
import logging
import time
from dataclasses import asdict, dataclass, field
from typing import Optional

from .serial_bus import NodeSession, StatusResponse, enumerate_ports

logger = logging.getLogger(__name__)

POLL_INTERVAL_S = 2.0
STATUS_REFRESH_S = 5.0  # re-query status this often even if port unchanged


@dataclass
class NodeState:
    """One discovered node, as exposed to the frontend via JSON."""
    port: str                       # COM device, e.g. "COM7"
    usb_serial: str                 # unique USB serial number (stable id)
    vid: int
    pid: int
    description: str
    # Derived/fetched state
    role: str = "UNKNOWN"           # MASTER | INITIATOR | UNKNOWN
    node_id: Optional[int] = None
    is_ftmcs: bool = False          # running the ftm_clocksync firmware?
    online: bool = False            # serial session is open and responding
    # Wi-Fi / network (None until discovered or user-set)
    ip_address: Optional[str] = None
    connection: str = "disconnected"  # disconnected | usb | wifi | both
    # Camera
    camera_running: bool = False
    # Clock sync (most recent model)
    sync_valid: bool = False
    drift_ppm: Optional[float] = None
    resid_ns_std: Optional[float] = None
    r2: Optional[float] = None
    # Bookkeeping
    last_status_at: float = 0.0
    last_error: Optional[str] = None

    def to_dict(self) -> dict:
        d = asdict(self)
        d["last_status_at"] = int(self.last_status_at) if self.last_status_at else None
        return d


class NodeRegistry:
    """Owns all NodeSessions and the canonical node list."""

    def __init__(self):
        self._sessions: dict[str, NodeSession] = {}   # port -> session
        self._states: dict[str, NodeState] = {}        # port -> state
        self._on_change: Optional[callable] = None
        self._stop = asyncio.Event()
        self._task: Optional[asyncio.Task] = None

    def set_change_callback(self, cb: callable) -> None:
        """Register an async or sync callback fired when node states change."""
        self._on_change = cb

    async def start(self) -> None:
        if self._task is None or self._task.done():
            self._stop.clear()
            self._task = asyncio.create_task(self._poll_loop())
            logger.info("node registry polling started")

    async def stop(self) -> None:
        self._stop.set()
        if self._task:
            self._task.cancel()
            try:
                await self._task
            except asyncio.CancelledError:
                pass
        for s in self._sessions.values():
            s.close()
        self._sessions.clear()

    def list_nodes(self) -> list[dict]:
        return [s.to_dict() for s in self._states.values()]

    def get_node(self, port: str) -> Optional[NodeState]:
        return self._states.get(port)

    def get_session(self, port: str) -> Optional[NodeSession]:
        return self._sessions.get(port)

    def get_channel(self, port: str):
        """Return the best command channel for a node.

        Prefers USB serial (if the port is a USB node and the session is
        open). Falls back to a NetworkSession if the node has a known IP.
        Returns None if neither is available.
        """
        # USB node with an open serial session → use it.
        sess = self._sessions.get(port)
        if sess and sess.is_open:
            return sess
        # Network-only or USB node with a known IP → use TCP:8081.
        state = self._states.get(port)
        if state and state.ip_address:
            from .serial_bus import NetworkSession
            return NetworkSession(state.ip_address)
        return None

    async def merge_discovered(self, discovered: list) -> None:
        """Merge network-discovered nodes into the registry.

        For each discovered node:
          - If a USB node already exists with the same node_id, attach the IP
            and remove any duplicate net@ entry for that IP.
          - Else create a network-only entry keyed by `net@<ip>`.
        """
        changed = False
        discovered_ips = {d.ip for d in discovered}

        for d in discovered:
            # Try to match an existing USB node by node_id.
            matched = None
            if d.node_id is not None:
                for key, state in self._states.items():
                    if (state.node_id == d.node_id
                            and not key.startswith("net@")
                            and state.vid != 0):  # real USB node
                        matched = state
                        break
            if matched:
                # USB node found with same node_id → attach the IP.
                if matched.ip_address != d.ip:
                    matched.ip_address = d.ip
                    changed = True
                if matched.online:
                    matched.connection = "both"
                else:
                    matched.connection = "wifi"
                matched.role = d.role or matched.role
                # Remove any duplicate net@ entry for this IP.
                dup_key = f"net@{d.ip}"
                if dup_key in self._states:
                    del self._states[dup_key]
                    changed = True
            else:
                key = f"net@{d.ip}"
                state = self._states.get(key)
                if state is None:
                    state = NodeState(
                        port=key, usb_serial="",
                        vid=0, pid=0, description=f"network {d.ip}",
                        role=d.role, node_id=d.node_id,
                        is_ftmcs=True, online=True,
                        ip_address=d.ip, connection="wifi",
                    )
                    self._states[key] = state
                    changed = True
                else:
                    if state.role != d.role or state.node_id != d.node_id:
                        state.role = d.role
                        state.node_id = d.node_id
                        changed = True

        # Prune network nodes that are no longer discovered AND whose IP
        # isn't associated with any USB node.
        usb_ips = {s.ip_address for s in self._states.values()
                   if s.ip_address and not s.port.startswith("net@")}
        for key in list(self._states.keys()):
            if key.startswith("net@"):
                ip = key[4:]
                if ip not in discovered_ips:
                    del self._states[key]
                    changed = True
        if changed:
            await self._notify()

    async def _poll_loop(self) -> None:
        """Periodically enumerate ports and reconcile sessions against reality."""
        while not self._stop.is_set():
            try:
                await self._reconcile()
            except Exception as e:
                logger.exception("poll loop error: %s", e)
            try:
                await asyncio.wait_for(self._stop.wait(), timeout=POLL_INTERVAL_S)
            except asyncio.TimeoutError:
                pass

    async def _reconcile(self) -> None:
        """Match discovered ports to existing sessions, opening/closing as needed.

        Runs the (blocking) serial enumeration and status queries in a worker
        thread so the asyncio event loop stays responsive.
        """
        ports = enumerate_ports()
        port_keys = {p.device for p in ports}

        # Close + drop sessions for ports that disappeared.
        for port in list(self._sessions.keys()):
            if port not in port_keys:
                self._sessions[port].close()
                del self._sessions[port]
                self._states.pop(port, None)
                logger.info("node removed: %s", port)
                await self._notify()

        # Open or refresh sessions for present ports.
        changed = False
        for p in ports:
            sess = self._sessions.get(p.device)
            state = self._states.get(p.device)
            is_new = sess is None
            if is_new:
                sess = NodeSession(p.device)
                state = NodeState(
                    port=p.device, usb_serial=p.serial_number,
                    vid=p.vid, pid=p.pid, description=p.description,
                )
                self._sessions[p.device] = sess
                self._states[p.device] = state
                changed = True

            # Refresh status if stale or brand new.
            stale = (time.time() - state.last_status_at) > STATUS_REFRESH_S
            if is_new or stale:
                await self._refresh_status(p.device, sess, state)
                changed = True

        if changed:
            await self._notify()

    async def _refresh_status(self, port: str, sess: NodeSession,
                              state: NodeState) -> None:
        """Query the node (in a thread) and update its state."""
        try:
            status: StatusResponse = await asyncio.to_thread(sess.status)
        except Exception as e:
            state.online = False
            state.last_error = str(e)
            state.connection = "disconnected"
            logger.warning("status refresh failed on %s: %s", port, e)
            return

        state.last_status_at = time.time()
        state.is_ftmcs = status.is_ftmcs
        state.online = status.is_ftmcs and status.role in ("MASTER", "INITIATOR")
        if status.role in ("MASTER", "INITIATOR"):
            state.role = status.role
            state.node_id = status.node_id
            state.sync_valid = status.model_valid
            state.drift_ppm = status.drift_ppm
            state.resid_ns_std = status.resid_ns_std
            state.r2 = status.r2
            state.last_error = None
        elif not status.is_ftmcs:
            # Port exists but isn't running ftm_clocksync (e.g. a different sketch).
            state.role = "UNKNOWN"
            state.last_error = "not running ftm_clocksync firmware"
        # Connection derivation.
        if state.online:
            state.connection = "both" if state.ip_address else "usb"
        elif state.ip_address:
            state.connection = "wifi"
        else:
            state.connection = "disconnected"

    async def _notify(self) -> None:
        if self._on_change:
            cb = self._on_change
            res = cb(self.list_nodes())
            if asyncio.iscoroutine(res):
                await res

    # ---- explicit actions (called by API handlers) ----------------------

    async def assign_node_id(self, port: str, node_id: int) -> dict:
        sess = self._sessions.get(port)
        if not sess:
            raise KeyError(f"node {port} not found")
        out = await asyncio.to_thread(sess.set_node_id, node_id)
        await self._refresh_status(port, sess, self._states[port])
        await self._notify()
        return {"port": port, "output": out, "node": self._states[port].to_dict()}

    async def restart_node(self, port: str) -> dict:
        sess = self._sessions.get(port)
        if not sess:
            raise KeyError(f"node {port} not found")
        out = await asyncio.to_thread(sess.restart)
        # The board reboots; give it time then refresh.
        await asyncio.sleep(3.0)
        await self._refresh_status(port, sess, self._states[port])
        await self._notify()
        return {"port": port, "output": out, "node": self._states[port].to_dict()}

    async def raw_command(self, port: str, cmd: str, timeout_s: float = 5.0) -> str:
        sess = self._sessions.get(port)
        if not sess:
            raise KeyError(f"node {port} not found")
        return await asyncio.to_thread(sess.command, cmd, timeout_s)
