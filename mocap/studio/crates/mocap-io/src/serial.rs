//! USB-CDC / UART serial console client for ftm_clocksync nodes.
//!
//! Protocol: write `<cmd>\n`, the firmware echoes the command, prints output,
//! then emits the `ftmcs>` prompt. We read until the prompt (or idle) and strip
//! the echoed line + prompt.

use std::io::{Read, Write};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use regex::Regex;
use serde::Serialize;
use serialport::{SerialPort, SerialPortType};

#[cfg(windows)]
use std::collections::HashSet;

/// WCH CH343 USB-UART bridge — the board's "UART" USB-C port.
pub const VID_CH343: u16 = 0x1A86;
/// Espressif — the native USB-JTAG **and** the composite CDC ACM on the OTG
/// port. (The Python studio had a typo here — `0x3037` — which is why OTG nodes
/// were never detected as USB. `0x303A` is Espressif's real VID.)
pub const VID_ESPRESSIF: u16 = 0x303A;

pub const BAUD: u32 = 115_200;
const PROMPT: &[u8] = b"ftmcs>";

// Windows opens COM ports exclusively. Discovery and user-triggered commands
// used to race each other, causing a transient discovery failure to turn a
// USB+Wi-Fi node into a Wi-Fi-only node. Serial sessions are short-lived, so a
// single process-wide gate is sufficient and keeps discovery deterministic.
static SERIAL_IO_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize)]
pub struct StatusResponse {
    pub role: String,
    pub node_id: Option<u8>,
    pub leader_id: Option<u8>,
    pub firmware_protocol: Option<u16>,
    pub model_valid: bool,
    pub drift_ppm: Option<f64>,
    pub resid_ns_std: Option<f64>,
    pub resid_ns_max: Option<f64>,
    pub r2: Option<f64>,
    pub rtt_med_ns: Option<f64>,
    /// ms since the node's last successful FTM round (newer firmware only).
    pub sync_age_ms: Option<i64>,
    /// eFuse MAC (lowercase hex, 12 chars): the board identity; node_id is only a slot.
    pub mac: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PortInfo {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
}

#[cfg(windows)]
fn windows_composite_node_id(port_name: &str) -> Option<u8> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let usb = hklm
        .open_subkey(r"SYSTEM\CurrentControlSet\Enum\USB")
        .ok()?;

    /* Locate the active CDC interface by PortName and capture its Windows
     * ContainerID. The serialport crate reports only `FTMCS` for these
     * composite interfaces, even though the parent USB device serial is
     * `FTMCS-<id>`. ContainerID reliably joins the interface to that parent. */
    let mut wanted_container = None;
    for hardware in usb
        .enum_keys()
        .flatten()
        .filter(|key| key.starts_with("VID_303A&PID_") && key.ends_with("&MI_02"))
    {
        let Ok(hardware_key) = usb.open_subkey(&hardware) else {
            continue;
        };
        for instance in hardware_key.enum_keys().flatten() {
            let Ok(instance_key) = hardware_key.open_subkey(&instance) else {
                continue;
            };
            let Ok(params) = instance_key.open_subkey("Device Parameters") else {
                continue;
            };
            let Ok(found_port) = params.get_value::<String, _>("PortName") else {
                continue;
            };
            if found_port.eq_ignore_ascii_case(port_name) {
                wanted_container = instance_key.get_value::<String, _>("ContainerID").ok();
                break;
            }
        }
        if wanted_container.is_some() {
            break;
        }
    }
    let wanted_container = wanted_container?;

    for hardware in usb
        .enum_keys()
        .flatten()
        .filter(|key| key.starts_with("VID_303A&PID_") && !key.contains("&MI_"))
    {
        let Ok(hardware_key) = usb.open_subkey(&hardware) else {
            continue;
        };
        for instance in hardware_key.enum_keys().flatten() {
            let Ok(instance_key) = hardware_key.open_subkey(&instance) else {
                continue;
            };
            let Ok(container) = instance_key.get_value::<String, _>("ContainerID") else {
                continue;
            };
            if container.eq_ignore_ascii_case(&wanted_container) {
                if let Some(suffix) = instance.strip_prefix("FTMCS-") {
                    if let Ok(id) = suffix.parse::<u8>() {
                        return Some(id);
                    }
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn windows_active_port_names() -> Option<HashSet<String>> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    /* SetupAPI/serialport can retain composite CDC interfaces after their USB
     * device has gone away. Windows only publishes ports that are currently
     * started in SERIALCOMM, so use it as the final presence check. */
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let serialcomm = hklm.open_subkey(r"HARDWARE\DEVICEMAP\SERIALCOMM").ok()?;
    let mut active = HashSet::new();
    for (name, _) in serialcomm.enum_values().flatten() {
        if let Ok(port) = serialcomm.get_value::<String, _>(&name) {
            active.insert(port.to_ascii_uppercase());
        }
    }
    Some(active)
}

#[cfg(not(windows))]
fn windows_active_port_names() -> Option<std::collections::HashSet<String>> {
    None
}

#[cfg(not(windows))]
fn windows_composite_node_id(_port_name: &str) -> Option<u8> {
    None
}

/// List COM ports that look like one of our nodes (CH343 UART bridge or
/// Espressif USB-JTAG / composite CDC).
pub fn enumerate_node_ports() -> Vec<PortInfo> {
    let mut out = Vec::new();
    let active_ports = windows_active_port_names();
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            if active_ports
                .as_ref()
                .map(|active| !active.contains(&p.port_name.to_ascii_uppercase()))
                .unwrap_or(false)
            {
                continue;
            }
            if let SerialPortType::UsbPort(usb) = &p.port_type {
                if usb.vid == VID_CH343 || usb.vid == VID_ESPRESSIF {
                    let mut serial = usb.serial_number.clone();
                    if let Some(id) = windows_composite_node_id(&p.port_name) {
                        serial = Some(format!("FTMCS-{id}"));
                    }
                    out.push(PortInfo {
                        name: p.port_name.clone(),
                        vid: usb.vid,
                        pid: usb.pid,
                        serial,
                        product: usb.product.clone(),
                    });
                }
            }
        }
    }
    out
}

pub struct SerialSession {
    _io_guard: MutexGuard<'static, ()>,
    port: Box<dyn SerialPort>,
}

impl SerialSession {
    pub fn open(name: &str) -> Result<Self> {
        let io_guard = SERIAL_IO_LOCK
            .lock()
            .map_err(|_| anyhow!("serial I/O lock poisoned"))?;
        let mut port = serialport::new(name, BAUD)
            .timeout(Duration::from_millis(100))
            .open()?;
        // Assert DTR so the CDC ACM device regards the host as "connected" —
        // the firmware's tud_cdc_connected() gates the console task on it
        // (without this, OTG CDC ports never answer the console).
        let _ = port.write_data_terminal_ready(true);
        // Native USB CDC needs a brief host-ready interval after DTR on some
        // enumerations; without it the first status request can disappear.
        thread::sleep(Duration::from_millis(25));
        Ok(Self {
            _io_guard: io_guard,
            port,
        })
    }

    /// Send a console command, read until the `ftmcs>` prompt, return the
    /// output with the echoed command line and prompt stripped.
    pub fn command(&mut self, cmd: &str) -> Result<String> {
        // M1: reject injected newlines.
        if cmd.contains('\n') || cmd.contains('\r') {
            return Err(anyhow!("command contains newline"));
        }
        // Drain leftover bytes from any prior command.
        let _ = self.read_drain(Duration::from_millis(40));
        self.port.write_all(format!("{}\n", cmd).as_bytes())?;
        self.port.flush()?;

        /* Camera mode changes reinitialise the sensor, which takes several
         * seconds at VGA and longer at higher resolutions. A 3 s cap cut the
         * reply off mid-init, so the caller saw a truncated response with no
         * prompt and reported "command returned 1" on a command that was in
         * fact still running. The loop still exits as soon as the prompt
         * arrives, so a fast command pays nothing for the larger ceiling. */
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 256];
        let mut idle = 0u32;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            if buf.windows(PROMPT.len()).any(|w| w == PROMPT) {
                break;
            }
            match self.port.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 64 * 1024 {
                        return Err(anyhow!("serial response exceeded 64 KiB without a prompt"));
                    }
                    idle = 0;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    idle += 1;
                    if idle >= 8 {
                        break; // ~800 ms idle after the last byte
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        if !buf.windows(PROMPT.len()).any(|w| w == PROMPT) {
            let partial = String::from_utf8_lossy(&buf);
            return Err(anyhow!(
                "timeout waiting for prompt{}",
                if partial.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", partial.trim().chars().take(160).collect::<String>())
                }
            ));
        }
        Ok(clean_response(&String::from_utf8_lossy(&buf), cmd))
    }

    pub fn status(&mut self) -> Result<StatusResponse> {
        let out = self.command("status")?;
        parse_status(&out).ok_or_else(|| anyhow!("could not parse status: {:?}", out))
    }

    fn read_drain(&mut self, dur: Duration) -> Result<()> {
        let deadline = Instant::now() + dur;
        let mut buf = [0u8; 256];
        while Instant::now() < deadline {
            match self.port.read(&mut buf) {
                Ok(_) => {}
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// Strip the trailing prompt + the echoed command line from a raw response.
pub fn clean_response(raw: &str, cmd: &str) -> String {
    let without_prompt = raw.replace("ftmcs>", "");
    let cmd_trim = cmd.trim();
    let lines: Vec<&str> = without_prompt
        .lines()
        .map(|l| l.trim_matches(|c| c == '\r' || c == '\n' || c == '\t' || c == ' '))
        .filter(|l| !l.is_empty() && *l != cmd_trim)
        .collect();
    lines.join("\n")
}

/// Parse the `status` output: a `role=... node_id=...` line + an optional
/// `model: valid=... drift_ppm=... resid_ns_std=... resid_ns_max=... r2=...
/// rtt_med_ns=...` line.
pub fn parse_status(text: &str) -> Option<StatusResponse> {
    let role_re = Regex::new(r"role=(\w+)\s+node_id=(\d+)").ok()?;
    let model_re = Regex::new(
        r"model:\s*valid=(\d+)\s+rev=\d+\s+inliers=\d+/\d+\s+drift_ppm=([-\d.]+)\s+resid_ns_std=([\d.]+)\s+resid_ns_max=([\d.]+)\s+r2=([\d.]+)\s+rtt_med_ns=([\d.]+)",
    )
    .ok()?;
    let leader_re = Regex::new(r"leader_id=(\d+)").ok()?;
    let fw_re = Regex::new(r"fw_proto=(\d+)").ok()?;

    let mut role = String::new();
    let mut node_id = None;
    for line in text.lines() {
        if let Some(c) = role_re.captures(line) {
            role = c.get(1)?.as_str().to_string();
            node_id = c.get(2).and_then(|m| m.as_str().parse::<u8>().ok());
            break;
        }
    }
    if role.is_empty() {
        return None;
    }

    let mut resp = StatusResponse {
        role,
        node_id,
        leader_id: leader_re
            .captures(text)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<u8>().ok()),
        firmware_protocol: fw_re
            .captures(text)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<u16>().ok()),
        model_valid: false,
        drift_ppm: None,
        resid_ns_std: None,
        resid_ns_max: None,
        r2: None,
        rtt_med_ns: None,
        sync_age_ms: None,
        mac: Regex::new(r"\bmac=([0-9a-f]{12})\b").ok()?.captures(text).map(|c| c[1].to_string()),
    };
    for line in text.lines() {
        if let Some(c) = model_re.captures(line) {
            resp.model_valid = c.get(1).map(|m| m.as_str() == "1").unwrap_or(false);
            resp.drift_ppm = c.get(2).and_then(|m| m.as_str().parse().ok());
            resp.resid_ns_std = c.get(3).and_then(|m| m.as_str().parse().ok());
            resp.resid_ns_max = c.get(4).and_then(|m| m.as_str().parse().ok());
            resp.r2 = c.get(5).and_then(|m| m.as_str().parse().ok());
            resp.rtt_med_ns = c.get(6).and_then(|m| m.as_str().parse().ok());
            break;
        }
    }
    /* The model stays "valid" in firmware after ranging stops; the node's
     * clock gate then drops every frame older than 30 s. Report that truth. */
    resp.sync_age_ms = Regex::new(r"last_report_age_ms=(-?\d+)").ok()?
        .captures(text)
        .and_then(|c| c.get(1)?.as_str().parse().ok());
    if resp.sync_age_ms.is_some_and(|age| !(0..=SYNC_STALE_MS).contains(&age)) {
        resp.model_valid = false;
    }
    Some(resp)
}

/// Matches the firmware's 30 s model-age gate in sample_mac_clock().
pub const SYNC_STALE_MS: i64 = 30_000;

#[cfg(test)]
mod sync_age_tests {
    use super::*;
    const BASE: &str = "role=NODE node_id=1 leader_id=255 fw_proto=1\nmodel: valid=1 rev=429 inliers=64/64 drift_ppm=-5.137 resid_ns_std=3.32 resid_ns_max=8.54 r2=1.000000 rtt_med_ns=21.9\n";
    #[test]
    fn stale_ranging_invalidates_model() {
        let fresh = parse_status(&format!("{BASE}sync: last_report_age_ms=900 rearms=0\n")).unwrap();
        assert!(fresh.model_valid);
        assert_eq!(fresh.sync_age_ms, Some(900));
        let stale = parse_status(&format!("{BASE}sync: last_report_age_ms=35292943 rearms=0\n")).unwrap();
        assert!(!stale.model_valid, "a 9 h old fit must not read as synced");
        let never = parse_status(&format!("{BASE}sync: last_report_age_ms=-1 rearms=0\n")).unwrap();
        assert!(!never.model_valid);
        let old_fw = parse_status(BASE).unwrap();
        assert!(old_fw.model_valid && old_fw.sync_age_ms.is_none(), "old firmware keeps old behaviour");
        assert_eq!(parse_status(&BASE.replace("fw_proto=1", "fw_proto=1 mac=68ee8f4b628c")).unwrap().mac.as_deref(), Some("68ee8f4b628c"));
        assert!(old_fw.mac.is_none());
    }
}
