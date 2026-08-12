//! UDP :7777 telemetry listener for node clock-sync health rows.
//!
//! Rows start with `S,`/`M,`/`F,`. We parse defensively (the firmware's exact
//! schema has some unused columns) and surface node_id + the raw line so the
//! caller can pick out drift/residuals/r2/rtt.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use serde::Serialize;

pub const TELEMETRY_PORT: u16 = 7777;

#[derive(Debug, Clone, Serialize)]
pub struct TelemetryRow {
    pub kind: String,
    pub node_id: Option<u32>,
    pub raw: String,
}

pub fn parse_row(line: &str) -> Option<TelemetryRow> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let kind = line.chars().next()?;
    if kind != 'S' && kind != 'M' && kind != 'F' {
        return None;
    }
    let parts: Vec<&str> = line.split(',').collect();
    if parts.len() < 7 {
        return None;
    }
    let node_id = parts
        .get(2)
        .and_then(|s| s.trim().parse::<u32>().ok());
    Some(TelemetryRow {
        kind: kind.to_string(),
        node_id,
        raw: line.to_string(),
    })
}

/// Bind `0.0.0.0:7777` and collect rows for `duration`. Returns an empty vec
/// (with a printed warning) if the port can't be bound — e.g. the Python studio
/// is still holding it, or the nodes send telemetry to a non-PC destination.
pub fn listen_for(duration: Duration) -> Vec<TelemetryRow> {
    let socket = match UdpSocket::bind(("0.0.0.0", TELEMETRY_PORT)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "(UDP :{} bind failed: {} — is the Python studio still up, or nodes sending to a non-PC dest?)",
                TELEMETRY_PORT, e
            );
            return Vec::new();
        }
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
    let deadline = Instant::now() + duration;
    let mut rows = Vec::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, _addr)) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                for line in text.lines() {
                    if let Some(row) = parse_row(line) {
                        rows.push(row);
                    }
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    rows
}
