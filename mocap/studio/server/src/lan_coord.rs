//! Relay for the open MLAN coordination protocol.
//!
//! Some hotspot/access-point implementations isolate wireless clients. Nodes
//! still broadcast normally, while Studio validates and unicasts the exact
//! packet to the other discovered node addresses. It never interprets leader
//! election or modifies sequence numbers, so the firmware remains usable with
//! any conforming relay implementation.

use mocap_io::NodeRegistry;
use parking_lot::Mutex;
use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

pub const PORT: u16 = 7779;

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

pub fn valid_packet(packet: &[u8]) -> Option<u8> {
    if packet.len() < 24
        || packet.len() > 40
        || &packet[..4] != b"MLAN"
        || packet[4] != 1
        || usize::from(packet[6]) != packet.len()
        || packet[7] != 0
        || packet[10] != 0
        || packet[11] != 0
    {
        return None;
    }
    let expected = match packet[5] {
        1 => 24,
        2 => 32,
        3 => 28,
        4 => 40,
        _ => return None,
    };
    if packet.len() != expected || packet[8] >= 16 || (packet[9] >= 16 && packet[9] != 0xff) {
        return None;
    }
    if packet[5] == 2
        && (packet[9] != packet[8] || packet[26] == 0 || packet[26] > 14 || packet[27] > 1)
    {
        return None;
    }
    // Clock epoch: six-byte responder BSSID, two reserved zero bytes,
    // then an extended MAC clock in microseconds. Relay it unchanged.
    if packet[5] == 4 && (packet[26] != 0 || packet[27] != 0) {
        return None;
    }
    let crc_offset = packet.len() - 4;
    let expected_crc = u32::from_le_bytes(packet[crc_offset..].try_into().ok()?);
    (crc32_ieee(&packet[..crc_offset]) == expected_crc).then_some(packet[8])
}

pub fn start_relay(registry: Arc<Mutex<NodeRegistry>>) {
    std::thread::spawn(move || {
        let socket = match UdpSocket::bind(("0.0.0.0", PORT)) {
            Ok(socket) => socket,
            Err(error) => {
                tracing::warn!(%error, "LAN coordination relay bind failed");
                return;
            }
        };
        let _ = socket.set_read_timeout(Some(Duration::from_secs(1)));
        let mut packet = [0u8; 64];
        let mut invalid = 0u64;
        let mut unknown_source = 0u64;
        tracing::info!(port = PORT, "LAN coordination relay listening");
        loop {
            let (length, source) = match socket.recv_from(&mut packet) {
                Ok(received) => received,
                Err(error)
                    if error.kind() == std::io::ErrorKind::TimedOut
                        || error.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, "LAN coordination relay receive failed");
                    continue;
                }
            };
            let Some(sender_id) = valid_packet(&packet[..length]) else {
                invalid += 1;
                if invalid.is_power_of_two() {
                    tracing::warn!(invalid, source = %source, "discarding invalid MLAN packet");
                }
                continue;
            };

            let peers: Vec<(u8, IpAddr)> = {
                let registry = registry.lock();
                registry
                    .snapshot()
                    .iter()
                    .filter_map(|node| Some((node.node_id?, node.ip.as_deref()?.parse().ok()?)))
                    .collect()
            };
            if !peers
                .iter()
                .any(|(id, ip)| *id == sender_id && *ip == source.ip())
            {
                unknown_source += 1;
                if unknown_source.is_power_of_two() {
                    tracing::warn!(
                        unknown_source,
                        sender_id,
                        source = %source.ip(),
                        "discarding MLAN packet from an unregistered node address"
                    );
                }
                continue;
            }
            for (_, peer) in peers.into_iter().filter(|(_, peer)| *peer != source.ip()) {
                if let Err(error) = socket.send_to(&packet[..length], (peer, PORT)) {
                    tracing::debug!(%error, %peer, "MLAN relay send failed");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{crc32_ieee, valid_packet};

    fn packet(kind: u8, length: usize) -> Vec<u8> {
        let mut packet = vec![0u8; length];
        packet[..4].copy_from_slice(b"MLAN");
        packet[4] = 1;
        packet[5] = kind;
        packet[6] = length as u8;
        packet[8] = 2;
        packet[9] = 0;
        packet[12..16].copy_from_slice(&3u32.to_le_bytes());
        packet[16..20].copy_from_slice(&7u32.to_le_bytes());
        if kind == 2 {
            packet[9] = 2;
            packet[20..26].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
            packet[26] = 6;
            packet[27] = 1;
        }
        let crc_at = length - 4;
        let crc = crc32_ieee(&packet[..crc_at]);
        packet[crc_at..].copy_from_slice(&crc.to_le_bytes());
        packet
    }

    #[test]
    fn accepts_all_v1_packet_types() {
        assert_eq!(valid_packet(&packet(1, 24)), Some(2));
        assert_eq!(valid_packet(&packet(2, 32)), Some(2));
        assert_eq!(valid_packet(&packet(3, 28)), Some(2));
        assert_eq!(valid_packet(&packet(4, 40)), Some(2));
    }

    #[test]
    fn rejects_corruption_and_wrong_shape() {
        let mut corrupt = packet(1, 24);
        corrupt[12] ^= 1;
        assert_eq!(valid_packet(&corrupt), None);
        assert_eq!(valid_packet(&packet(2, 28)), None);
        assert_eq!(valid_packet(&packet(4, 32)), None);
        assert_eq!(valid_packet(&packet(5, 40)), None);
    }

    #[test]
    fn validates_clock_epoch_payload_and_crc() {
        let mut epoch = packet(4, 40);
        epoch[20..26].copy_from_slice(&[2, 4, 6, 8, 10, 12]);
        epoch[28..36].copy_from_slice(&0x1234_5678_9abcu64.to_le_bytes());
        let crc = crc32_ieee(&epoch[..36]);
        epoch[36..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(valid_packet(&epoch), Some(2));
        epoch[28] ^= 1;
        assert_eq!(valid_packet(&epoch), None);
        epoch[26] = 1;
        let crc = crc32_ieee(&epoch[..36]);
        epoch[36..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(valid_packet(&epoch), None);
    }
}
