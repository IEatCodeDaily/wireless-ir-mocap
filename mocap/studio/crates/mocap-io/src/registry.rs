//! Long-lived NodeRegistry: periodically re-scans USB-CDC + Wi-Fi, merges by
//! node_id, and dispatches commands to a node over its preferred channel
//! (USB-CDC when available, Wi-Fi TCP:8081 otherwise). The Tauri app holds one
//! of these in managed state, drives `poll()` from a background thread, and
//! exposes `send_command` via `#[tauri::command]`.

use anyhow::{anyhow, Result};

use crate::net::NetworkSession;
use crate::node::{discover_net, discover_usb, merge, NodeState};
use crate::scan::scan_subnet_port;
use crate::serial::SerialSession;

pub struct NodeRegistry {
    nodes: Vec<NodeState>,
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    /// One discovery cycle: scan USB-CDC/UART, scan the Wi-Fi subnet, merge.
    /// `wifi_base` is the first three octets (e.g. "192.168.137"); pass an
    /// empty string to skip the Wi-Fi scan.
    pub fn poll(&mut self, wifi_base: &str) -> Vec<NodeState> {
        let usb = discover_usb();
        let net = if wifi_base.is_empty() {
            Vec::new()
        } else {
            let hosts = scan_subnet_port(wifi_base, 8081, 250);
            let host_strs: Vec<String> = hosts.into_iter().collect();
            discover_net(&host_strs)
        };
        self.nodes = merge(usb, net);
        self.nodes.clone()
    }

    pub fn snapshot(&self) -> &[NodeState] {
        &self.nodes
    }

    /// Send a console command to a node, looking it up by key, USB port, or IP.
    /// Prefers USB-CDC; falls back to Wi-Fi TCP:8081.
    pub fn send_command(&self, key: &str, cmd: &str) -> Result<String> {
        let node = self
            .nodes
            .iter()
            .find(|n| n.key == key)
            .or_else(|| self.nodes.iter().find(|n| n.usb_port.as_deref() == Some(key)))
            .or_else(|| self.nodes.iter().find(|n| n.ip.as_deref() == Some(key)));
        let node = node.ok_or_else(|| anyhow!("node not found: {key}"))?;

        if let Some(port) = &node.usb_port {
            if let Ok(mut s) = SerialSession::open(port) {
                return s.command(cmd);
            }
        }
        if let Some(ip) = &node.ip {
            return NetworkSession::new(ip.clone()).command(cmd);
        }
        Err(anyhow!("no available channel for node {key}"))
    }
}

impl Default for NodeRegistry {
    fn default() -> Self {
        Self::new()
    }
}
