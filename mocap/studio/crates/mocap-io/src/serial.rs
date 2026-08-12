//! USB-CDC / UART serial console client for ftm_clocksync nodes.
//!
//! Protocol: write `<cmd>\n`, the firmware echoes the command, prints output,
//! then emits the `ftmcs>` prompt. We read until the prompt (or idle) and strip
//! the echoed line + prompt.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use regex::Regex;
use serde::Serialize;
use serialport::{SerialPort, SerialPortType};

/// WCH CH343 USB-UART bridge — the board's "UART" USB-C port.
pub const VID_CH343: u16 = 0x1A86;
/// Espressif — the native USB-JTAG **and** the composite CDC ACM on the OTG
/// port. (The Python studio had a typo here — `0x3037` — which is why OTG nodes
/// were never detected as USB. `0x303A` is Espressif's real VID.)
pub const VID_ESPRESSIF: u16 = 0x303A;

pub const BAUD: u32 = 115_200;
const PROMPT: &[u8] = b"ftmcs>";

#[derive(Debug, Clone, Serialize)]
pub struct StatusResponse {
    pub role: String,
    pub node_id: Option<u8>,
    pub model_valid: bool,
    pub drift_ppm: Option<f64>,
    pub resid_ns_std: Option<f64>,
    pub resid_ns_max: Option<f64>,
    pub r2: Option<f64>,
    pub rtt_med_ns: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct PortInfo {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
}

/// List COM ports that look like one of our nodes (CH343 UART bridge or
/// Espressif USB-JTAG / composite CDC).
pub fn enumerate_node_ports() -> Vec<PortInfo> {
    let mut out = Vec::new();
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            if let SerialPortType::UsbPort(usb) = &p.port_type {
                if usb.vid == VID_CH343 || usb.vid == VID_ESPRESSIF {
                    out.push(PortInfo {
                        name: p.port_name.clone(),
                        vid: usb.vid,
                        pid: usb.pid,
                        serial: usb.serial_number.clone(),
                        product: usb.product.clone(),
                    });
                }
            }
        }
    }
    out
}

pub struct SerialSession {
    port: Box<dyn SerialPort>,
}

impl SerialSession {
    pub fn open(name: &str) -> Result<Self> {
        let mut port = serialport::new(name, BAUD)
            .timeout(Duration::from_millis(100))
            .open()?;
        // Assert DTR so the CDC ACM device regards the host as "connected" —
        // the firmware's tud_cdc_connected() gates the console task on it
        // (without this, OTG CDC ports never answer the console).
        let _ = port.write_data_terminal_ready(true);
        Ok(Self { port })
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

        let deadline = Instant::now() + Duration::from_secs(3);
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
        model_valid: false,
        drift_ppm: None,
        resid_ns_std: None,
        resid_ns_max: None,
        r2: None,
        rtt_med_ns: None,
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
    Some(resp)
}
