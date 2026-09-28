//! Node discovery + registry: find nodes on USB-CDC and Wi-Fi, merge by node_id.
//!
//! (The long-lived polling NodeRegistry — with 5 s status refresh + live
//! telemetry attach — is phase 4 when this is wired into the Tauri app. Phase 1
//! exposes the one-shot discover/merge helpers used by `io-probe`.)

use serde::Serialize;
use std::net::UdpSocket;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::net::NetworkSession;
use crate::serial::{enumerate_node_ports, SerialSession, StatusResponse};

fn usb_identity_node_id(serial: Option<&str>, product: Option<&str>) -> Option<u8> {
    [serial, product].into_iter().flatten().find_map(|value| {
        let value = value.trim();
        let suffix = value
            .strip_prefix("FTMCS-")
            .or_else(|| value.strip_prefix("FTMCS Node "))
            .or_else(|| value.strip_prefix("FTMCS Camera "))?;
        suffix.parse::<u8>().ok()
    })
}

fn provisional_usb_node(
    port: &crate::serial::PortInfo,
    reason: &anyhow::Error,
) -> Option<NodeState> {
    let node_id = usb_identity_node_id(port.serial.as_deref(), port.product.as_deref())?;
    eprintln!(
        "(USB {} console unavailable: {}; identified as node {} from USB descriptor)",
        port.name, reason, node_id
    );
    Some(NodeState {
        key: port.name.clone(),
        role: "UNKNOWN".to_string(),
        node_id: Some(node_id),
        ip: None,
        usb_port: Some(port.name.clone()),
        connection: Connection::Usb,
        status: None,
    })
}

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
                Err(e) => {
                    if let Some(node) = provisional_usb_node(&p, &e) {
                        nodes.push(node);
                    } else {
                        eprintln!("(USB {} status failed: {})", p.name, e);
                    }
                }
            },
            Err(e) => {
                if let Some(node) = provisional_usb_node(&p, &e) {
                    nodes.push(node);
                } else {
                    eprintln!("(USB {} open failed: {})", p.name, e);
                }
            }
        }
    }
    nodes
}

/// Probe the given IPs over Wi-Fi TCP:8081; run `status` on each that answers.
pub fn discover_net(hosts: &[String]) -> Vec<NodeState> {
    hosts
        .iter()
        .filter_map(|host| discover_host(host))
        .collect()
}

fn discover_host(host: &str) -> Option<NodeState> {
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    let st = NetworkSession::new(host).status().ok()?;
    Some(NodeState {
        key: format!("net@{host}"),
        role: st.role.clone(),
        node_id: st.node_id,
        ip: Some(host.to_string()),
        usb_port: None,
        connection: Connection::Wifi,
        status: Some(st),
    })
}

const DISCOVERY_PORT: u16 = 7778;
const DISCOVERY_MAGIC: &str = "FTMCS_DISCOVERY";

fn parse_discovery(payload: &[u8], ip: &str) -> Option<NodeState> {
    let text = std::str::from_utf8(payload).ok()?.trim();
    let fields: Vec<&str> = text.split(',').collect();
    if fields.len() != 8 || fields[0] != DISCOVERY_MAGIC || fields[1] != "1" {
        return None;
    }
    let node_id = fields[2].parse::<u8>().ok()?;
    let leader_id = fields[3].parse::<u8>().ok()?;
    let role = match fields[4] {
        /* e46027f made every node a plain STA ("NODE"); older builds still
         * report MASTER/INITIATOR. Accept all three so mixed fleets resolve. */
        "NODE" | "MASTER" | "INITIATOR" => fields[4].to_string(),
        _ => return None,
    };
    let firmware_protocol = fields[5].parse::<u16>().ok()?;
    if fields[6].parse::<u16>().ok()? != 8081 || fields[7].parse::<u16>().ok()? != 8082 {
        return None;
    }
    Some(NodeState {
        key: format!("net@{ip}"),
        role: role.clone(),
        node_id: Some(node_id),
        ip: Some(ip.to_string()),
        usb_port: None,
        connection: Connection::Wifi,
        status: Some(StatusResponse {
            role,
            node_id: Some(node_id),
            leader_id: Some(leader_id),
            firmware_protocol: Some(firmware_protocol),
            model_valid: false,
            drift_ppm: None,
            resid_ns_std: None,
            resid_ns_max: None,
            r2: None,
            rtt_med_ns: None,
            sync_age_ms: None,
            mac: None,
        }),
    })
}

/// Listen for identity beacons. The UDP source address is authoritative for
/// the node's current hotspot IP; no /24 probing or active camera mode is
/// required. Duplicate beacons replace the prior row for that node ID.
pub fn discover_udp(window: Duration) -> Vec<NodeState> {
    let Ok(socket) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) else {
        return Vec::new();
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
    let deadline = Instant::now() + window;
    let mut nodes: Vec<NodeState> = Vec::new();
    let mut buf = [0u8; 256];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, peer)) => {
                if let Some(node) = parse_discovery(&buf[..n], &peer.ip().to_string()) {
                    if let Some(existing) = nodes.iter_mut().find(|n| n.node_id == node.node_id) {
                        *existing = node;
                    } else {
                        nodes.push(node);
                    }
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::TimedOut
                    || error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
    }
    nodes.sort_by_key(|node| node.node_id.unwrap_or(u8::MAX));
    nodes
}

/// Discover a /24 by issuing the real `status` exchange on the first TCP
/// connection. The old connect-only port scan immediately closed its socket
/// and then opened a second one for status; on the firmware's single-client
/// server that could occupy the only client slot until its receive timeout and
/// make a healthy node appear intermittent.
pub fn discover_net_subnet(base: &str) -> Vec<NodeState> {
    let targets: Vec<String> = (1..255u16).map(|i| format!("{base}.{i}")).collect();
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        /* Four targets per worker caps the worst-case initial scan near two
         * seconds with the 500 ms TCP connect timeout, without creating one
         * OS thread per address. */
        for chunk in targets.chunks(4) {
            let found = &found;
            scope.spawn(move || {
                for host in chunk {
                    if let Some(node) = discover_host(host) {
                        found.lock().unwrap().push(node);
                    }
                }
            });
        }
    });
    let mut nodes = found.into_inner().unwrap();
    nodes.sort_by_key(|node| node.node_id.unwrap_or(u8::MAX));
    nodes
}

/// Merge Wi-Fi nodes into the USB list by node_id. A node on both →
/// Connection::Both, USB port name kept as the key, IP added.
fn mac(n: &NodeState) -> Option<&str> { n.status.as_ref()?.mac.as_deref() }

pub(crate) fn different_boards(a: &NodeState, b: &NodeState) -> bool {
    matches!((mac(a), mac(b)), (Some(x), Some(y)) if x != y)
}

pub fn merge(mut usb: Vec<NodeState>, net: Vec<NodeState>) -> Vec<NodeState> {
    for n in net {
        if let Some(id) = n.node_id {
            // Same slot but a different board (a spare still holding a used id) must stay its own row.
            if let Some(u) = usb.iter_mut().find(|u| u.node_id == Some(id) && !different_boards(u, &n)) {
                u.ip = n.ip.clone();
                u.connection = Connection::Both;
                if u.status.is_none() {
                    u.role = n.role.clone();
                    u.status = n.status;
                }
                continue;
            }
        }
        usb.push(n);
    }
    /* Windows COM enumeration order changes when composite devices reconnect.
     * Keep every Studio consumer stable by sorting on the persistent node ID,
     * with the transport key only as a deterministic fallback. */
    usb.sort_by(|a, b| {
        a.node_id
            .unwrap_or(u8::MAX)
            .cmp(&b.node_id.unwrap_or(u8::MAX))
            .then_with(|| a.key.cmp(&b.key))
    });
    usb
}

#[cfg(test)]
mod tests {
    use super::{merge, parse_discovery, usb_identity_node_id, Connection, NodeState};

    fn board(key: &str, id: u8, mac: Option<&str>, usb: bool) -> NodeState {
        let mut status = crate::serial::parse_status("role=NODE node_id=0 leader_id=255 fw_proto=1").unwrap();
        status.mac = mac.map(str::to_string);
        NodeState { key: key.into(), role: "NODE".into(), node_id: Some(id), ip: (!usb).then(|| "192.168.137.43".into()),
            usb_port: usb.then(|| key.into()), connection: if usb { Connection::Usb } else { Connection::Wifi }, status: Some(status) }
    }

    #[test]
    fn spare_board_with_a_used_id_keeps_its_own_row() {
        // ponytail: 628C on USB still holds node_id 0; the rig's node 0 is 3344 on Wi-Fi.
        let rows = merge(vec![board("COM10", 0, Some("68ee8f4b628c"), true)], vec![board("net@192.168.137.43", 0, Some("aabbccdd3344"), false)]);
        assert_eq!(rows.len(), 2);
        let same = merge(vec![board("COM10", 0, Some("68ee8f4b628c"), true)], vec![board("net@192.168.137.43", 0, Some("68ee8f4b628c"), false)]);
        assert!(same.len() == 1 && matches!(same[0].connection, Connection::Both));
        let old_fw = merge(vec![board("COM10", 0, None, true)], vec![board("net@192.168.137.43", 0, Some("aabbccdd3344"), false)]);
        assert_eq!(old_fw.len(), 1, "no MAC on one side: keep the old id pairing");
    }

    #[test]
    fn parses_node_id_from_composite_usb_descriptors() {
        assert_eq!(usb_identity_node_id(Some("FTMCS-0"), None), Some(0));
        assert_eq!(usb_identity_node_id(Some("FTMCS-2"), None), Some(2));
        assert_eq!(usb_identity_node_id(None, Some("FTMCS Camera 1")), Some(1));
        assert_eq!(usb_identity_node_id(Some("unrelated"), None), None);
    }

    #[test]
    fn parses_udp_identity_beacon_and_source_ip() {
        let node = parse_discovery(
            b"FTMCS_DISCOVERY,1,2,0,INITIATOR,2,8081,8082",
            "192.168.137.179",
        )
        .unwrap();
        assert_eq!(node.node_id, Some(2));
        assert_eq!(node.ip.as_deref(), Some("192.168.137.179"));
        assert_eq!(node.status.unwrap().leader_id, Some(0));

        // e46027f fleet: every node reports the plain "NODE" role.
        let node = parse_discovery(
            b"FTMCS_DISCOVERY,1,2,255,NODE,1,8081,8082",
            "192.168.137.180",
        )
        .unwrap();
        assert_eq!(node.role, "NODE");
        assert_eq!(node.status.unwrap().leader_id, Some(255));
    }

    #[test]
    fn rejects_unrelated_udp_packets() {
        assert!(parse_discovery(b"M,INITIATOR,2,7,0,0,0,0", "192.168.137.179").is_none());
    }
}
