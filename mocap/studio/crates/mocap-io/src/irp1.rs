//! IRP1 centroid-packet parser (one UDP datagram per camera frame, sent by the
//! firmware's LIVE_TRACK mode). See firmware/main/centroid_packet.h.
//!
//! Header (38 bytes in v2): magic "IRP1"(LE) | version u8 | camera_id u8 | flags u8 |
//! marker_count u8 | sequence u32 | capture_ts u64 | frame_ready u16 |
//! detection u16 | tx_enqueue u16 | clock_rev u16 | clock_uncertainty u16 |
//! boot_nonce u32 | row_period_ns u32.
//! Then marker_count * 8 bytes: x_q16 u16 | y_q16 u16 |
//! area u16 | peak u8 | flags u8.  Centroids are in 1/16 px (q4 fixed point).
//!
//! capture_ts stamps row 0. The sensor is rolling shutter, so each marker's
//! own capture instant is capture_ts + y_px * row_period_ns; see
//! `Irp1Packet::marker_capture_us`.

use serde::Serialize;

pub const IRP1_MAGIC: u32 = 0x3150_5249; // 'IRP1' little-endian
pub const IRP1_VERSION: u8 = 2;
pub const IRP1_HEADER_LEN: usize = 38;
pub const IRP1_MARKER_LEN: usize = 8;
pub const IRP1_MAX_MARKERS: usize = 31;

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
    pub preprocess_us: u16,
    pub clock_rev: u16,
    pub clock_uncertainty_us: u16,
    pub boot_nonce: u32,
    /// Rolling-shutter row period; 0 when the node could not read its sensor.
    pub row_period_ns: u32,
    pub markers: Vec<Irp1Marker>,
}

impl Irp1Packet {
    /// Capture instant of one marker, in the same microsecond domain as
    /// `capture_us`, which stamps row 0 only.
    ///
    /// The sensor exposes rows in sequence, so a marker at y is captured
    /// y * row_period later. At VGA that spans 12.4 ms across the frame, more
    /// than half the host's 20 ms sync window: two cameras seeing the same
    /// marker at different image heights are NOT observing the same instant,
    /// and grouping them as if they were is a pure timing error.
    ///
    /// Falls back to the frame timestamp when the node reported no row period
    /// (older firmware, or a sensor readback failure), which is the previous
    /// behaviour rather than a wrong correction.
    pub fn marker_capture_us(&self, marker: &Irp1Marker) -> f64 {
        self.capture_us as f64 + f64::from(marker.y()) * f64::from(self.row_period_ns) / 1000.0
    }

    /// The paced FREX trigger this frame answers, as that trigger's exact hub
    /// instant in us. Nodes fire trigger k at hub time k * period_ps
    /// (live_track.c, period_ps = 1e12 / fps), and the driver only starts a
    /// frame on the image VSYNC 0.3-12 ms after its trigger (cam_hal.c
    /// TRIG_IMAGE_MIN/MAX_US). Every camera's answer to trigger k therefore
    /// maps to the SAME value, so the estimator groups by identity.
    /// None: clock not valid, unpaced, or row 0 is outside that window - not
    /// a FREX answer to any trigger, so it must not be solved with anything.
    pub fn trigger_slot_us(&self, period_ps: u64) -> Option<f64> {
        // Must equal cam_hal.c TRIG_IMAGE_MIN/MAX_US: the hardware trigger + VSYNC
        // stamp (68cee260) answer ~1.2 ms after the trigger, which a 1.5 ms floor
        // rejected on every camera that had it (pose rate 0).
        const IMAGE_MIN_US: u64 = 300;
        const IMAGE_MAX_US: u64 = 12_000;
        if period_ps == 0 || self.flags & 0x01 == 0 { return None; }
        let capture_ps = u128::from(self.capture_us) * 1_000_000;
        let period_ps = u128::from(period_ps);
        let slot_ps = capture_ps / period_ps * period_ps;
        let delay_ps = capture_ps - slot_ps;
        (u128::from(IMAGE_MIN_US) * 1_000_000..=u128::from(IMAGE_MAX_US) * 1_000_000)
            .contains(&delay_ps).then_some(slot_ps as f64 / 1.0e6)
    }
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
    if datagram[4] != IRP1_VERSION {
        return None;
    }
    let marker_count = datagram[7] as usize;
    if marker_count > IRP1_MAX_MARKERS
        || datagram.len() != IRP1_HEADER_LEN + marker_count * IRP1_MARKER_LEN
    {
        return None;
    }
    let mut markers = Vec::with_capacity(marker_count);
    for i in 0..marker_count {
        let off = IRP1_HEADER_LEN + i * IRP1_MARKER_LEN;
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
        preprocess_us: u16::from_le_bytes(datagram[24..26].try_into().ok()?),
        clock_rev: u16::from_le_bytes(datagram[26..28].try_into().ok()?),
        clock_uncertainty_us: u16::from_le_bytes(datagram[28..30].try_into().ok()?),
        boot_nonce: u32::from_le_bytes(datagram[30..34].try_into().ok()?),
        row_period_ns: u32::from_le_bytes(datagram[34..38].try_into().ok()?),
        markers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(marker_count: u8) -> Vec<u8> {
        let mut bytes = vec![0u8; IRP1_HEADER_LEN + marker_count as usize * IRP1_MARKER_LEN];
        bytes[0..4].copy_from_slice(&IRP1_MAGIC.to_le_bytes());
        bytes[4] = IRP1_VERSION;
        bytes[7] = marker_count;
        bytes
    }

    #[test]
    fn review_fractional_window_end_rejects_stray() {
        let mut pkt = parse(&packet(0)).unwrap();
        pkt.flags = 1;
        pkt.capture_us = 40_572; // trigger = 28571.428571 us; delay > 12000 us
        assert_eq!(pkt.trigger_slot_us(1_000_000_000_000 / 35), None);
    }

    #[test]
    fn review_long_uptime_keeps_valid_trigger() {
        let mut pkt = parse(&packet(0)).unwrap();
        pkt.flags = 1;
        pkt.capture_us = 20_000_000_003_000;
        assert_eq!(pkt.trigger_slot_us(25_000_000_000), Some(20_000_000_000_000.0));
    }

    #[test]
    fn frames_of_one_trigger_share_its_instant_and_strays_have_none() {
        let period_ps = 1_000_000_000_000 / 35; // 28571.428571 us, as the firmware computes it
        let slot = |k: u64| (k * period_ps) as f64 / 1e6;
        let at = |capture_us: u64| {
            let mut bytes = packet(0);
            bytes[6] = 0x01; // clock valid
            bytes[12..20].copy_from_slice(&capture_us.to_le_bytes());
            parse(&bytes).unwrap().trigger_slot_us(period_ps)
        };
        let k = 210_000u64; // ~100 min into the hub epoch
        let base = (k * period_ps / 1_000_000) as u64;
        // Two cameras answering trigger k 0.7 ms apart: one identical instant.
        assert_eq!(at(base + 3_200), Some(slot(k)));
        assert_eq!(at(base + 3_900), Some(slot(k)));
        // Row 0 18 ms after trigger k: an autonomous frame, not trigger k's
        // (nor k+1's) answer. Windowing paired it with the next slot.
        assert_eq!(at(base + 18_000), None);
        assert_eq!(at(base + 200), None);
        // Hardware trigger + VSYNC stamp: answers land ~1.2 ms after the trigger (live fleet).
        assert_eq!(at(base + 1_180), Some(slot(k)));
        // Unpaced or clock-invalid: no trigger identity.
        let mut bytes = packet(0);
        bytes[12..20].copy_from_slice(&(base + 3_200).to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().trigger_slot_us(period_ps), None);
        bytes[6] = 0x01;
        assert_eq!(parse(&bytes).unwrap().trigger_slot_us(0), None);
    }

    #[test]
    fn rejects_wrong_version_and_inexact_length() {
        let mut wrong_version = packet(0);
        wrong_version[4] = IRP1_VERSION + 1;
        assert!(parse(&wrong_version).is_none());

        let mut truncated = packet(2);
        truncated.pop();
        assert!(parse(&truncated).is_none());

        let mut trailing = packet(0);
        trailing.push(0);
        assert!(parse(&trailing).is_none());
    }

    #[test]
    fn parses_sender_boot_nonce() {
        let mut bytes = packet(0);
        bytes[30..34].copy_from_slice(&0xa55a_1234u32.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().boot_nonce, 0xa55a_1234);
    }

    #[test]
    fn rejects_obsolete_short_header() {
        let mut bytes = vec![0u8; 32];
        bytes[0..4].copy_from_slice(&IRP1_MAGIC.to_le_bytes());
        bytes[4] = IRP1_VERSION;
        bytes[30..32].copy_from_slice(&0x1234u16.to_le_bytes());
        assert!(parse(&bytes).is_none());
    }

    #[test]
    fn rejects_v1_header_length() {
        // v1 was 34 bytes with no row period. Accepting it would silently
        // reintroduce rolling-shutter-blind timestamps.
        let mut bytes = vec![0u8; 34];
        bytes[0..4].copy_from_slice(&IRP1_MAGIC.to_le_bytes());
        bytes[4] = 1;
        assert!(parse(&bytes).is_none());
    }

    #[test]
    fn marker_capture_applies_row_period() {
        let mut bytes = packet(2);
        bytes[12..20].copy_from_slice(&1_000_000u64.to_le_bytes()); // capture_us
        bytes[34..38].copy_from_slice(&25_750u32.to_le_bytes()); // 25.75 us/row
        // marker 0 at y=0, marker 1 at y=400 px (q4: 6400)
        bytes[IRP1_HEADER_LEN + 2..IRP1_HEADER_LEN + 4].copy_from_slice(&0u16.to_le_bytes());
        bytes[IRP1_HEADER_LEN + IRP1_MARKER_LEN + 2..IRP1_HEADER_LEN + IRP1_MARKER_LEN + 4]
            .copy_from_slice(&6400u16.to_le_bytes());
        let pkt = parse(&bytes).unwrap();
        assert_eq!(pkt.row_period_ns, 25_750);

        let top = pkt.marker_capture_us(&pkt.markers[0]);
        let low = pkt.marker_capture_us(&pkt.markers[1]);
        assert_eq!(top, 1_000_000.0); // row 0 is the frame stamp itself
        // 400 rows * 25.75 us = 10.3 ms later, i.e. over half a 20 ms window:
        // the correction this whole field exists for cannot be rounding noise.
        assert!((low - top - 10_300.0).abs() < 1.0, "row offset was {}", low - top);
    }

    #[test]
    fn marker_capture_falls_back_without_row_period() {
        let mut bytes = packet(1);
        bytes[12..20].copy_from_slice(&5_000u64.to_le_bytes());
        bytes[IRP1_HEADER_LEN + 2..IRP1_HEADER_LEN + 4].copy_from_slice(&6400u16.to_le_bytes());
        let pkt = parse(&bytes).unwrap();
        assert_eq!(pkt.row_period_ns, 0);
        assert_eq!(pkt.marker_capture_us(&pkt.markers[0]), 5_000.0);
    }
}
