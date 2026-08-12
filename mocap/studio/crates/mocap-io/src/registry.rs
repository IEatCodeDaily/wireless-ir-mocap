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
    /// This is pure I/O — call it OUTSIDE any lock, then `update()` to swap.
    pub fn discover(wifi_base: &str) -> Vec<NodeState> {
        let usb = discover_usb();
        let net = if wifi_base.is_empty() {
            Vec::new()
        } else {
            let hosts = scan_subnet_port(wifi_base, 8081, 250);
            discover_net(&hosts)
        };
        merge(usb, net)
    }

    /// Quick swap of the node list (call under lock, no I/O).
    pub fn update(&mut self, nodes: Vec<NodeState>) -> Vec<NodeState> {
        self.nodes = nodes;
        self.nodes.clone()
    }

    pub fn snapshot(&self) -> &[NodeState] {
        &self.nodes
    }

    /// Look up a node by key/usb_port/ip and return its channel info
    /// (usb_port, ip) for the caller to do I/O lock-free.
    pub fn channel_info(&self, key: &str) -> Option<(Option<String>, Option<String>)> {
        let node = self
            .nodes
            .iter()
            .find(|n| n.key == key)
            .or_else(|| self.nodes.iter().find(|n| n.usb_port.as_deref() == Some(key)))
            .or_else(|| self.nodes.iter().find(|n| n.ip.as_deref() == Some(key)))?;
        Some((node.usb_port.clone(), node.ip.clone()))
    }

    /// Send a console command (convenience — prefer channel_info + I/O outside
    /// lock in performance-critical paths). Prefers USB-CDC; falls back to Wi-Fi.
    pub fn send_command(&self, key: &str, cmd: &str) -> Result<String> {
        let (usb_port, ip) = self
            .channel_info(key)
            .ok_or_else(|| anyhow!("node not found: {key}"))?;
        if let Some(port) = &usb_port {
            if let Ok(mut s) = SerialSession::open(port) {
                match s.command(cmd) {
                    Ok(out) => return Ok(out),
                    Err(_) => {} // fall through to Wi-Fi
                }
            }
        }
        if let Some(ip) = ip {
            return NetworkSession::new(ip).command(cmd);
        }
        Err(anyhow!("no available channel for node {key}"))
    }
}

impl Default for NodeRegistry {
    fn default() -> Self {
        Self::new()
    }
}
