//! Long-lived NodeRegistry: periodically re-scans USB-CDC + Wi-Fi, merges by
//! node_id, and dispatches commands to a node over its preferred channel
//! (USB-CDC when available, Wi-Fi TCP:8081 otherwise). The Tauri app holds one
//! of these in managed state, drives `poll()` from a background thread, and
//! exposes `send_command` via `#[tauri::command]`.

use anyhow::{anyhow, Result};

use crate::net::NetworkSession;
use crate::node::{
    discover_net, discover_net_subnet, discover_udp, discover_usb, merge, Connection, NodeState,
};
use crate::serial::{enumerate_node_ports, SerialSession};
use std::collections::HashMap;
use std::time::Duration;

fn prefer_queried_status(mut beacons: Vec<NodeState>, queried: Vec<NodeState>) -> Vec<NodeState> {
    for node in queried {
        if let Some(existing) = beacons.iter_mut().find(|candidate| {
            (node.node_id.is_some() && candidate.node_id == node.node_id)
                || (node.ip.is_some() && candidate.ip == node.ip)
        }) {
            /* A discovery beacon carries identity only and therefore uses a
             * deliberately invalid placeholder clock model. Replace the whole
             * row with the active `status` result so Studio never presents
             * that placeholder as the node's real synchronization state. */
            *existing = node;
        } else {
            beacons.push(node);
        }
    }
    beacons.sort_by_key(|node| node.node_id.unwrap_or(u8::MAX));
    beacons
}

pub struct NodeRegistry {
    nodes: Vec<NodeState>,
    wifi_misses: HashMap<u8, u8>,
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            wifi_misses: HashMap::new(),
        }
    }

    /// One discovery cycle: scan USB-CDC/UART, listen for identity beacons,
    /// and only scan the Wi-Fi subnet as a compatibility fallback for older
    /// firmware that does not emit UDP discovery yet.
    /// This is pure I/O — call it OUTSIDE any lock, then `update()` to swap.
    pub fn discover(wifi_base: &str) -> Vec<NodeState> {
        let usb = discover_usb();
        let net = if wifi_base.is_empty() {
            Vec::new()
        } else {
            let beacons = discover_udp(Duration::from_millis(700));
            if beacons.is_empty() {
                discover_net_subnet(wifi_base)
            } else {
                let hosts: Vec<String> =
                    beacons.iter().filter_map(|node| node.ip.clone()).collect();
                prefer_queried_status(beacons, discover_net(&hosts))
            }
        };
        merge(usb, net)
    }

    /// Quick swap of the node list (call under lock, no I/O).
    pub fn update(&mut self, mut nodes: Vec<NodeState>) -> Vec<NodeState> {
        // A COM port can be temporarily unavailable to us (another serial
        // client, driver settling after enumeration, etc.). If Windows still
        // reports that exact port as present, keep its previously verified
        // association instead of degrading the node to Wi-Fi-only for a poll.
        let present_ports: Vec<String> =
            enumerate_node_ports().into_iter().map(|p| p.name).collect();

        for node in &mut nodes {
            if let Some(id) = node.node_id {
                if let Some(old) = self.nodes.iter().find(|old| old.node_id == Some(id)) {
                    if node.ip.is_none() {
                        node.ip = old.ip.clone();
                    }
                    if node.ip.is_some() && node.usb_port.is_some() {
                        node.connection = Connection::Both;
                    }
                }
            }
            if node.usb_port.is_some() {
                continue;
            }
            let Some(id) = node.node_id else { continue };
            let Some(old) = self.nodes.iter().find(|old| old.node_id == Some(id)) else {
                continue;
            };
            let Some(port) = old.usb_port.as_ref() else {
                continue;
            };
            if present_ports.iter().any(|present| present == port) {
                node.usb_port = Some(port.clone());
                node.key = port.clone();
                node.connection = Connection::Both;
            }
        }

        // If status failed on a USB-only node and it has no network result to
        // reconcile against, retain its last verified row while the port is
        // still physically enumerated.
        for old in &self.nodes {
            let Some(port) = old.usb_port.as_ref() else {
                continue;
            };
            let represented =
                old.node_id.is_some() && nodes.iter().any(|node| node.node_id == old.node_id);
            if !represented && present_ports.iter().any(|present| present == port) {
                nodes.push(old.clone());
            }
        }

        /* UDP beacons are intentionally lossy and a camera burst can hide one
         * 700 ms discovery window. Do not make a verified Wi-Fi node vanish
         * (or reject an in-flight frame request) on a single missed cycle.
         * Retain it for three 5 s polls; a fresh beacon immediately resets the
         * grace counter. Commands still fail normally if the address is truly
         * unreachable. */
        for node in &nodes {
            if let Some(id) = node.node_id {
                self.wifi_misses.remove(&id);
            }
        }
        for old in &self.nodes {
            let Some(id) = old.node_id else { continue };
            if old.ip.is_none() || nodes.iter().any(|node| node.node_id == Some(id)) {
                continue;
            }
            let missed = self.wifi_misses.entry(id).or_insert(0);
            *missed = missed.saturating_add(1);
            if *missed <= 3 {
                nodes.push(old.clone());
            } else {
                self.wifi_misses.remove(&id);
            }
        }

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
            .or_else(|| {
                self.nodes
                    .iter()
                    .find(|n| n.usb_port.as_deref() == Some(key))
            })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial::StatusResponse;

    fn node(model_valid: bool, drift_ppm: Option<f64>) -> NodeState {
        NodeState {
            key: "net@192.168.137.20".into(),
            role: "INITIATOR".into(),
            node_id: Some(1),
            ip: Some("192.168.137.20".into()),
            usb_port: None,
            connection: Connection::Wifi,
            status: Some(StatusResponse {
                role: "INITIATOR".into(),
                node_id: Some(1),
                leader_id: Some(0),
                firmware_protocol: Some(1),
                model_valid,
                drift_ppm,
                resid_ns_std: drift_ppm,
                resid_ns_max: drift_ppm,
                r2: drift_ppm,
                rtt_med_ns: drift_ppm,
            }),
        }
    }

    #[test]
    fn active_status_replaces_beacon_clock_placeholder() {
        let result = prefer_queried_status(vec![node(false, None)], vec![node(true, Some(1.25))]);
        let status = result[0].status.as_ref().unwrap();
        assert!(status.model_valid);
        assert_eq!(status.drift_ppm, Some(1.25));
    }
}
