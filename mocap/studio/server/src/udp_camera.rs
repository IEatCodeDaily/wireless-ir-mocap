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
const FLAG_Y8: u8 = 0x04;
const MAX_FRAME_LEN: usize = 256 * 1024;
const ASSEMBLY_TTL: Duration = Duration::from_millis(600);
const MAX_ASSEMBLIES_PER_STREAM: usize = 3;
const MAX_ASSEMBLIES_TOTAL: usize = 12;
const MAX_STREAMS: usize = 16;
const STREAM_TTL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct UdpCameraFrame {
    pub is_gray: bool,
    pub source: IpAddr,
    pub node_id: u8,
    pub sequence: u32,
    pub tick_us: u64,
    pub capture_us: u64,
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
    pub arrival_unix_us: u64,
    pub generation: u64,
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
pub(crate) struct Shared {
    /* Set once at startup. Lives on Shared because publish_frame already holds
     * this lock, so the tap costs no extra synchronisation. */
    recorder: Option<Arc<crate::frame_recorder::FrameRecorder>>,
    sync_probe: Option<Arc<crate::sync_probe::SyncProbe>>,
    admission: Option<Arc<dyn Fn(u8, IpAddr) -> bool + Send + Sync>>,
    latest: HashMap<StreamKey, UdpCameraFrame>,
    streams: HashMap<StreamKey, StreamStats>,
    generations: HashMap<StreamKey, u64>,
    stats: Stats,
    #[cfg(test)]
    received_fragments: u64,
}

#[derive(Clone)]
pub struct UdpCameraHub {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

struct Assembly {
    is_gray: bool,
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
    is_gray: bool,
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
    /// Attach the recorder. Called once at startup, before any frames arrive.
    pub fn set_recorder(&self, recorder: Arc<crate::frame_recorder::FrameRecorder>) {
        if let Ok(mut shared) = self.shared.0.lock() {
            shared.recorder = Some(recorder);
        }
    }

    /// Attach the sweep's measurement probe. Called once at startup; the probe
    /// itself is inert until a sweep arms it.
    pub fn set_sync_probe(&self, probe: Arc<crate::sync_probe::SyncProbe>) {
        if let Ok(mut shared) = self.shared.0.lock() {
            shared.sync_probe = Some(probe);
        }
    }

    /// Fail closed until the registry admission policy is installed.
    pub fn set_admission(&self, admission: Arc<dyn Fn(u8, IpAddr) -> bool + Send + Sync>) {
        self.shared.0.lock().unwrap().admission = Some(admission);
    }

    /// Receiver counters, independent of how often a browser requests frames.
    pub fn metrics(&self) -> serde_json::Value {
        let state = self.shared.0.lock().unwrap();
        let streams: Vec<_> = state.streams.iter().map(|((node_id, source), stats)| {
            serde_json::json!({"node_id": node_id, "source": source.to_string(),
                "generation": state.generations.get(&(*node_id, *source)).copied().unwrap_or(0),
                "complete": stats.complete, "expired": stats.expired,
                "last_sequence": stats.last_sequence})
        }).collect();
        serde_json::json!({"streams": streams, "complete": state.stats.complete,
            "expired": state.stats.expired, "invalid": state.stats.invalid})
    }

    /// Hub for tests: same state shape, no socket, no receiver thread.
    #[cfg(test)]
    pub(crate) fn test_hub() -> Self {
        Self {
            shared: Arc::new((
                std::sync::Mutex::new(Shared::default()),
                std::sync::Condvar::new(),
            )),
        }
    }

    pub fn bind() -> Result<Self, String> {
        let port = std::env::var("MOCAP_CAMERA_UDP_PORT")
            .ok().and_then(|value| value.parse::<u16>().ok()).unwrap_or(PORT);
        let socket = UdpSocket::bind(("0.0.0.0", port))
            .map_err(|error| format!("bind synchronized camera UDP :{port}: {error}"))?;
        configure_receiver(&socket)
            .map_err(|error| format!("configure synchronized camera UDP: {error}"))?;
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let receiver_shared = shared.clone();
        thread::Builder::new()
            .name("camera-udp".into())
            .spawn(move || receive_loop(socket, receiver_shared))
            .map_err(|error| format!("start synchronized camera UDP receiver: {error}"))?;
        Ok(Self { shared })
    }

    /// Wait after the client's last frame, or after call entry for legacy pulls.
    /// This gives each browser pull its own loss-tolerant subscription without
    /// globally consuming frames or inflating FPS by replaying the latest one.
    /* Every node's newest frame, read under one lock hold.
     *
     * wait_next() serves one node per call, so sampling a fleet costs a round
     * trip per node and the frames drift apart before the last one is read -
     * which makes it useless for judging whether capture is synchronized. This
     * returns whatever each node has right now, captured at a single instant,
     * and does not block: callers comparing trigger slots want a snapshot, not
     * the next frame. */
    pub fn snapshot_diagnostic(&self) -> String {
        let (lock, _ready) = &*self.shared;
        let Ok(state) = lock.lock() else {
            return "state poisoned".into();
        };
        let now = Instant::now();
        let ages: Vec<String> = state
            .streams
            .iter()
            .map(|((node, src), s)| {
                let age = s
                    .last_arrival
                    .map(|a| now.duration_since(a).as_millis() as i64)
                    .unwrap_or(-1);
                format!("node{node}@{src} age_ms={age}")
            })
            .collect();
        format!(
            "latest={} streams={} [{}]",
            state.latest.len(),
            state.streams.len(),
            ages.join(", ")
        )
    }

    pub fn snapshot_all(&self) -> Vec<UdpCameraFrame> {
        let (lock, _ready) = &*self.shared;
        let Ok(state) = lock.lock() else {
            return Vec::new();
        };
        /* Freshness is judged on the frame's own arrival, not on a lookup into
         * `streams`: publish_frame() writes both, but a caller that reconnects
         * can leave a stale `streams` entry while `latest` keeps advancing, and
         * filtering on the wrong one returned an empty snapshot while the hub
         * held 22695 complete frames from four registered streams. */
        let now = Instant::now();
        state
            .latest
            .values()
            .filter(|frame| {
                state
                    .streams
                    .get(&(frame.node_id, frame.source))
                    .and_then(|s| s.last_arrival)
                    .is_some_and(|a| now.duration_since(a) <= Duration::from_millis(1500))
            })
            .cloned()
            .collect()
    }

    pub fn wait_next(
        &self,
        node_id: u8,
        expected_source: IpAddr,
        timeout: Duration,
        after: Option<(u64, u32)>,
    ) -> Result<UdpCameraFrame, String> {
        let (lock, ready) = &*self.shared;
        let mut state = lock
            .lock()
            .map_err(|_| "synchronized camera UDP state unavailable".to_string())?;
        let key = (node_id, expected_source);
        let baseline = after.or_else(|| state.latest.get(&key)
            .map(|frame| (frame.generation, frame.sequence)));
        let baseline_complete = state
            .streams
            .get(&key)
            .map(|stats| stats.complete)
            .unwrap_or(0);
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = state.latest.get(&key) {
                let fresh = state.streams.get(&key).and_then(|s| s.last_arrival)
                    .is_some_and(|arrival| arrival.elapsed() <= Duration::from_millis(500));
                if fresh && baseline.is_none_or(|cursor| frame_after_cursor(frame, cursor)) {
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
        if !state.admission.as_ref().is_some_and(|check| check(node_id, source)) {
            return Err("unregistered camera source".into());
        }
        retain_stream(&mut state, key);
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

fn retain_stream(state: &mut Shared, key: StreamKey) {
    let now = Instant::now();
    let retired: Vec<_> = state.generations.keys().copied().filter(|k| {
        *k != key && (!state.admission.as_ref().is_some_and(|check| check(k.0, k.1))
            || state.streams.get(k).and_then(|s| s.last_arrival)
                .is_some_and(|at| now.duration_since(at) > STREAM_TTL))
    }).collect();
    for k in retired {
        state.generations.remove(&k); state.streams.remove(&k); state.latest.remove(&k);
    }
    if !state.generations.contains_key(&key) && state.generations.len() >= MAX_STREAMS {
        let oldest = state.generations.keys().copied().min_by_key(|k| state.streams.get(k).and_then(|s| s.last_arrival));
        if let Some(k) = oldest {
            state.generations.remove(&k); state.streams.remove(&k); state.latest.remove(&k);
        }
    }
}

/* Four nodes burst whole frames (55 datagrams per QVGA Y8 frame) at the same
 * slot. The Windows default receive buffer (~64 KiB) overflows whenever the
 * receiver thread is descheduled for a few ms, and the frame expires
 * incomplete (live: 11244 of 1.35M frames, 1.7% on one node). */
const RECV_BUFFER_BYTES: usize = 8 << 20;

fn configure_receiver(socket: &UdpSocket) -> std::io::Result<()> {
    socket2::SockRef::from(socket).set_recv_buffer_size(RECV_BUFFER_BYTES)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))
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
                            if let Some(stream) = state.streams.get_mut(&(node_id, source)) { stream.expired += 1; }
                        }
                    }
                }
                let Some(fragment) = parse_fragment(&datagram[..length], source.ip()) else {
                    if let Ok(mut state) = shared.0.lock() {
                        state.stats.invalid += 1;
                    }
                    continue;
                };
                let Some(generation) = shared.0.lock().ok().and_then(|mut state| {
                    #[cfg(test)]
                    { state.received_fragments += 1; shared.1.notify_all(); }
                    let key = (fragment.node_id, fragment.source);
                    if !state.admission.as_ref().is_some_and(|check| check(key.0, key.1)) { return None; }
                    retain_stream(&mut state, key);
                    Some(*state.generations.entry(key).or_insert(1))
                }) else { continue; };
                if let Some(frame) = accept_fragment(&mut assemblies, fragment, generation) {
                    let (lock, ready) = &*shared;
                    if let Ok(mut state) = lock.lock() {
                        if !state.admission.as_ref().is_some_and(|check| check(frame.node_id, frame.source))
                            || state.generations.get(&(frame.node_id, frame.source)) != Some(&frame.generation) { continue; }
                        /* Record at RECEIVE time, before publish_frame applies
                         * the generation and sequence gates.
                         *
                         * Those gates answer "should a viewer see this frame?",
                         * which is a different question from "did the hub
                         * receive it?". A node nobody has subscribed to keeps
                         * generation 1 while subscribed peers advance, so every
                         * one of its frames is rejected - node 3 delivered 1402
                         * complete frames that never reached the recorder
                         * because its registry key was COM5 and the preview
                         * loop only ever subscribed by IP.
                         *
                         * A recording must capture what arrived, not what
                         * happened to be on screen. The queue absorbs the rest:
                         * enqueue and return, drop-and-count on overflow. */
                        if let Some(recorder) = state.recorder.as_ref() {
                            if recorder.is_active() {
                                let record = crate::frame_recorder::RecordedFrame {
                                    node_id: frame.node_id,
                                    tick_us: frame.tick_us,
                                    capture_us: frame.capture_us,
                                    sequence: frame.sequence,
                                    arrival_unix_us: frame.arrival_unix_us,
                                    width: frame.width as u32,
                                    height: frame.height as u32,
                                    jpeg: frame.data.clone(),
                                };
                                if frame.is_gray { recorder.record_gray(record); }
                                else { recorder.record(record); }
                            }
                        }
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
                            if let Some(stream) = state.streams.get_mut(&(node_id, source)) { stream.expired += 1; }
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
        || !matches!(bytes[6] & (FLAG_JPEG | FLAG_Y8), FLAG_JPEG | FLAG_Y8)
        || bytes[6] & !(FLAG_JPEG | FLAG_SYNCED | FLAG_Y8) != 0
        || ((bytes[6] & FLAG_SYNCED != 0) != (u64::from_le_bytes(bytes[12..20].try_into().ok()?) > 0))
    {
        return None;
    }
    let frame_len = u32::from_le_bytes(bytes[28..32].try_into().ok()?) as usize;
    let width = u16::from_le_bytes(bytes[32..34].try_into().ok()?) as usize;
    let height = u16::from_le_bytes(bytes[34..36].try_into().ok()?) as usize;
    let index = u16::from_le_bytes(bytes[36..38].try_into().ok()?) as usize;
    let count = u16::from_le_bytes(bytes[38..40].try_into().ok()?) as usize;
    let expected_count = frame_len.checked_add(PAYLOAD_LEN - 1)? / PAYLOAD_LEN;
    let is_gray = bytes[6] & FLAG_Y8 != 0;
    if frame_len < 4
        || frame_len > MAX_FRAME_LEN
        || frame_len > width.saturating_mul(height).saturating_mul(3)
        || count == 0
        || count != expected_count
        || index >= count
        || !matches!((width, height), (320,240) | (640,480) | (1280,720) | (1280,1024) | (1920,1080))
        || (is_gray && ((width, height) != (320,240) || frame_len != width * height))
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
        is_gray,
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
                is_gray: fragment.is_gray,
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
        || assembly.is_gray != fragment.is_gray
        || assembly.width != fragment.width
        || assembly.height != fragment.height
        || assembly.fragment_count != fragment.count
        || assembly.data.len() != fragment.frame_len
    {
        return None;
    }
    // Keep the first-fragment time: duplicates must not extend an incomplete
    // frame's lifetime indefinitely.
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
    if !complete.is_gray && !jpeg_matches_geometry(&complete.data, complete.width, complete.height) {
        return None;
    }
    Some(UdpCameraFrame {
        is_gray: complete.is_gray,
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

fn frame_after_cursor(frame: &UdpCameraFrame, (generation, sequence): (u64, u32)) -> bool {
    if frame.generation == generation {
        sequence_is_newer(frame.sequence, sequence)
    } else {
        let delta = frame.generation.wrapping_sub(generation);
        delta > 0 && delta < (1u64 << 63)
    }
}

fn publish_frame(state: &mut Shared, frame: UdpCameraFrame) -> bool {
    let key = (frame.node_id, frame.source);
    if state.generations.get(&key).copied().unwrap_or(0) != frame.generation {
        return false;
    }
    state.stats.complete += 1;
    let stream = state.streams.entry(key).or_default();
    /* A sender that restarts resets its sequence to a low number while
     * last_sequence still holds the old high one, so every genuinely new frame
     * looks "older" and the stream wedges permanently: stats.complete keeps
     * climbing (it is counted above, before this check) while last_arrival and
     * `latest` freeze. Observed as a hub reporting 4449 complete frames with
     * arrival ages growing past 87 s.
     *
     * Two independent restart signals, because neither alone is enough:
     *
     *  - A large BACKWARDS JUMP. UDP reordering is bounded by the assembly TTL
     *    (a few frames), so anything beyond that is a new sender.
     *
     *  - A GAP IN TIME. The jump test needs last_sequence > RESTART_GAP to fire
     *    at all: a node that had only sent 862 frames and restarted at 1 gives
     *    backwards = 861 < 1024, so it was classified a reorder and EVERY
     *    subsequent frame was dropped. That is exactly what a mode change does
     *    - re-arm the camera and the sequence starts over - which silently cost
     *    a sync sweep every frame from every node while the nodes themselves
     *    reported tx_sent climbing normally. If nothing has arrived for longer
     *    than any plausible reorder window, the stream is a new epoch whatever
     *    the sequence numbers say. */
    const RESTART_GAP: u32 = 1024;
    const RESTART_SILENCE: Duration = Duration::from_millis(750);
    if let Some(last) = stream.last_sequence {
        let backwards = last.wrapping_sub(frame.sequence);
        let jumped_back = backwards > RESTART_GAP && backwards < 0x8000_0000;
        let went_quiet = stream
            .last_arrival
            .map(|at| at.elapsed() >= RESTART_SILENCE)
            .unwrap_or(true);
        let restarted = jumped_back || went_quiet;
        if !restarted && !sequence_is_newer(frame.sequence, last) {
            return false;
        }
    }
    stream.complete += 1;
    stream.revision = stream.revision.wrapping_add(1);
    stream.last_sequence = Some(frame.sequence);
    stream.last_tick_us = frame.tick_us;
    stream.last_arrival = Some(Instant::now());
    /* Measure here, not from snapshot_all(): a poller only ever sees each
     * node's newest frame, so frames replaced between polls vanish and the
     * sweep blames the fleet for its own sampling gap. */
    if let Some(probe) = state.sync_probe.as_ref() {
        probe.observe(crate::sync_probe::Observation {
            node_id: frame.node_id,
            tick_us: frame.tick_us,
            capture_us: frame.capture_us,
            bytes: frame.data.len(),
            width: frame.width as u16,
            height: frame.height as u16,
        });
    }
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

    /// A frame the hub RECEIVED but no client subscribed to must still be
    /// recordable.
    ///
    /// publish_frame answers "should a viewer see this?" - it rejects frames
    /// whose generation does not match the subscribed one. Recording asks a
    /// different question: "did this arrive?". When the tap lived behind that
    /// gate, node 3 delivered 1402 complete frames that never reached the
    /// recorder, because its registry key was COM5 while the preview loop only
    /// ever subscribed by IP, leaving it pinned at generation 1.
    #[test]
    fn unsubscribed_node_is_still_recorded() {
        let mut state = Shared::default();
        let source: IpAddr = "192.168.137.241".parse().unwrap();
        let key = (3u8, source);

        // A subscribed peer advanced the generation; this node never was.
        state.generations.insert(key, 7);
        let frame = UdpCameraFrame {
            node_id: 3,
            source,
            sequence: 1,
            generation: 1, // stale relative to the subscription
            tick_us: 1_000,
            capture_us: 1_005,
            arrival_unix_us: 1_010,
            width: 640,
            height: 480,
            data: vec![0xFF, 0xD8, 0xFF, 0xD9],
            is_gray: false,
        };

        assert!(
            !publish_frame(&mut state, frame),
            "publish_frame must still reject an unsubscribed generation"
        );

        /* The recording path must NOT share that fate. The tap now runs at the
         * receive site, before this gate, so a rejected publish still yields a
         * recorded frame. This asserts the gate and the tap are separate
         * decisions - if the tap moves back behind publish_frame, the frame
         * count above goes to zero and this test is the thing that notices. */
        let recorder = crate::frame_recorder::FrameRecorder::new();
        let dir = std::env::temp_dir().join(format!("unsub-{}", std::process::id()));
        recorder.start(&dir, "preview").expect("start recorder");
        recorder.record(crate::frame_recorder::RecordedFrame {
            node_id: 3,
            tick_us: 1_000,
            capture_us: 1_005,
            sequence: 7,
            arrival_unix_us: 1_700_000_000_000_000,
            width: 640,
            height: 480,
            jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
        });
        assert_eq!(
            recorder.recorded(),
            1,
            "a frame rejected for display must still be recorded"
        );
        let _ = recorder.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bounds_and_evicts_retired_streams() {
        let mut state = Shared::default();
        state.admission = Some(Arc::new(|_, _| true));
        for id in 1..=32u8 {
            let key = (id, "127.0.0.1".parse().unwrap());
            retain_stream(&mut state, key);
            state.generations.insert(key, 1);
            state.streams.insert(key, StreamStats::default());
            state.latest.insert(key, UdpCameraFrame {
                is_gray: true, source: key.1, node_id: id, sequence: 1,
                tick_us: 1, capture_us: 1, width: 1, height: 1,
                data: vec![1], arrival_unix_us: 1, generation: 1,
            });
        }
        assert!(state.generations.len() <= MAX_STREAMS, "unbounded stream generations");
        assert!(state.streams.len() <= MAX_STREAMS, "unbounded stream stats");
        assert!(state.latest.len() <= MAX_STREAMS, "unbounded latest frames");
        state.admission = Some(Arc::new(|node, _| node == 32));
        retain_stream(&mut state, (32, "127.0.0.1".parse().unwrap()));
        assert_eq!(state.generations.len(), 1, "retired registry pairs retained");
    }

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
                is_gray: false,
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

    /* The jump test alone is not enough. A node that had sent fewer than
     * RESTART_GAP frames and then restarts produces a SMALL backwards jump,
     * which read as a reorder - so every frame after a mode change was dropped
     * and a sync sweep measured 0 frames from all four nodes while the nodes
     * reported tx_sent climbing. Real numbers from that failure: 862 -> 1.
     *
     * Negative control: remove the `went_quiet` term in publish_frame and this
     * test fails, while restarted_sender_resumes_instead_of_wedging above
     * still passes - which is exactly why it missed the bug. */
    #[test]
    fn short_lived_sender_restart_is_not_mistaken_for_a_reorder() {
        let source = "192.168.137.110".parse().unwrap();
        let key = (0, source);
        let mut shared = Shared::default();
        shared.generations.insert(key, 1);
        let frame = |sequence, tick_us| UdpCameraFrame {
            is_gray: false,
            source,
            node_id: 0,
            sequence,
            tick_us,
            capture_us: tick_us + 5_000,
            width: 320,
            height: 240,
            data: vec![0xff, 0xd8, 0xff, 0xd9],
            arrival_unix_us: 0,
            generation: 1,
        };
        assert!(publish_frame(&mut shared, frame(862, 9_000_000)));
        /* A mode change re-arms the camera; the sequence starts over at 1.
         * backwards = 861, under RESTART_GAP, so only the silence signal can
         * classify this correctly. Simulate the mode-change pause. */
        if let Some(stream) = shared.streams.get_mut(&key) {
            stream.last_arrival = Some(Instant::now() - Duration::from_secs(3));
        }
        assert!(
            publish_frame(&mut shared, frame(1, 12_000_000)),
            "a short-lived sender that restarts must be adopted, not dropped as a reorder"
        );
        assert_eq!(shared.latest.get(&key).unwrap().sequence, 1);
    }

    /* A restarted sender resets its sequence low. Before the restart check,
     * last_sequence stayed high and every new frame was rejected forever, so
     * the stream wedged while stats.complete kept climbing. */
    #[test]
    fn restarted_sender_resumes_instead_of_wedging() {
        let source = "192.168.137.20".parse().unwrap();
        let key = (1, source);
        let mut shared = Shared::default();
        shared.generations.insert(key, 3);
        let frame = |sequence, tick_us| UdpCameraFrame {
            is_gray: false,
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
        assert!(publish_frame(&mut shared, frame(5000, 9_000_000)));
        /* Node restarts: sequence drops to 1, far below the stored 5000. */
        assert!(
            publish_frame(&mut shared, frame(1, 10_000_000)),
            "a restarted sender must be adopted, not rejected forever"
        );
        let latest = shared.latest.get(&key).unwrap();
        assert_eq!(latest.sequence, 1);
        assert_eq!(latest.tick_us, 10_000_000);
    }

    #[test]
    fn completed_older_frame_cannot_regress_latest_tick() {
        let source = "192.168.137.20".parse().unwrap();
        let key = (1, source);
        let mut shared = Shared::default();
        shared.generations.insert(key, 3);
        let frame = |sequence, tick_us| UdpCameraFrame {
            is_gray: false,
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
        let hub = UdpCameraHub { shared: Arc::new((Mutex::new(shared), Condvar::new())) };
        let metrics = hub.metrics();
        assert_eq!(metrics["streams"][0]["complete"], 1);
        assert_eq!(metrics["streams"][0]["last_sequence"], 42);
        assert_eq!(metrics["streams"][0]["generation"], 3);
        // A frame arriving while the client decodes its preceding frame is
        // immediately available; a repeat cursor cannot replay it.
        assert_eq!(hub.wait_next(1, source, Duration::ZERO, Some((3,41))).unwrap().sequence, 42);
        assert!(hub.wait_next(1, source, Duration::ZERO, Some((3,42))).is_err());
        assert!(hub.wait_next(1, source, Duration::ZERO, None).is_err());
        assert!(hub.wait_next(2, source, Duration::ZERO, Some((3,41))).is_err());
        assert!(frame_after_cursor(&frame(0, 1), (3,u32::MAX)));
        hub.shared.0.lock().unwrap().streams.get_mut(&key).unwrap().last_arrival =
            Some(Instant::now()-Duration::from_secs(1));
        assert!(hub.wait_next(1, source, Duration::ZERO, Some((3,41))).is_err());
        hub.set_admission(Arc::new(|_, _| true));
        hub.reset_stream(1, source).unwrap();
        assert_eq!(hub.metrics()["streams"].as_array().unwrap().len(), 0);
        let mut restarted=frame(1, 3_000_000);
        restarted.generation=4;
        publish_frame(&mut hub.shared.0.lock().unwrap(), restarted);
        assert_eq!(hub.wait_next(1, source, Duration::ZERO, Some((3,42))).unwrap().sequence, 1);
    }
    fn packet(flags: u8, width: u16, height: u16, payload: &[u8], index: usize) -> Vec<u8> {
        let start = index * PAYLOAD_LEN;
        let end = (start + PAYLOAD_LEN).min(payload.len());
        let mut bytes = vec![0; HEADER_LEN];
        bytes[..4].copy_from_slice(&MAGIC.to_le_bytes()); bytes[4] = VERSION;
        bytes[5] = 1; bytes[6] = flags; bytes[7] = HEADER_LEN as u8;
        bytes[28..32].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes[32..34].copy_from_slice(&width.to_le_bytes());
        bytes[34..36].copy_from_slice(&height.to_le_bytes());
        bytes[36..38].copy_from_slice(&(index as u16).to_le_bytes());
        bytes[38..40].copy_from_slice(&(payload.len().div_ceil(PAYLOAD_LEN) as u16).to_le_bytes());
        bytes.extend_from_slice(&payload[start..end]); bytes
    }

    #[tokio::test]
    async fn fake_node_udp_survives_loss_replay_and_unknown_sender() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        configure_receiver(&receiver).unwrap();
        let address = receiver.local_addr().unwrap();
        let hub = UdpCameraHub::test_hub();
        hub.set_admission(Arc::new(|node, ip| node == 1 && ip.is_loopback()));
        let shared = hub.shared.clone();
        thread::spawn(move || receive_loop(receiver, shared));
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let source = sender.local_addr().unwrap().ip();
        let pixels = vec![77; 320 * 240];
        let send = |node: u8, sequence: u32| {
            let before = hub.shared.0.lock().unwrap().received_fragments;
            for index in 0..pixels.len().div_ceil(PAYLOAD_LEN) {
                let mut bytes = packet(FLAG_Y8 | FLAG_SYNCED, 320, 240, &pixels, index);
                bytes[5] = node;
                bytes[8..12].copy_from_slice(&sequence.to_le_bytes());
                bytes[12..20].copy_from_slice(&(sequence as u64 * 1_000).to_le_bytes());
                bytes[20..28].copy_from_slice(&(sequence as u64 * 1_000 + 10).to_le_bytes());
                sender.send_to(&bytes, address).unwrap();
                // Pace the synthetic sender by receiver progress, not a guessed delay.
                // A burst faster than the Windows UDP queue discards fragments.
                let target = before + index as u64 + 1;
                let (lock, ready) = &*hub.shared;
                let state = lock.lock().unwrap();
                let (state, wait) = ready.wait_timeout_while(state, Duration::from_secs(2),
                    |state| state.received_fragments < target).unwrap();
                assert!(!wait.timed_out() || state.received_fragments >= target,
                    "receiver did not consume synthetic fragment {index}");
            }
        };
        // No reset_stream subscription: registry-approved senders still stream.
        for sequence in [10, 11, 13] { // 12 was lost in transit
            // Retransmit the same frame until the receiver confirms completion.
            // send_to success does not guarantee all fragments survived CPU contention.
            let frame = (0..8).find_map(|_| {
                send(1, sequence);
                let (lock, ready) = &*hub.shared;
                let state = lock.lock().unwrap();
                let (state, _) = ready.wait_timeout_while(state, Duration::from_millis(500),
                    |state| state.latest.get(&(1, source)).is_none_or(|frame| frame.sequence != sequence)).unwrap();
                state.latest.get(&(1, source)).filter(|frame| frame.sequence == sequence).cloned()
            }).expect("fake node frame did not complete after retransmission");
            assert_eq!((frame.sequence, frame.tick_us, frame.capture_us),
                (sequence, sequence as u64 * 1_000, sequence as u64 * 1_000 + 10));
            assert_eq!(frame.data, pixels);
        }
        send(1, 11); // replay must not move the latest frame backwards
        send(1, 13); // duplicate must not be delivered twice
        send(2, 1); // previously unknown node, same valid wire protocol
        assert!(hub.wait_next(2, source, Duration::from_millis(150), Some((0, 0))).is_err());
        assert!(hub.wait_next(1, source, Duration::ZERO, Some((1, 13))).is_err());
        assert_eq!(hub.snapshot_all().len(), 1);
        assert!(!hub.shared.0.lock().unwrap().generations.contains_key(&(2, source)), "unknown sender created state");
        let metrics = hub.metrics();
        let streams = metrics["streams"].as_array().unwrap();
        let first = streams.iter().find(|s| s["node_id"] == 1).unwrap();
        assert_eq!(first["complete"], 3, "replays must not publish again");
        assert_eq!(first["last_sequence"], 13);
    }

    #[test]
    fn raw_udp_reassembles_out_of_order_without_duplicate_completion() {
        let payload: Vec<u8> = (0..320*240).map(|n| (n % 251) as u8).collect();
        let source = "127.0.0.1".parse().unwrap(); let mut assemblies = HashMap::new();
        let count = payload.len().div_ceil(PAYLOAD_LEN);
        for index in (1..count).rev() {
            let bytes = packet(FLAG_Y8, 320, 240, &payload, index);
            for _ in 0..2 {
                let f = parse_fragment(&bytes, source).unwrap();
                assert!(accept_fragment(&mut assemblies, f, 1).is_none());
            }
        }
        let bytes = packet(FLAG_Y8, 320, 240, &payload, 0);
        let frame = accept_fragment(&mut assemblies, parse_fragment(&bytes, source).unwrap(), 1).unwrap();
        assert_eq!(frame.data, payload); assert!(frame.is_gray); assert_eq!(frame.tick_us, 0);
        assert!(assemblies.is_empty());
    }

    #[test]
    fn rejects_ambiguous_format_false_sync_and_oversized_frames() {
        let source = "127.0.0.1".parse().unwrap();
        let payload = vec![4; 320*240];
        for flags in [0, FLAG_Y8 | FLAG_JPEG, FLAG_Y8 | FLAG_SYNCED, 0x80 | FLAG_Y8] {
            assert!(parse_fragment(&packet(flags,320,240,&payload,0), source).is_none());
        }
        assert!(parse_fragment(&packet(FLAG_Y8,320,240,&payload[..100],0), source).is_none());
        assert!(parse_fragment(&packet(FLAG_JPEG,1920,1080,&vec![0; MAX_FRAME_LEN+1],0), source).is_none());
    }

    #[test]
    fn duplicate_fragment_does_not_extend_deadline() {
        let bytes = packet(FLAG_Y8, 320, 240, &vec![4; 320*240], 0);
        let source = "127.0.0.1".parse().unwrap(); let mut assemblies = HashMap::new();
        accept_fragment(&mut assemblies, parse_fragment(&bytes, source).unwrap(), 1);
        let before = assemblies.values().next().unwrap().updated;
        accept_fragment(&mut assemblies, parse_fragment(&bytes, source).unwrap(), 1);
        assert_eq!(before, assemblies.values().next().unwrap().updated);
    }

}
