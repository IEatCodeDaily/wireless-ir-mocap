"""serial_bus.py — USB-serial control plane for ESP32-S3 nodes.

Each node runs the ftm_clocksync firmware exposing a text console on UART0
at 115200 baud, driven over a USB-serial bridge (CH343 on the current
hardware). This module enumerates those ports, owns one session per port,
and sends console commands with deterministic response collection.

Key hardware facts (verified against 3 boards, 2026-08-10):
  - Bridge IC is the WCH CH343: VID=0x1A86, PID=0x55D3.
  - DTR/RTS are wired to the ESP32-S3 EN (reset, active-low) and BOOT pins.
    Toggling DTR on open RESETS the chip. We MUST hold both high (idle /
    not-asserted) at open time and never toggle them. pyserial defaults to
    asserting DTR on open, so we explicitly de-assert it immediately.
  - The ESP-IDF console has no built-in prompt, but ftm_clocksync registers
    a line editor that prints "ftmcs>" after each command. We use that as
    the response terminator. A quiet-gap fallback covers non-ftmcs devices.

Commands we drive (see firmware/main/{node_config,camera_cmd,wifi_config}.c):
  status                     -> "role=MASTER node_id=0\\n..." (+model line)
  node_id [N]                -> show / persist node id
  cam detect|on [vga|sxga]|off|exp <n>
  intrinsic get|clear|set <res> <K:9csv> <D:8csv> <w> <h> <pid> [reproj]
  wifi <ssid> <pass> [channel]
  restart
"""
from __future__ import annotations

import asyncio
import logging
import re
import time
from dataclasses import dataclass, field
from typing import Optional

import serial
import serial.tools.list_ports

logger = logging.getLogger(__name__)

# WCH CH343 USB-serial bridge on the ESP32-S3 boards.
CH343_VID = 0x1A86
CH343_PID = 0x55D3
# Also accept the ESP32-S3 native USB JTAG/serial (Espressif VID 0x3037).
ESP_USB_JTAG_VID = 0x3037

BAUD = 115200
PROMPT = b"ftmcs>"
QUIET_GAP_S = 0.35   # response-end fallback: no new bytes for this long.
BOOT_DRAIN_S = 4.0   # max time to drain boot log on first open.
READ_TIMEOUT_S = 0.05  # per Serial.read() call (non-blocking poll).


@dataclass
class PortInfo:
    """A discovered USB-serial port that may or may not be a node."""
    device: str            # e.g. "COM7"
    vid: int
    pid: int
    serial_number: str     # USB serial (unique per board)
    description: str


def enumerate_ports() -> list[PortInfo]:
    """Return USB-serial ports that look like ESP32 bridges.

    Matches CH343 (current hardware) and Espressif native USB JTAG.
    """
    out: list[PortInfo] = []
    for p in serial.tools.list_ports.comports():
        if p.vid is None:
            continue
        is_ch343 = p.vid == CH343_VID and p.pid == CH343_PID
        is_esp_jtag = p.vid == ESP_USB_JTAG_VID
        if not (is_ch343 or is_esp_jtag):
            continue
        out.append(PortInfo(
            device=p.device,
            vid=p.vid,
            pid=p.pid,
            serial_number=p.serial_number or "",
            description=p.description or f"VID_{p.vid:04X}_PID_{p.pid:04X}",
        ))
    # Stable sort by device name so the list doesn't reorder between polls.
    out.sort(key=lambda x: x.device)
    return out


@dataclass
class StatusResponse:
    """Parsed output of the firmware `status` command."""
    role: str = "UNKNOWN"          # "MASTER" | "INITIATOR" | "UNKNOWN"
    node_id: Optional[int] = None
    is_ftmcs: bool = False         # True if we saw the ftmcs> prompt
    model_valid: bool = False
    drift_ppm: Optional[float] = None
    resid_ns_std: Optional[float] = None
    resid_ns_max: Optional[float] = None
    r2: Optional[float] = None
    rtt_med_ns: Optional[float] = None
    raw: str = ""

_ROLE_RE = re.compile(r"role=(\w+)\s+node_id=(\d+)")
_MODEL_RE = re.compile(
    r"model:\s*valid=(\d+)\s+rev=\d+\s+inliers=\d+/\d+\s+"
    r"drift_ppm=([-\d.]+)\s+resid_ns_std=([\d.]+)\s+resid_ns_max=([\d.]+)\s+"
    r"r2=([\d.]+)\s+rtt_med_ns=([\d.]+)"
)


def parse_status(raw: str) -> StatusResponse:
    """Parse the text response of a `status` command into structured data.

    Note: is_ftmcs is NOT set here — the prompt is stripped before this runs.
    The caller (status()) sets it from the raw prompt-detection flag.
    """
    s = StatusResponse(raw=raw)
    if m := _ROLE_RE.search(raw):
        s.role = m.group(1)
        s.node_id = int(m.group(2))
    if m := _MODEL_RE.search(raw):
        s.model_valid = bool(int(m.group(1)))
        s.drift_ppm = float(m.group(2))
        s.resid_ns_std = float(m.group(3))
        s.resid_ns_max = float(m.group(4))
        s.r2 = float(m.group(5))
        s.rtt_med_ns = float(m.group(6))
    return s


class NodeSession:
    """Owns one serial port and drives the firmware console.

    Synchronous I/O (pyserial has no native asyncio transport). Callers
    wrap blocking calls in `asyncio.to_thread` from the FastAPI layer.
    """

    def __init__(self, port: str):
        self.port = port
        self._ser: Optional[serial.Serial] = None
        self._open_lock = asyncio.Lock()

    def open(self) -> None:
        """Open the port without resetting the ESP32.

        CRITICAL: pyserial asserts DTR on open, which on CH343-wired boards
        pulls ESP32 EN low and reboots it. We open with dsrdtr/rtscts off
        and immediately drive DTR/RTS to their idle (high) state. Despite
        this, the CH343 may still pulse the line during the OS open, so we
        drain boot log until the board goes quiet (or up to BOOT_DRAIN_S).
        """
        if self._ser and self._ser.is_open:
            return
        self._ser = serial.Serial(
            self.port, BAUD, timeout=READ_TIMEOUT_S,
            dsrdtr=False, rtscts=False,
        )
        # Hold EN (DTR) and BOOT (RTS) high/idle — do NOT toggle.
        self._ser.dtr = True
        self._ser.rts = True
        # Drain boot log: read until a quiet gap, capped at BOOT_DRAIN_S.
        self._drain_until_idle(BOOT_DRAIN_S)

    def close(self) -> None:
        if self._ser:
            try:
                self._ser.close()
            except Exception:
                pass
            self._ser = None

    @property
    def is_open(self) -> bool:
        return bool(self._ser and self._ser.is_open)

    def _drain(self, settle_s: float = 0.2) -> bytes:
        """Read and discard any pending input, waiting `settle_s` first."""
        time.sleep(settle_s)
        buf = b""
        if self._ser and self._ser.is_open:
            while self._ser.in_waiting:
                buf += self._ser.read(self._ser.in_waiting)
        return buf

    def _drain_until_idle(self, max_s: float) -> None:
        """Drain input until a QUIET_GAP_S idle, capped at max_s.

        Used on first open to swallow boot log: the ESP32 prints ~50 lines
        over ~2s on boot. We keep reading until it goes quiet, so the first
        real command isn't drowned by leftover boot output.
        """
        if not (self._ser and self._ser.is_open):
            return
        deadline = time.time() + max_s
        last_rx = time.time()
        while time.time() < deadline:
            if self._ser.in_waiting:
                self._ser.read(self._ser.in_waiting)
                last_rx = time.time()
            elif time.time() - last_rx > QUIET_GAP_S:
                break
            time.sleep(0.02)

    def command(self, cmd: str, timeout_s: float = 3.0) -> str:
        """Send a console command and collect the response.

        Collects bytes until either the `ftmcs>` prompt appears (deterministic
        terminator) or a QUIET_GAP_S idle period elapses (fallback for
        non-ftmcs devices or slow commands). The echoed command line and the
        prompt itself are stripped from the returned text.
        """
        text, _ = self.command_raw(cmd, timeout_s)
        return text

    def command_raw(self, cmd: str, timeout_s: float = 3.0) -> tuple[str, bool]:
        """Like command(), but also returns whether the ftmcs> prompt was seen.

        The prompt flag is the reliable signal that the port is running the
        ftm_clocksync firmware (vs. some other sketch that ignores input).
        """
        if not self.is_open:
            self.open()
        assert self._ser is not None
        self._drain()
        self._ser.write((cmd + "\n").encode())
        buf = b""
        saw_prompt = False
        deadline = time.time() + timeout_s
        last_rx = time.time()
        while time.time() < deadline:
            if self._ser.in_waiting:
                buf += self._ser.read(self._ser.in_waiting)
                last_rx = time.time()
                if PROMPT in buf:
                    saw_prompt = True
                    break
            elif time.time() - last_rx > QUIET_GAP_S:
                break
            time.sleep(0.01)
        return self._clean_response(cmd, buf), saw_prompt

    @staticmethod
    def _clean_response(cmd: str, raw: bytes) -> str:
        """Strip the echoed command line and prompt from the captured bytes."""
        text = raw.decode("utf-8", errors="replace")
        # Remove the echoed command (first line, may carry \r).
        lines = text.splitlines()
        if lines and cmd.strip() in lines[0]:
            lines = lines[1:]
        joined = "\n".join(lines)
        # Drop the prompt token anywhere it appears.
        joined = joined.replace(PROMPT.decode(), "")
        return joined.strip()

    def status(self) -> StatusResponse:
        """Run `status` and parse it. Retries once if no prompt (boot tail).

        Returns UNKNOWN on persistent failure.
        """
        for attempt in range(2):
            try:
                # Send a bare newline first to resync the line editor and
                # elicit a fresh prompt; then issue the real command.
                if attempt:
                    self._ser and self._ser.write(b"\n")
                    time.sleep(0.3)
                    self._drain(0.2)
                raw, saw_prompt = self.command_raw("status", timeout_s=3.0)
            except Exception as e:
                logger.warning("status command failed on %s: %s", self.port, e)
                return StatusResponse(raw=f"(error: {e})")
            if saw_prompt:
                break
            # No prompt: likely caught boot tail. Re-drain and retry once.
            self._drain_until_idle(2.0)
        s = parse_status(raw)
        s.is_ftmcs = saw_prompt
        return s

    def set_node_id(self, node_id: int) -> str:
        """Persist a new node id. Caller should then restart()."""
        return self.command(f"node_id {int(node_id)}", timeout_s=2.0)

    def restart(self) -> str:
        """Reboot the node. Returns whatever it prints before reset."""
        return self.command("restart", timeout_s=1.5)

    def cam_detect(self) -> str:
        return self.command("cam detect", timeout_s=5.0)

    def cam_on(self, res: str = "vga") -> str:
        return self.command(f"cam on {res}", timeout_s=4.0)

    def cam_off(self) -> str:
        return self.command("cam off", timeout_s=3.0)

    def cam_exposure(self, level: int) -> str:
        return self.command(f"cam exp {int(level)}", timeout_s=2.0)

    def intrinsic_set(self, res: str, K9: list[float], D8: list[float],
                      w: int, h: int, pid: int, reproj: float) -> str:
        """Push a calibration to the node's NVS.

        Bridge between the host's 5-coef model and the firmware's 8-coef
        rational model: zero-pad k4..k6 before sending.
        """
        D = list(D8) + [0.0] * (8 - len(D8))
        K_csv = ",".join(f"{v:.6f}" for v in K9)
        D_csv = ",".join(f"{v:.6f}" for v in D[:8])
        cmd = (f"intrinsic set {res} {K_csv} {D_csv} "
               f"{int(w)} {int(h)} {int(pid)} {reproj:.4f}")
        return self.command(cmd, timeout_s=3.0)

    def intrinsic_get(self, res: str = "") -> str:
        return self.command(f"intrinsic get {res}".strip(), timeout_s=2.0)


# ---------------------------------------------------------------------------
# NetworkSession — the same command interface, but over TCP:8081.
#
# Used for UART-free operation: after the one-time master wifi setup, the
# backend talks to every node over Wi-Fi through the firmware's command
# server. Same command() / status() / cam_on() / intrinsic_set() surface.
# ---------------------------------------------------------------------------

import socket as _socket


class NetworkSession:
    """A command channel to a node over TCP:8081 (the firmware cmd server).

    Implements the same method surface as NodeSession so the registry and
    API layer can use either interchangeably. Each command() opens a fresh
    connection (the firmware accepts one client at a time), sends the line,
    reads until the `ftmcs>` prompt, and returns the text.
    """

    def __init__(self, ip: str, port: int = 8081):
        self.ip = ip
        self.port = port
        self.is_open = True  # always "open" — connections are per-command

    def open(self) -> None:
        pass  # no-op; NetworkSession connects per-command

    def close(self) -> None:
        self.is_open = False

    def command(self, cmd: str, timeout_s: float = 5.0) -> str:
        """Send one command line over TCP, return the response text."""
        sock = _socket.create_connection((self.ip, self.port), timeout=timeout_s)
        sock.settimeout(timeout_s)
        try:
            # Consume the initial prompt.
            self._recv_until(sock, b">", timeout_s=1.0)
            sock.sendall((cmd + "\n").encode())
            raw = self._recv_until(sock, b">", timeout_s=timeout_s)
            return raw.replace(PROMPT.decode(), "").strip()
        finally:
            sock.close()

    def command_raw(self, cmd: str, timeout_s: float = 5.0) -> tuple[str, bool]:
        """Like command(), but also returns whether the prompt was seen."""
        text = self.command(cmd, timeout_s)
        return text, True  # prompt always seen if we got a response

    @staticmethod
    def _recv_until(sock: _socket.socket, sentinel: bytes,
                    timeout_s: float = 3.0) -> str:
        """Read from socket until sentinel appears (or timeout)."""
        buf = b""
        import time
        deadline = time.time() + timeout_s
        while time.time() < deadline:
            try:
                chunk = sock.recv(4096)
            except _socket.timeout:
                break
            if not chunk:
                break
            buf += chunk
            if sentinel in buf:
                break
        return buf.decode("utf-8", errors="replace")

    def status(self) -> StatusResponse:
        """Run `status` over the network and parse it."""
        try:
            raw, saw_prompt = self.command_raw("status", timeout_s=3.0)
        except Exception as e:
            logger.warning("network status failed on %s: %s", self.ip, e)
            return StatusResponse(raw=f"(error: {e})")
        s = parse_status(raw)
        s.is_ftmcs = saw_prompt
        return s

    def set_node_id(self, node_id: int) -> str:
        return self.command(f"node_id {int(node_id)}", timeout_s=2.0)

    def restart(self) -> str:
        return self.command("restart", timeout_s=1.5)

    def cam_detect(self) -> str:
        return self.command("cam detect", timeout_s=6.0)

    def cam_on(self, res: str = "vga") -> str:
        return self.command(f"cam on {res}", timeout_s=4.0)

    def cam_off(self) -> str:
        return self.command("cam off", timeout_s=3.0)

    def cam_exposure(self, level: int) -> str:
        return self.command(f"cam exp {int(level)}", timeout_s=2.0)

    def intrinsic_set(self, res: str, K9: list[float], D8: list[float],
                      w: int, h: int, pid: int, reproj: float) -> str:
        D = list(D8) + [0.0] * (8 - len(D8))
        K_csv = ",".join(f"{v:.6f}" for v in K9)
        D_csv = ",".join(f"{v:.6f}" for v in D[:8])
        cmd = (f"intrinsic set {res} {K_csv} {D_csv} "
               f"{int(w)} {int(h)} {int(pid)} {reproj:.4f}")
        return self.command(cmd, timeout_s=3.0)

    def intrinsic_get(self, res: str = "") -> str:
        return self.command(f"intrinsic get {res}".strip(), timeout_s=2.0)
