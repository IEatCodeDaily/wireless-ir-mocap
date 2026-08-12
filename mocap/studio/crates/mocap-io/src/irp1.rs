//! IRP1 centroid-packet parser (one UDP datagram per camera frame, sent by the
//! firmware's LIVE_TRACK mode). See firmware/main/centroid_packet.h.
//!
//! Header (32 bytes): magic "IRP1"(LE) | version u8 | camera_id u8 | flags u8 |
//! marker_count u8 | sequence u32 | capture_ts u64 | frame_ready u16 |
//! detection u16 | tx_enqueue u16 | clock_rev u16 | clock_uncertainty u16 |
//! reserved u16.  Then marker_count * 8 bytes: x_q16 u16 | y_q16 u16 |
//! area u16 | peak u8 | flags u8.  Centroids are in 1/16 px (q4 fixed point).

use serde::Serialize;

pub const IRP1_MAGIC: u32 = 0x3150_5249; // 'IRP1' little-endian
pub const IRP1_HEADER_LEN: usize = 32;
pub const IRP1_MARKER_LEN: usize = 8;

#[derive(Debug, Clone, Serialize)]
pub struct Irp1Marker {
    pub x_q16: u16, // 1/16 px
    pub y_q16: u16,
    pub area: u16,
    pub peak: u8,
    pub flags: u8,
}

impl Irp1Marker {
    pub fn x(&self) -> f32 {
        self.x_q16 as f32 / 16.0
    }
    pub fn y(&self) -> f32 {
        self.y_q16 as f32 / 16.0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Irp1Packet {
    pub version: u8,
    pub camera_id: u8,
    pub flags: u8,
    pub sequence: u32,
    pub capture_us: u64,
    pub frame_ready_us: u16,
    pub detection_us: u16,
    pub tx_enqueue_us: u16,
    pub clock_rev: u16,
    pub clock_uncertainty_us: u16,
    pub markers: Vec<Irp1Marker>,
}

/// Parse one IRP1 datagram. Returns None if too short or the magic mismatches.
pub fn parse(datagram: &[u8]) -> Option<Irp1Packet> {
    if datagram.len() < IRP1_HEADER_LEN {
        return None;
    }
    let magic = u32::from_le_bytes(datagram[0..4].try_into().ok()?);
    if magic != IRP1_MAGIC {
        return None;
    }
    let marker_count = datagram[7] as usize;
    let mut markers = Vec::with_capacity(marker_count);
    for i in 0..marker_count {
        let off = IRP1_HEADER_LEN + i * IRP1_MARKER_LEN;
        if off + IRP1_MARKER_LEN > datagram.len() {
            break;
        }
        let m = &datagram[off..off + IRP1_MARKER_LEN];
        markers.push(Irp1Marker {
            x_q16: u16::from_le_bytes([m[0], m[1]]),
            y_q16: u16::from_le_bytes([m[2], m[3]]),
            area: u16::from_le_bytes([m[4], m[5]]),
            peak: m[6],
            flags: m[7],
        });
    }
    Some(Irp1Packet {
        version: datagram[4],
        camera_id: datagram[5],
        flags: datagram[6],
        sequence: u32::from_le_bytes(datagram[8..12].try_into().ok()?),
        capture_us: u64::from_le_bytes(datagram[12..20].try_into().ok()?),
        frame_ready_us: u16::from_le_bytes(datagram[20..22].try_into().ok()?),
        detection_us: u16::from_le_bytes(datagram[22..24].try_into().ok()?),
        tx_enqueue_us: u16::from_le_bytes(datagram[24..26].try_into().ok()?),
        clock_rev: u16::from_le_bytes(datagram[26..28].try_into().ok()?),
        clock_uncertainty_us: u16::from_le_bytes(datagram[28..30].try_into().ok()?),
        markers,
    })
}
