//! Node discovery + registry: find nodes on USB-CDC and Wi-Fi, merge by node_id.
//!
//! (The long-lived polling NodeRegistry — with 5 s status refresh + live
//! telemetry attach — is phase 4 when this is wired into the Tauri app. Phase 1
//! exposes the one-shot discover/merge helpers used by `io-probe`.)

use serde::Serialize;

use crate::net::NetworkSession;
use crate::serial::{enumerate_node_ports, SerialSession, StatusResponse};

#[derive(Debug, Clone, Serialize)]
pub enum Connection {
    Usb,
    Wifi,
    Both,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeState {
    /// Stable key: COM port name for USB nodes, `net@<ip>` for Wi-Fi-only.
    pub key: String,
    pub role: String,
    pub node_id: Option<u8>,
    pub ip: Option<String>,
    pub usb_port: Option<String>,
    pub connection: Connection,
    pub status: Option<StatusResponse>,
}

/// Scan USB-CDC/UART ports; for each that's a node, run `status`.
pub fn discover_usb() -> Vec<NodeState> {
    let mut nodes = Vec::new();
    for p in enumerate_node_ports() {
        match SerialSession::open(&p.name) {
            Ok(mut s) => match s.status() {
                Ok(st) => nodes.push(NodeState {
                    key: p.name.clone(),
                    role: st.role.clone(),
                    node_id: st.node_id,
                    ip: None,
                    usb_port: Some(p.name.clone()),
                    connection: Connection::Usb,
                    status: Some(st),
                }),
                Err(e) => eprintln!("(USB {} status failed: {})", p.name, e),
            },
            Err(e) => eprintln!("(USB {} open failed: {})", p.name, e),
        }
    }
    nodes
}

/// Probe the given IPs over Wi-Fi TCP:8081; run `status` on each that answers.
pub fn discover_net(hosts: &[String]) -> Vec<NodeState> {
    let mut nodes = Vec::new();
    for h in hosts {
        let trimmed = h.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ns = NetworkSession::new(trimmed);
        match ns.status() {
            Ok(st) => nodes.push(NodeState {
                key: format!("net@{}", trimmed),
                role: st.role.clone(),
                node_id: st.node_id,
                ip: Some(trimmed.to_string()),
                usb_port: None,
                connection: Connection::Wifi,
                status: Some(st),
            }),
            Err(_) => {} // not reachable on this IP
        }
    }
    nodes
}

/// Merge Wi-Fi nodes into the USB list by node_id. A node on both →
/// Connection::Both, USB port name kept as the key, IP added.
pub fn merge(mut usb: Vec<NodeState>, net: Vec<NodeState>) -> Vec<NodeState> {
    for n in net {
        if let Some(id) = n.node_id {
            if let Some(u) = usb.iter_mut().find(|u| u.node_id == Some(id)) {
                u.ip = n.ip.clone();
                u.connection = Connection::Both;
                if u.status.is_none() {
                    u.status = n.status;
                }
                continue;
            }
        }
        usb.push(n);
    }
    usb
}
