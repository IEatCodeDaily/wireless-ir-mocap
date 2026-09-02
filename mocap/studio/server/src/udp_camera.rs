//! SCF1 synchronized MJPEG-over-UDP receiver.
//!
//! UDP is deliberately lossy here. A frame becomes visible only after every
//! MTU-safe fragment arrives and the completed JPEG passes envelope and SOF
//! geometry validation. Missing or late fragments discard the entire frame.

use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/* 7778 is the discovery-beacon port; camera fragments need an exclusive
 * socket so discovery traffic cannot inflate corruption counters. */
const PORT: u16 = 7780;
const MAGIC: u32 = 0x3146_4353; // "SCF1" little-endian
const VERSION: u8 = 1;
const HEADER_LEN: usize = 40;
const DATAGRAM_LEN: usize = 1200;
const PAYLOAD_LEN: usize = DATAGRAM_LEN - HEADER_LEN;
const FLAG_JPEG: u8 = 0x01;
const FLAG_SYNCED: u8 = 0x02;
const MAX_FRAME_LEN: usize = 4_000_000;
const ASSEMBLY_TTL: Duration = Duration::from_millis(250);
const MAX_ASSEMBLIES_PER_STREAM: usize = 8;
const MAX_ASSEMBLIES_TOTAL: usize = 24;

#[derive(Clone, Debug)]
pub struct UdpCameraFrame {
    pub source: IpAddr,
    pub node_id: u8,
    pub sequence: u32,
    pub tick_us: u64,
    pub capture_us: u64,
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
    pub arrival_unix_us: u64,
    generation: u64,
}

#[derive(Default)]
struct Stats {
    complete: u64,
    expired: u64,
    invalid: u64,
}

#[derive(Default)]
struct StreamStats {
    complete: u64,
    expired: u64,
    revision: u64,
    last_sequence: Option<u32>,
    last_tick_us: u64,
    last_arrival: Option<Instant>,
}

type StreamKey = (u8, IpAddr);
type AssemblyKey = (u8, IpAddr, u64, u32);

#[derive(Default)]
struct Shared {
    latest: HashMap<StreamKey, UdpCameraFrame>,
    streams: HashMap<StreamKey, StreamStats>,
    generations: HashMap<StreamKey, u64>,
    stats: Stats,
}

#[derive(Clone)]
pub struct UdpCameraHub {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

struct Assembly {
    source: IpAddr,
    node_id: u8,
    sequence: u32,
    generation: u64,
    tick_us: u64,
    capture_us: u64,
    width: usize,
    height: usize,
    fragment_count: usize,
    received_count: usize,
    received: Vec<bool>,
    data: Vec<u8>,
    updated: Instant,
}

struct Fragment<'a> {
    source: IpAddr,
    node_id: u8,
    sequence: u32,
    tick_us: u64,
    capture_us: u64,
    width: usize,
    height: usize,
    frame_len: usize,
    index: usize,
    count: usize,
    payload: &'a [u8],
}

impl UdpCameraHub {
    pub fn bind() -> Result<Self, String> {
        let socket = UdpSocket::bind(("0.0.0.0", PORT))
            .map_err(|error| format!("bind synchronized camera UDP :{PORT}: {error}"))?;
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|error| format!("configure synchronized camera UDP: {error}"))?;
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let receiver_shared = shared.clone();
        thread::Builder::new()
            .name("camera-udp".into())
            .spawn(move || receive_loop(socket, receiver_shared))
            .map_err(|error| format!("start synchronized camera UDP receiver: {error}"))?;
        Ok(Self { shared })
    }

    /// Wait for a frame newer than the one visible when this call starts.
    /// This gives each browser pull its own loss-tolerant subscription without
    /// globally consuming frames or inflating FPS by replaying the latest one.
    pub fn wait_next(
        &self,
        node_id: u8,
        expected_source: IpAddr,
        timeout: Duration,
    ) -> Result<UdpCameraFrame, String> {
        let (lock, ready) = &*self.shared;
        let mut state = lock
            .lock()
            .map_err(|_| "synchronized camera UDP state unavailable".to_string())?;
        let key = (node_id, expected_source);
        let baseline_revision = state
            .streams
            .get(&key)
            .map(|stats| stats.revision)
            .unwrap_or(0);
        let baseline_complete = state
            .streams
            .get(&key)
            .map(|stats| stats.complete)
            .unwrap_or(0);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = state.latest.get(&key) {
                if state
                    .streams
                    .get(&key)
                    .is_some_and(|stats| stats.revision > baseline_revision)
                {
                    return Ok(frame.clone());
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let stream = state.streams.get(&key);
                let stream_complete = stream.map(|stats| stats.complete).unwrap_or(0);
                let stream_expired = stream.map(|stats| stats.expired).unwrap_or(0);
                let last_sequence = stream
                    .and_then(|stats| stats.last_sequence)
                    .map(|sequence| sequence.to_string())
                    .unwrap_or_else(|| "never".into());
                let last_tick = stream.map(|stats| stats.last_tick_us).unwrap_or(0);
                let last_age_ms = stream
                    .and_then(|stats| stats.last_arrival)
                    .map(|arrival| arrival.elapsed().as_millis().to_string())
                    .unwrap_or_else(|| "never".into());
                return Err(format!(
                    "timed out waiting for synchronized UDP frame from node {node_id} ({expected_source}); stream_complete={stream_complete} (+{}) stream_expired={stream_expired} last_sequence={last_sequence} last_tick_us={last_tick} last_age_ms={last_age_ms}; global_complete={} global_expired={} invalid={}",
                    stream_complete.saturating_sub(baseline_complete),
                    state.stats.complete,
                    state.stats.expired,
                    state.stats.invalid
                ));
            }
            let (next, result) = ready
                .wait_timeout(state, remaining)
                .map_err(|_| "synchronized camera UDP state unavailable".to_string())?;
            state = next;
            if result.timed_out() {
                continue;
            }
        }
    }

    /// Begin a new controlled sender/configuration generation. Completed
    /// fragments from the previous mode can still be queued in Winsock; the
    /// generation gate prevents them from satisfying a new preview request.
    pub fn reset_stream(&self, node_id: u8, source: IpAddr) -> Result<u64, String> {
        let (lock, ready) = &*self.shared;
        let mut state = lock
            .lock()
            .map_err(|_| "synchronized camera UDP state unavailable".to_string())?;
        let key = (node_id, source);
        let generation = state
            .generations
            .entry(key)
            .and_modify(|value| *value = value.wrapping_add(1))
            .or_insert(1);
        let generation = *generation;
        state.latest.remove(&key);
        state.streams.remove(&key);
        ready.notify_all();
        Ok(generation)
    }
}

fn receive_loop(socket: UdpSocket, shared: Arc<(Mutex<Shared>, Condvar)>) {
    let mut datagram = [0u8; DATAGRAM_LEN + 1];
    /* Keep independent in-flight frames per source, node, and sequence. UDP
     * can reorder the tail of N behind the head of N+1; a single assembly per
     * node silently discarded N and made `expired=0` actively misleading. */
    let mut assemblies: HashMap<AssemblyKey, Assembly> = HashMap::new();
    loop {
        match socket.recv_from(&mut datagram) {
            Ok((length, source)) => {
                let now = Instant::now();
                let expired_keys: Vec<_> = assemblies
                    .extract_if(|_, assembly| now.duration_since(assembly.updated) > ASSEMBLY_TTL)
                    .map(|(key, _)| key)
                    .collect();
                if !expired_keys.is_empty() {
                    if let Ok(mut state) = shared.0.lock() {
                        state.stats.expired += expired_keys.len() as u64;
                        for (node_id, source, _, _) in expired_keys {
                            state.streams.entry((node_id, source)).or_default().expired += 1;
                        }
                    }
                }
                let Some(fragment) = parse_fragment(&datagram[..length], source.ip()) else {
                    if let Ok(mut state) = shared.0.lock() {
                        state.stats.invalid += 1;
                    }
                    continue;
                };
                let generation = shared
                    .0
                    .lock()
                    .ok()
                    .and_then(|state| {
                        state
                            .generations
                            .get(&(fragment.node_id, fragment.source))
                            .copied()
                    })
                    .unwrap_or(0);
                if let Some(frame) = accept_fragment(&mut assemblies, fragment, generation) {
                    let (lock, ready) = &*shared;
                    if let Ok(mut state) = lock.lock() {
                        if publish_frame(&mut state, frame) {
                            ready.notify_all();
                        }
                    }
                }
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::TimedOut
                    || error.kind() == std::io::ErrorKind::WouldBlock =>
            {
                let now = Instant::now();
                let expired_keys: Vec<_> = assemblies
                    .extract_if(|_, assembly| now.duration_since(assembly.updated) > ASSEMBLY_TTL)
                    .map(|(key, _)| key)
                    .collect();
                if !expired_keys.is_empty() {
                    if let Ok(mut state) = shared.0.lock() {
                        state.stats.expired += expired_keys.len() as u64;
                        for (node_id, source, _, _) in expired_keys {
                            state.streams.entry((node_id, source)).or_default().expired += 1;
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!("synchronized camera UDP receive failed: {error}");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn parse_fragment(bytes: &[u8], source: IpAddr) -> Option<Fragment<'_>> {
    if !(HEADER_LEN..=DATAGRAM_LEN).contains(&bytes.len())
        || u32::from_le_bytes(bytes[0..4].try_into().ok()?) != MAGIC
        || bytes[4] != VERSION
        || bytes[7] as usize != HEADER_LEN
        || bytes[6] & (FLAG_JPEG | FLAG_SYNCED) != (FLAG_JPEG | FLAG_SYNCED)
    {
        return None;
    }
    let frame_len = u32::from_le_bytes(bytes[28..32].try_into().ok()?) as usize;
    let width = u16::from_le_bytes(bytes[32..34].try_into().ok()?) as usize;
    let height = u16::from_le_bytes(bytes[34..36].try_into().ok()?) as usize;
    let index = u16::from_le_bytes(bytes[36..38].try_into().ok()?) as usize;
    let count = u16::from_le_bytes(bytes[38..40].try_into().ok()?) as usize;
    let expected_count = frame_len.checked_add(PAYLOAD_LEN - 1)? / PAYLOAD_LEN;
    if frame_len < 4
        || frame_len > MAX_FRAME_LEN
        || frame_len > width.saturating_mul(height).saturating_mul(3)
        || count == 0
        || count != expected_count
        || index >= count
        /* SCF1 is currently a deliberately bounded QVGA diagnostic path.
         * Reject larger unauthenticated LAN allocations before reserving an
         * assembly; higher resolutions remain on USB. */
        || (width, height) != (320, 240)
    {
        return None;
    }
    let expected_payload = if index + 1 == count {
        frame_len - index * PAYLOAD_LEN
    } else {
        PAYLOAD_LEN
    };
    if bytes.len() != HEADER_LEN + expected_payload {
        return None;
    }
    Some(Fragment {
        source,
        node_id: bytes[5],
        sequence: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
        tick_us: u64::from_le_bytes(bytes[12..20].try_into().ok()?),
        capture_us: u64::from_le_bytes(bytes[20..28].try_into().ok()?),
        width,
        height,
        frame_len,
        index,
        count,
        payload: &bytes[HEADER_LEN..],
    })
}

fn accept_fragment(
    assemblies: &mut HashMap<AssemblyKey, Assembly>,
    fragment: Fragment<'_>,
    generation: u64,
) -> Option<UdpCameraFrame> {
    let key = (
        fragment.node_id,
        fragment.source,
        generation,
        fragment.sequence,
    );
    if !assemblies.contains_key(&key) {
        let stream_inflight = assemblies
            .keys()
            .filter(|(node_id, source, _, _)| {
                *node_id == fragment.node_id && *source == fragment.source
            })
            .count();
        if stream_inflight >= MAX_ASSEMBLIES_PER_STREAM {
            if let Some(oldest) = assemblies
                .iter()
                .filter(|((node_id, source, _, _), _)| {
                    *node_id == fragment.node_id && *source == fragment.source
                })
                .min_by_key(|(_, assembly)| assembly.updated)
                .map(|(key, _)| *key)
            {
                assemblies.remove(&oldest);
            }
        }
        if assemblies.len() >= MAX_ASSEMBLIES_TOTAL {
            if let Some(oldest) = assemblies
                .iter()
                .min_by_key(|(_, assembly)| assembly.updated)
                .map(|(key, _)| *key)
            {
                assemblies.remove(&oldest);
            }
        }
        assemblies.insert(
            key,
            Assembly {
                source: fragment.source,
                node_id: fragment.node_id,
                sequence: fragment.sequence,
                generation,
                tick_us: fragment.tick_us,
                capture_us: fragment.capture_us,
                width: fragment.width,
                height: fragment.height,
                fragment_count: fragment.count,
                received_count: 0,
                received: vec![false; fragment.count],
                data: vec![0; fragment.frame_len],
                updated: Instant::now(),
            },
        );
    }
    let assembly = assemblies.get_mut(&key)?;
    if assembly.source != fragment.source
        || assembly.sequence != fragment.sequence
        || assembly.tick_us != fragment.tick_us
        || assembly.capture_us != fragment.capture_us
        || assembly.width != fragment.width
        || assembly.height != fragment.height
        || assembly.fragment_count != fragment.count
        || assembly.data.len() != fragment.frame_len
    {
        return None;
    }
    assembly.updated = Instant::now();
    if !assembly.received[fragment.index] {
        let offset = fragment.index * PAYLOAD_LEN;
        assembly.data[offset..offset + fragment.payload.len()].copy_from_slice(fragment.payload);
        assembly.received[fragment.index] = true;
        assembly.received_count += 1;
    }
    if assembly.received_count != assembly.fragment_count {
        return None;
    }
    let complete = assemblies.remove(&key)?;
    if !jpeg_matches_geometry(&complete.data, complete.width, complete.height) {
        return None;
    }
    Some(UdpCameraFrame {
        source: complete.source,
        node_id: complete.node_id,
        sequence: complete.sequence,
        tick_us: complete.tick_us,
        capture_us: complete.capture_us,
        width: complete.width,
        height: complete.height,
        data: complete.data,
        arrival_unix_us: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64,
        generation: complete.generation,
    })
}

fn sequence_is_newer(candidate: u32, current: u32) -> bool {
    candidate != current && candidate.wrapping_sub(current) < 0x8000_0000
}

fn publish_frame(state: &mut Shared, frame: UdpCameraFrame) -> bool {
    let key = (frame.node_id, frame.source);
    if state.generations.get(&key).copied().unwrap_or(0) != frame.generation {
        return false;
    }
    state.stats.complete += 1;
    let stream = state.streams.entry(key).or_default();
    if stream
        .last_sequence
        .is_some_and(|last| !sequence_is_newer(frame.sequence, last))
    {
        return false;
    }
    stream.complete += 1;
    stream.revision = stream.revision.wrapping_add(1);
    stream.last_sequence = Some(frame.sequence);
    stream.last_tick_us = frame.tick_us;
    stream.last_arrival = Some(Instant::now());
    state.latest.insert(key, frame);
    true
}

fn jpeg_matches_geometry(jpeg: &[u8], expected_width: usize, expected_height: usize) -> bool {
    if jpeg.len() < 4 || !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
        return false;
    }
    let mut offset = 2;
    while offset + 4 <= jpeg.len() {
        if jpeg[offset] != 0xff {
            offset += 1;
            continue;
        }
        while offset < jpeg.len() && jpeg[offset] == 0xff {
            offset += 1;
        }
        if offset >= jpeg.len() {
            break;
        }
        let marker = jpeg[offset];
        offset += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if offset + 2 > jpeg.len() {
            return false;
        }
        let length = u16::from_be_bytes([jpeg[offset], jpeg[offset + 1]]) as usize;
        if length < 2 || offset + length > jpeg.len() {
            return false;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if length < 7 {
                return false;
            }
            let height = u16::from_be_bytes([jpeg[offset + 3], jpeg[offset + 4]]) as usize;
            let width = u16::from_be_bytes([jpeg[offset + 5], jpeg[offset + 6]]) as usize;
            return width == expected_width && height == expected_height;
        }
        offset += length;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_fragment_with_wrong_payload_length() {
        let mut datagram = vec![0; HEADER_LEN + 10];
        datagram[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        datagram[4] = VERSION;
        datagram[6] = FLAG_JPEG | FLAG_SYNCED;
        datagram[7] = HEADER_LEN as u8;
        datagram[28..32].copy_from_slice(&(2000u32).to_le_bytes());
        datagram[32..34].copy_from_slice(&(320u16).to_le_bytes());
        datagram[34..36].copy_from_slice(&(240u16).to_le_bytes());
        datagram[36..38].copy_from_slice(&(0u16).to_le_bytes());
        datagram[38..40].copy_from_slice(&(2u16).to_le_bytes());
        assert!(parse_fragment(&datagram, "127.0.0.1".parse().unwrap()).is_none());
    }

    #[test]
    fn keeps_reordered_sequences_and_sources_independent() {
        let mut assemblies = HashMap::new();
        let payload = vec![0u8; PAYLOAD_LEN];
        for (source, sequence) in [
            ("192.168.137.20", 41),
            ("192.168.137.20", 42),
            ("192.168.137.55", 41),
        ] {
            let fragment = Fragment {
                source: source.parse().unwrap(),
                node_id: 1,
                sequence,
                tick_us: 1_000_000 + sequence as u64,
                capture_us: 1_005_000 + sequence as u64,
                width: 320,
                height: 240,
                frame_len: PAYLOAD_LEN + 8,
                index: 0,
                count: 2,
                payload: &payload,
            };
            assert!(accept_fragment(&mut assemblies, fragment, 7).is_none());
        }
        assert_eq!(assemblies.len(), 3);
        assert!(assemblies.contains_key(&(1, "192.168.137.20".parse().unwrap(), 7, 41)));
        assert!(assemblies.contains_key(&(1, "192.168.137.20".parse().unwrap(), 7, 42)));
        assert!(assemblies.contains_key(&(1, "192.168.137.55".parse().unwrap(), 7, 41)));
    }

    #[test]
    fn sequence_order_handles_reordering_and_wrap() {
        assert!(sequence_is_newer(42, 41));
        assert!(!sequence_is_newer(41, 42));
        assert!(sequence_is_newer(0, u32::MAX));
        assert!(!sequence_is_newer(u32::MAX, 0));
    }

    #[test]
    fn completed_older_frame_cannot_regress_latest_tick() {
        let source = "192.168.137.20".parse().unwrap();
        let key = (1, source);
        let mut shared = Shared::default();
        shared.generations.insert(key, 3);
        let frame = |sequence, tick_us| UdpCameraFrame {
            source,
            node_id: 1,
            sequence,
            tick_us,
            capture_us: tick_us + 5_000,
            width: 320,
            height: 240,
            data: vec![0xff, 0xd8, 0xff, 0xd9],
            arrival_unix_us: 0,
            generation: 3,
        };
        assert!(publish_frame(&mut shared, frame(42, 2_000_000)));
        assert!(!publish_frame(&mut shared, frame(41, 1_950_000)));
        let latest = shared.latest.get(&key).unwrap();
        assert_eq!(latest.sequence, 42);
        assert_eq!(latest.tick_us, 2_000_000);
    }
}
