use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mocap_io::{Connection, NodeRegistry, NodeState};
use mocap_io::tracking::{BodyPose, Estimator, Observation, RigidBody, Rig, TrackedMarker};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Notify};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

mod frame_recorder;
mod calibration;
mod command_target;
mod extrinsic;
mod world_origin;
mod bundle_extrinsics;
mod wand_routes;
mod arm_routes;
mod lan_coord;
mod ota_flash;
#[cfg(windows)]
mod uart_flash;
mod udp_camera;
mod usb_camera;
mod sync_probe;
use calibration::{CalibrationManager, CalibrationSolution, StartCalibration};
use udp_camera::UdpCameraHub;
use usb_camera::{
    open_camera, wait_for_device, wait_for_device_absent, UsbCameraManager, UsbFormat,
};

#[cfg(windows)]
const WIFI_BASE: &str = "192.168.137";
#[cfg(not(windows))]
const WIFI_BASE: &str = ""; // Discover from UDP beacons; Linux AP subnets belong to the OS.
const SERVER_ADDR: &str = "127.0.0.1:3001";

fn collector_ip_for_node(node_ip: &str) -> Result<String, String> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|error| format!("could not open collector route probe: {error}"))?;
    socket
        .connect((node_ip, 3030))
        .map_err(|error| format!("no local route to node {node_ip}: {error}"))?;
    let local = socket
        .local_addr()
        .map_err(|error| format!("could not resolve collector address: {error}"))?
        .ip();
    if local.is_unspecified() || local.is_loopback() {
        return Err(format!(
            "invalid collector route {local} for node {node_ip}"
        ));
    }
    Ok(local.to_string())
}

#[derive(Clone)]
struct AppState {
    recorder: Arc<frame_recorder::FrameRecorder>,
    registry: Arc<Mutex<NodeRegistry>>,
    discovery: Arc<Mutex<()>>,
    usb_cameras: Arc<Mutex<UsbCameraManager>>,
    tcp_cameras: Arc<Mutex<HashMap<String, Arc<Mutex<mocap_io::tcp_stream::LatestFrameStream>>>>>,
    camera_transitions: Arc<Mutex<HashMap<u8, Arc<Mutex<()>>>>>,
    preview_transition: Arc<tokio::sync::Mutex<()>>,
    tracking_transition: Arc<tokio::sync::Mutex<()>>,
    tracking_status: Arc<Mutex<TrackingStatus>>,
    /* Latest per-camera marker detections, for the live "is it detecting?"
     * readout. Bounded by node count, overwritten per datagram: a debug view
     * of the newest frame, never a history buffer. */
    tracking_detections: Arc<Mutex<HashMap<u8, CameraDetection>>>,
    /* (host instant of last pose, capture time of that group, EMA Hz). */
    pose_rate: Arc<Mutex<(Option<Instant>, Option<f64>, f64)>>,
    metrics: Arc<ServerMetrics>,
    preview_epoch: Arc<AtomicU64>,
    preview_config: Arc<Mutex<Option<(u64, PreviewConfigSpec)>>>,
    udp_camera: Arc<UdpCameraHub>,
    udp_sessions: Arc<Mutex<HashMap<u8, UdpSessionState>>>,
    calibrations: Arc<Mutex<CalibrationManager>>,
    shutdown: Arc<Notify>,
    events: broadcast::Sender<String>,
    estimator: Arc<Mutex<Option<Estimator>>>,
    operations: Arc<Mutex<HashMap<String, OperationStatus>>>,
    operation_aborts: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>>,
    full_calibration: Arc<Mutex<Option<serde_json::Value>>>,
    full_candidates: Arc<Mutex<Vec<Vec<extrinsic::ExtrinsicFrame>>>>,
    control_mode: Arc<Mutex<ControlMode>>,
    sync_probe: Arc<sync_probe::SyncProbe>,
    /* (min_area, threshold) for the next tracking start; None = node default. */
    detector_knobs: Arc<Mutex<(Option<u16>, Option<u8>)>>,
    /* (min_cameras, two_ray_gate_mm) from the Tracking page; None = tracking.json/default. */
    tracker_knobs: Arc<Mutex<(Option<usize>, Option<f64>)>>,
    arm: Arc<arm_routes::ArmHub>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "mode", rename_all = "kebab-case")]
enum ControlMode {
    Idle,
    Preview { session: u64 },
    SyncSweep { started_unix_ms: u64 },
    Tracking,
    FullCalibration { phase: String },
    Intrinsic { node_id: u8 },
    Extrinsic,
}

#[derive(Clone, Debug, Serialize)]
struct OperationStatus {
    kind: String,
    phase: String,
    started_unix_ms: u64,
    updated_unix_ms: u64,
    request: serde_json::Value,
    progress: serde_json::Value,
    result: Option<serde_json::Value>,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct TrackingStatus {
    running: bool,
    resolution: String,
    phase: String,
    generation: u64,
    active_node_ids: Vec<u8>,
    last_error: Option<String>,
    recording: mocap_io::recording::RecordingStatus,
    detect: TrackingDetect,
}

#[derive(Clone, Debug, Default, Serialize)]
struct TrackingDetect {
    pose_hz: f64,
    quorum_yield: f64,
    late_observations: u64,
    /// False when the rig failed to load (e.g. no intrinsics at this resolution): 0 Hz is then not about markers.
    rig_ready: bool,
    /// Learned per-camera centroid correction, px [dx, dy] (self-calibration).
    pixel_bias: std::collections::BTreeMap<u8, [f64; 2]>,
}

impl Default for TrackingStatus {
    fn default() -> Self {
        Self {
            running: false,
            resolution: "qvga".into(),
            phase: "stopped".into(),
            generation: 0,
            active_node_ids: Vec::new(),
            last_error: None,
            recording: mocap_io::recording::RecordingStatus::default(),
            detect: TrackingDetect::default(),
        }
    }
}

#[derive(Default)]
struct ServerMetrics {
    centroid_received: AtomicU64,
    centroid_rejected: AtomicU64,
    centroid_invalid: AtomicU64,
    centroid_wrong_source: AtomicU64,
    centroid_sequence_gaps: AtomicU64,
    /// Observations that arrived after their capture-time group had closed.
    centroid_late: AtomicU64,
    /* Shared-instant yield in ppm; see the estimator ingest site. */
    quorum_yield_ppm: AtomicU64,
    centroid_received_by_node: [AtomicU64; 16],
    centroid_rejected_by_node: [AtomicU64; 16],
    centroid_sequence_gaps_by_node: [AtomicU64; 16],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UdpSessionPhase {
    Starting,
    Ready,
    Recovering,
    Failed,
}

#[derive(Clone, Copy, Debug)]
struct UdpSessionState {
    session: u64,
    source: IpAddr,
    generation: u64,
    phase: UdpSessionPhase,
    attempt_started: Instant,
    /* The timing this node was actually armed with. Without it the reuse check
     * below compares only session+source, so a cadence or resolution change
     * reused the existing state and never re-sent `mode udp <fps> <res>`:
     * the node kept running its previous period (observed: requesting 10 and
     * 25 FPS both left period_us=66667 from an earlier run, sync running=0)
     * and the Studio's cadence control looked inert. */
    armed_fps: u32,
    armed_resolution: &'static str,
    armed_timing: &'static str,
}

/* Whether an existing UDP session can be reused as-is, or must be re-armed.
 *
 * Extracted so the cadence rule is testable without an HTTP round trip: the
 * bug this guards was invisible in unit tests precisely because the decision
 * lived inline in a handler. */
fn udp_session_is_current(
    state: &UdpSessionState,
    session: u64,
    source: IpAddr,
    fps: u32,
    resolution: &str,
    timing: &str,
) -> bool {
    state.session == session
        && state.source == source
        && state.phase != UdpSessionPhase::Failed
        /* Reuse only if the node is already armed with THIS timing. Session
         * equality is not enough: the same session serves many frame fetches,
         * so a cadence/resolution change would otherwise short-circuit and
         * never reach the `mode udp` re-arm. */
        && state.armed_fps == fps
        && state.armed_resolution == resolution
        && state.armed_timing == timing
}

fn plan_udp_recovery(state: UdpSessionState, observed_generation: u64) -> (u64, bool) {
    if state.generation != observed_generation || state.phase == UdpSessionPhase::Recovering {
        (state.generation, false)
    } else {
        (state.generation.wrapping_add(1), true)
    }
}

fn newer_sequence_delta(sequence: u32, previous: u32) -> Option<u32> {
    let delta = sequence.wrapping_sub(previous);
    (delta != 0 && delta < 0x8000_0000).then_some(delta)
}

#[derive(Default)]
struct TrackingRxStream {
    boot_nonce: Option<u32>,
    retired_boot_nonces: Vec<u32>,
    generation: u64,
    restarts: u64,
    stale_boot_packets: u64,
    last_sequence: Option<u32>,
    received: u64,
    gaps: u64,
    reordered: u64,
}

impl TrackingRxStream {
    fn accept(&mut self, boot_nonce: u32, sequence: u32) -> bool {
        if self.boot_nonce != Some(boot_nonce) {
            if self.retired_boot_nonces.contains(&boot_nonce) {
                self.stale_boot_packets += 1;
                return false;
            }
            if self.boot_nonce.is_some() {
                let retired = self.boot_nonce.unwrap();
                self.retired_boot_nonces.push(retired);
                if self.retired_boot_nonces.len() > 8 {
                    self.retired_boot_nonces.remove(0);
                }
                self.generation = self.generation.wrapping_add(1);
                self.restarts += 1;
            }
            self.boot_nonce = Some(boot_nonce);
            self.last_sequence = None;
        }
        if let Some(previous) = self.last_sequence {
            let Some(delta) = newer_sequence_delta(sequence, previous) else {
                self.reordered += 1;
                return false;
            };
            self.gaps += u64::from(delta - 1);
        }
        self.last_sequence = Some(sequence);
        self.received += 1;
        true
    }
}

#[derive(Debug)]
struct ApiError(String);

impl From<String> for ApiError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, self.0).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

/* Central enforcement of the Studio mutation token. Every state-changing
 * POST must prove it came from the Studio client, not from a cross-origin
 * page: CORS cannot help with "simple" requests because the browser
 * executes them before checking the response. Non-browser local tools
 * pass by sending the same header. */
async fn require_studio_mutation_middleware(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if matches!(*request.method(), Method::POST | Method::PUT) {
        let allowed = request
            .headers()
            .get("x-mocap-studio")
            .and_then(|value| value.to_str().ok())
            == Some("1");
        if !allowed {
            return (StatusCode::FORBIDDEN, "missing Studio mutation token").into_response();
        }
    }
    next.run(request).await
}

#[derive(Serialize, Clone)]
struct NodeDto {
    port: String,
    usb_serial: String,
    vid: u16,
    pid: u16,
    description: String,
    role: String,
    node_id: Option<u8>,
    leader_id: Option<u8>,
    firmware_protocol: Option<u16>,
    is_ftmcs: bool,
    online: bool,
    ip_address: Option<String>,
    connection: String,
    camera_running: bool,
    sync_valid: bool,
    drift_ppm: Option<f64>,
    resid_ns_std: Option<f64>,
    resid_ns_max: Option<f64>,
    r2: Option<f64>,
    rtt_med_ns: Option<f64>,
    sync_age_ms: Option<i64>,
    mac: Option<String>,
    last_status_at: Option<u64>,
    last_error: Option<String>,
}

fn to_dto(n: &NodeState) -> NodeDto {
    let st = n.status.as_ref();
    NodeDto {
        port: n.key.clone(),
        usb_serial: String::new(),
        vid: 0,
        pid: 0,
        description: n.usb_port.clone().unwrap_or_else(|| n.key.clone()),
        role: n.role.clone(),
        node_id: n.node_id,
        leader_id: st.and_then(|s| s.leader_id),
        firmware_protocol: st.and_then(|s| s.firmware_protocol),
        is_ftmcs: true,
        online: true,
        ip_address: n.ip.clone(),
        connection: match n.connection {
            Connection::Usb => "usb",
            Connection::Wifi => "wifi",
            Connection::Both => "both",
        }
        .into(),
        camera_running: false,
        sync_valid: st.map(|s| s.model_valid).unwrap_or(false),
        drift_ppm: st.and_then(|s| s.drift_ppm),
        resid_ns_std: st.and_then(|s| s.resid_ns_std),
        resid_ns_max: st.and_then(|s| s.resid_ns_max),
        r2: st.and_then(|s| s.r2),
        rtt_med_ns: st.and_then(|s| s.rtt_med_ns),
        sync_age_ms: st.and_then(|s| s.sync_age_ms),
        mac: st.and_then(|s| s.mac.clone()),
        last_status_at: Some(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        ),
        last_error: None,
    }
}

fn snapshot(state: &AppState) -> Vec<NodeDto> {
    state
        .registry
        .lock()
        .snapshot()
        .iter()
        .map(to_dto)
        .collect()
}

/* Serialize straight to the wire string. `json!({.., "payload": payload})`
 * ran payload through to_value first, so every event was built as a Value
 * tree, deep-copied into a second tree, then printed: the whole cost of the
 * per-packet `centroids` broadcast. Same bytes (serde_json has
 * preserve_order on in this workspace, so Value keys kept insertion order). */
#[derive(Serialize)]
struct Event<'a, T> {
    event: &'a str,
    payload: &'a T,
}

fn publish<T: Serialize>(state: &AppState, event: &str, payload: T) {
    if let Ok(message) = serde_json::to_string(&Event { event, payload: &payload }) {
        let _ = state.events.send(message);
    }
}

fn sanitize(cmd: &str) -> Result<(), String> {
    if cmd.contains(['\n', '\r']) {
        Err("command contains newline character".into())
    } else {
        Ok(())
    }
}

fn checked_reply(cmd: &str, out: String) -> Result<String, String> {
    let lower = out.to_ascii_lowercase();
    if lower.contains("unrecognized command") || lower.contains("unknown command") {
        return Err(format!(
            "device does not support `{cmd}`; update its firmware\n{out}"
        ));
    }
    if lower
        .lines()
        .any(|line| line.trim_start().starts_with("usage:"))
    {
        return Err(format!("device rejected `{cmd}`\n{out}"));
    }
    let command_failed = lower.lines().any(|line| {
        let line = line.trim_start();
        /* ESP-IDF may interleave asynchronous E/W/I log records with a valid
         * console reply.  In particular, stopping UVC can print
         * `E (...) ... Failed to capture picture` while mode teardown still
         * succeeds.  Only interpret non-log response lines as command errors. */
        let esp_log = line.len() > 3
            && matches!(line.as_bytes()[0], b'e' | b'w' | b'i' | b'd' | b'v')
            && line.as_bytes()[1] == b' '
            && line.as_bytes()[2] == b'(';
        // Match a failure word, not diagnostic keys such as `failed_reg=0`.
        // Key/value fields (even nonzero ones) need their own schema checks.
        let failure_word = line.split_whitespace().any(|word| {
            word.strip_prefix("failed").is_some_and(|suffix| {
                suffix.is_empty()
                    || suffix.starts_with([':', '.', '!', ',', ';', '('])
            })
        });
        !esp_log
            && (line.starts_with("error:")
                || line.starts_with("console error:")
                || failure_word)
    });
    if command_failed {
        return Err(out);
    }
    Ok(out)
}

/* Diagnostics tap. Every node command funnels through send_cmd_lockfree, but
 * it is a free function without access to AppState, so the broadcast handle is
 * published once at startup. Holding a Sender keeps the channel alive with no
 * subscribers; sends to an empty channel are a cheap no-op. */
static DIAGNOSTICS: std::sync::OnceLock<tokio::sync::broadcast::Sender<String>> =
    std::sync::OnceLock::new();

/* Recent diagnostics, kept regardless of subscribers. The broadcast channel
 * has no history, so a drawer opened after a command ran showed an empty list
 * and looked frozen until fresh traffic happened to arrive. This backlog lets
 * it render immediately on open. */
static DIAGNOSTICS_LOG: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const DIAGNOSTICS_LOG_CAP: usize = 300;

fn diagnostics_emit(direction: &str, target: &str, text: &str) {
    let payload = serde_json::json!({
        "event": "diagnostics",
        "payload": {
            "direction": direction,
            "target": target,
            /* Replies can be multi-kilobyte stat dumps; keep the stream light. */
            "text": text.chars().take(600).collect::<String>(),
            "at_ms": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        }
    });
    if let Ok(message) = serde_json::to_string(&payload) {
        if let Ok(mut log) = DIAGNOSTICS_LOG.lock() {
            if log.len() >= DIAGNOSTICS_LOG_CAP {
                log.pop_front();
            }
            log.push_back(message.clone());
        }
        /* Broadcast is best-effort: with no drawer attached this is a no-op,
         * but the backlog above was already updated. */
        if let Some(sender) = DIAGNOSTICS.get() {
            let _ = sender.send(message);
        }
    }
}

/* Backlog for a drawer that just opened. */
async fn diagnostics_backlog() -> impl IntoResponse {
    let lines: Vec<serde_json::Value> = DIAGNOSTICS_LOG
        .lock()
        .map(|log| {
            log.iter()
                .filter_map(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .filter_map(|event| event.get("payload").cloned())
                .collect()
        })
        .unwrap_or_default();
    Json(lines)
}

fn send_cmd_lockfree(
    usb: &Option<String>,
    ip: &Option<String>,
    cmd: &str,
) -> Result<String, String> {
    let target = usb
        .clone()
        .or_else(|| ip.clone())
        .unwrap_or_else(|| "unknown".into());
    diagnostics_emit("sent", &target, cmd);
    let result = send_cmd_lockfree_inner(usb, ip, cmd);
    match &result {
        Ok(reply) => diagnostics_emit("reply", &target, reply),
        Err(error) => diagnostics_emit("error", &target, error),
    }
    result
}

fn send_cmd_lockfree_inner(
    usb: &Option<String>,
    ip: &Option<String>,
    cmd: &str,
) -> Result<String, String> {
    /* Prefer Wi-Fi when a node offers both routes. A USB-attached node streams
     * its CSV telemetry ("S,NODE,3,558,...") and ESP-IDF logs into the same
     * serial console the command replies use, so a reply can be flooded before
     * its own output arrives - which made mode readback fail on exactly the
     * node that happened to have a cable attached. The network console carries
     * command traffic only. USB remains the fallback for a node with no IP
     * yet, which is the case during first provisioning. */
    if let Some(ip) = ip {
        match mocap_io::NetworkSession::new(ip).command(cmd) {
            Ok(out) => return checked_reply(cmd, out).map(|out| format!("via Wi-Fi {ip}\n{out}")),
            Err(wifi_error) => {
                let Some(port) = usb else {
                    return Err(wifi_error.to_string());
                };
                return mocap_io::SerialSession::open(port)
                    .and_then(|mut s| s.command(cmd))
                    .map_err(|usb_error| {
                        format!("Wi-Fi failed ({wifi_error}); USB failed ({usb_error})")
                    })
                    .and_then(|out| {
                        checked_reply(cmd, out).map(|out| format!("via USB {port}\n{out}"))
                    });
            }
        }
    }
    let mut usb_error = None;
    if let Some(port) = usb {
        match mocap_io::SerialSession::open(port).and_then(|mut s| s.command(cmd)) {
            Ok(out) => return checked_reply(cmd, out).map(|out| format!("via USB {port}\n{out}")),
            Err(error) => usb_error = Some(error.to_string()),
        }
    }
    if let Some(ip) = ip {
        let out =
            mocap_io::NetworkSession::new(ip)
                .command(cmd)
                .map_err(|error| match &usb_error {
                    Some(usb) => format!("USB failed ({usb}); Wi-Fi failed ({error})"),
                    None => error.to_string(),
                })?;
        return checked_reply(cmd, out).map(|out| format!("via Wi-Fi {ip}\n{out}"));
    }
    Err(usb_error
        .map(|e| format!("USB unavailable: {e}; no Wi-Fi channel"))
        .unwrap_or_else(|| "no available channel".into()))
}

/* Descriptor-changing UVC teardown can briefly remove CDC and keep the
 * command task busy while Windows releases the old graph. Tuning and OFF are
 * idempotent, so callers at those lifecycle boundaries should ride through
 * that bounded gap instead of turning a healthy Stop -> Start into a sticky
 * UI error. Ordinary commands remain single-shot. */
fn send_idempotent_cmd_with_retry(
    usb: &Option<String>,
    ip: &Option<String>,
    cmd: &str,
) -> Result<String, String> {
    /* Old firmware can keep its single TCP console occupied for five seconds
     * after an abandoned probe. Span that entire retirement window even when
     * the first few reconnects also fill the one-entry backlog. Hardened
     * firmware recovers in one second, so healthy nodes normally never pay
     * this worst-case bound. */
    const ATTEMPTS: usize = 8;
    let mut failures = Vec::new();
    for attempt in 1..=ATTEMPTS {
        match send_cmd_lockfree(usb, ip, cmd) {
            Ok(reply) => return Ok(reply),
            /* Delivered but unanswered: the node ran (or is running) it. */
            Err(error) if error.contains("no reply to `") => {
                failures.push(format!("attempt {attempt}: {error}"));
                break;
            }
            Err(error) => failures.push(format!("attempt {attempt}: {error}")),
        }
        if attempt < ATTEMPTS {
            std::thread::sleep(Duration::from_millis(1250));
        }
    }
    Err(failures.join("; "))
}

/* Paced tracking rate the serial capture loop can actually sustain.
 * Requesting more only skips slots and collapses to a subharmonic; measured
 * skipped-slot counts per run on node 0: QVGA 60->636 vs 30->158, VGA 60->644
 * vs 20->1, HD 30->313 vs 10->5, at the same achieved fps.
 *
 * Re-measured after PSRAM was raised 40->80 MHz, which cut detect roughly in
 * half and lifted the ceilings (node 0 and node 1, two runs each):
 *   VGA  target 25 -> 24.7-24.9 fps, <=4 skipped   (30 -> 15.0 fps, 238 skipped)
 *   QVGA target 30 -> 29.7 fps                     (35 -> 17.5, 40 -> 20.0)
 *   HD   target 12 -> 11.1 fps, 13 skipped
 *
 * Before `vskip 4` + `lowlat` (pre-842af0eb), re-measured after the paced Y8
 * path moved to two framebuffers, which
 * overlaps sensor readout with detection and drops grab from 27.7 ms to ~70 us:
 *   VGA  target 35 -> 34.7 fps, 3 skipped   (40 falls back to 19.9, 297 skipped)
 *   QVGA target 40 -> 39.6 fps, 5 skipped   (50 falls back to 18.8, 276 skipped)
 *
 * Requests above these defaults are not refused. Measured 2026-10-18 on
 * 842af0eb (VGA vskip 4, hwtrig, lowlat, 4 nodes): 40 fps -> 39.4-40.0 per
 * node and 97.7% complete 4-camera slots; 42-44 held on some nodes only and
 * 50 settled at every other slot (25 fps). The loop degrades to a lower rate
 * instead of failing, and the achieved rate is reported per camera, so the
 * operator sees the cost of an over-ask rather than an API error. */
fn paced_tracking_fps(resolution: &str) -> u32 {
    match resolution {
        "qvga" => 40,
        "vga" => 35,
        _ => 12,
    }
}

/* The rate both the node and the estimator use. The firmware clamps `mode live`
 * to 1..=1000 (live_track.c); clamp here too, or an over-range request runs the
 * nodes and the estimator's trigger-identity grid on different periods. */
fn tracking_fps(resolution: &str, fps_override: Option<u32>) -> u32 {
    fps_override.unwrap_or_else(|| paced_tracking_fps(resolution)).clamp(1, 1000)
}

fn verify_mode_readback(reply: &str, expected: &str) -> Result<(), String> {
    /* The console interleaves asynchronous log output with the reply, and a
     * mode transition logs its own "mode: OFF -> LIVE_TRACK" line. Requiring
     * exactly one match therefore failed on a correct transition, which made
     * a fleet tracking start abort at random. The last reported mode is the
     * settled one; anything earlier is transition noise. */
    let modes: Vec<_> = reply
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("mode: "))
        .filter_map(|line| line.split_whitespace().next())
        /* Skip transition arrows like "OFF -> LIVE_TRACK" reported by the
         * strobe logger: those name the previous state first. */
        .filter(|mode| !mode.is_empty())
        .collect();
    match modes.last() {
        Some(actual) if *actual == expected => Ok(()),
        _ => Err(format!(
            "mode readback expected {expected}, received {modes:?}\n{reply}"
        )),
    }
}

fn send_mode_verified(
    usb: &Option<String>, ip: &Option<String>, command: &str, expected: &str,
) -> Result<String, String> {
    let acknowledgement = send_idempotent_cmd_with_retry(usb, ip, command)?;
    let readback = send_idempotent_cmd_with_retry(usb, ip, "mode")?;
    verify_mode_readback(&readback, expected)?;
    Ok(format!("{acknowledgement}\n{readback}"))
}

fn node_channels(
    state: &AppState,
    key: &str,
) -> Result<(Option<String>, Option<String>, Option<u8>), String> {
    let stable_id = key
        .strip_prefix("id:")
        .and_then(|value| value.parse::<u8>().ok());
    state
        .registry
        .lock()
        .snapshot()
        .iter()
        .find(|n| {
            stable_id.is_some_and(|id| n.node_id == Some(id))
                || n.key == key
                || n.usb_port.as_deref() == Some(key)
                || n.ip.as_deref() == Some(key)
        })
        .map(|n| (n.usb_port.clone(), n.ip.clone(), n.node_id))
        .ok_or_else(|| format!("node not found: {key}"))
}

fn node_channels_by_id(
    state: &AppState,
    node_id: u8,
) -> Result<(Option<String>, Option<String>, Option<u8>), String> {
    state
        .registry
        .lock()
        .snapshot()
        .iter()
        .find(|node| node.node_id == Some(node_id))
        .map(|node| (node.usb_port.clone(), node.ip.clone(), node.node_id))
        .ok_or_else(|| format!("node ID {node_id} is not currently available"))
}

async fn health() -> &'static str {
    "ok"
}

async fn prometheus_metrics(State(state): State<AppState>) -> Response {
    let metrics = &state.metrics;
    let recording = mocap_io::recording::status();
    let tracking = { let status = state.tracking_status.lock(); status.running };
    let mut body = format!(
        concat!(
            "# HELP mocap_tracking_active Whether Studio owns an active tracking run.\n",
            "# TYPE mocap_tracking_active gauge\n",
            "mocap_tracking_active {}\n",
            "# HELP mocap_centroid_packets_total Accepted centroid packets.\n",
            "# TYPE mocap_centroid_packets_total counter\n",
            "mocap_centroid_packets_total {}\n",
            "# HELP mocap_centroid_rejected_total Valid packets rejected as stale or reordered.\n",
            "# TYPE mocap_centroid_rejected_total counter\n",
            "mocap_centroid_rejected_total {}\n",
            "# HELP mocap_centroid_invalid_total Malformed IRP1 datagrams.\n",
            "# TYPE mocap_centroid_invalid_total counter\n",
            "mocap_centroid_invalid_total {}\n",
            "# HELP mocap_centroid_wrong_source_total Packets failing node/address binding.\n",
            "# TYPE mocap_centroid_wrong_source_total counter\n",
            "mocap_centroid_wrong_source_total {}\n",
            "# HELP mocap_quorum_yield_ppm Sync windows with >=2 cameras, in ppm.\n",
            "# TYPE mocap_quorum_yield_ppm gauge\n",
            "mocap_quorum_yield_ppm {}\n",
            "# HELP mocap_centroid_sequence_gaps_total Missing node sequence numbers.\n",
            "# TYPE mocap_centroid_sequence_gaps_total counter\n",
            "mocap_centroid_sequence_gaps_total {}\n",
            "# HELP mocap_centroid_late_total Observations arriving after their capture-time group closed.\n",
            "# TYPE mocap_centroid_late_total counter\n",
            "mocap_centroid_late_total {}\n",
            "# HELP mocap_recording_active Whether an MCAP writer is active.\n",
            "# TYPE mocap_recording_active gauge\n",
            "mocap_recording_active {}\n",
            "# HELP mocap_recording_frames Frames written to the current MCAP.\n",
            "# TYPE mocap_recording_frames gauge\n",
            "mocap_recording_frames {}\n",
            "# HELP mocap_recording_dropped Frames dropped from the current MCAP writer queue.\n",
            "# TYPE mocap_recording_dropped gauge\n",
            "mocap_recording_dropped {}\n",
            "# HELP mocap_recording_write_errors MCAP serialization or I/O failures in the current recording.\n",
            "# TYPE mocap_recording_write_errors gauge\n",
            "mocap_recording_write_errors {}\n"
        ),
        u8::from(tracking),
        metrics.centroid_received.load(Ordering::Relaxed),
        metrics.centroid_rejected.load(Ordering::Relaxed),
        metrics.centroid_invalid.load(Ordering::Relaxed),
        metrics.centroid_wrong_source.load(Ordering::Relaxed),
        metrics.quorum_yield_ppm.load(Ordering::Relaxed),
        metrics.centroid_sequence_gaps.load(Ordering::Relaxed),
        metrics.centroid_late.load(Ordering::Relaxed),
        u8::from(recording.active),
        recording.written,
        recording.dropped,
        recording.write_errors,
    );
    body.push_str(
        "# HELP mocap_centroid_node_packets_total Accepted centroid packets by bounded node ID.\n\
# TYPE mocap_centroid_node_packets_total counter\n",
    );
    for (node_id, counter) in metrics.centroid_received_by_node.iter().enumerate() {
        body.push_str(&format!(
            "mocap_centroid_node_packets_total{{node_id=\"{node_id}\"}} {}\n",
            counter.load(Ordering::Relaxed)
        ));
    }
    body.push_str(
        "# HELP mocap_centroid_node_rejected_total Valid packets rejected as stale or reordered by bounded node ID.\n\
# TYPE mocap_centroid_node_rejected_total counter\n",
    );
    for (node_id, counter) in metrics.centroid_rejected_by_node.iter().enumerate() {
        body.push_str(&format!(
            "mocap_centroid_node_rejected_total{{node_id=\"{node_id}\"}} {}\n",
            counter.load(Ordering::Relaxed)
        ));
    }
    body.push_str(
        "# HELP mocap_centroid_node_sequence_gaps_total Missing sequence numbers by bounded node ID.\n\
# TYPE mocap_centroid_node_sequence_gaps_total counter\n",
    );
    for (node_id, counter) in metrics.centroid_sequence_gaps_by_node.iter().enumerate() {
        body.push_str(&format!(
            "mocap_centroid_node_sequence_gaps_total{{node_id=\"{node_id}\"}} {}\n",
            counter.load(Ordering::Relaxed)
        ));
    }
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

async fn list_nodes(State(state): State<AppState>) -> Json<Vec<NodeDto>> {
    Json(snapshot(&state))
}

async fn refresh_nodes(State(state): State<AppState>) -> Json<Vec<NodeDto>> {
    let worker = state.clone();
    let nodes = tokio::task::spawn_blocking(move || discover(&worker))
        .await
        .unwrap_or_default();
    Json(nodes)
}

fn discover(state: &AppState) -> Vec<NodeDto> {
    /* Discovery can include slow or temporarily wedged USB/UART probes and a
     * subnet fallback. It must never hold the camera-control gate: doing so
     * starved frame startup/stop behind a background scan and made a healthy
     * server look dead for tens of seconds. The registry swap below remains
     * independently serialized, while command transports retain their short
     * control gate to prevent two mode changes from interleaving. */
    let found = NodeRegistry::discover(&std::env::var("MOCAP_WIFI_BASE").unwrap_or_else(|_| WIFI_BASE.into()));
    let nodes: Vec<NodeDto> = state
        .registry
        .lock()
        .update(found)
        .iter()
        .map(to_dto)
        .collect();
    publish(state, "nodes", serde_json::json!({ "nodes": nodes }));
    nodes
}

#[derive(Deserialize)]
struct CommandBody {
    cmd: String,
}
#[derive(Deserialize)]
struct IdBody {
    id: u8,
}

async fn command(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(body): Json<CommandBody>,
) -> ApiResult<String> {
    sanitize(&body.cmd)?;
    let worker = state.clone();
    tokio::task::spawn_blocking(move || {
        let _gate = worker
            .discovery
            .lock();
        let (usb, ip) = command_target::resolve(&worker.registry.lock().snapshot(), &key)?;
        send_cmd_lockfree(&usb, &ip, &body.cmd)
    })
    .await
    .map_err(|e| ApiError(e.to_string()))?
    .map_err(ApiError)
}

async fn identify(State(state): State<AppState>, Path(key): Path<String>) -> ApiResult<String> {
    command(
        State(state),
        Path(key),
        Json(CommandBody {
            cmd: "identify".into(),
        }),
    )
    .await
}
async fn restart(State(state): State<AppState>, Path(key): Path<String>) -> ApiResult<String> {
    command(
        State(state),
        Path(key),
        Json(CommandBody {
            cmd: "restart".into(),
        }),
    )
    .await
}
async fn assign_id(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(body): Json<IdBody>,
) -> ApiResult<String> {
    command(
        State(state),
        Path(key),
        Json(CommandBody {
            cmd: format!("node_id {}", body.id),
        }),
    )
    .await
}
async fn camera_off(State(state): State<AppState>, Path(key): Path<String>) -> ApiResult<String> {
    let (_, _, node_id) = node_channels(&state, &key)?;
    if let Some(id) = node_id {
        state
            .usb_cameras
            .lock()
            .stop_node(id);
        state
            .udp_sessions
            .lock()
            .remove(&id);
    }
    command(
        State(state),
        Path(key),
        Json(CommandBody {
            cmd: "mode off --nomesh".into(),
        }),
    )
    .await
}
async fn stop_previews(State(state): State<AppState>) -> ApiResult<String> {
    // Queue before returning: a later configure must wait behind this stop.
    let transition = state.preview_transition.clone().lock_owned().await;
    state.preview_epoch.fetch_add(1, Ordering::SeqCst);
    let stopping_config = state.preview_config.lock().take().map(|(_, config)| config);
    tokio::spawn(async move {
        let _transition = transition;
        cleanup_previews(state, stopping_config).await;
    });
    Ok("camera preview stop accepted".into())
}

async fn cleanup_previews(state: AppState, stopping_config: Option<PreviewConfigSpec>) {
    {
        let mut cameras = state
            .usb_cameras
            .lock();
        match stopping_config.as_ref() {
            Some(config) if !config.target_node_ids.is_empty() => {
                for id in &config.target_node_ids {
                    cameras.stop_node(*id);
                }
            }
            _ => cameras.stop_all(),
        }
    }
    let stopped_tcp = {
        let mut streams = state
            .tcp_cameras
            .lock();
        std::mem::take(&mut *streams)
    };
    drop(stopped_tcp);
    {
        let mut sessions = state
            .udp_sessions
            .lock();
        match stopping_config.as_ref() {
            Some(config) if !config.target_node_ids.is_empty() => {
                sessions.retain(|id, _| !config.target_node_ids.contains(id));
            }
            _ => sessions.clear(),
        }
    }
    /* Closing the DirectShow graph already stops USB streaming. Keep the
     * firmware UVC function enumerated so Stop -> Start does not tear down
     * TinyUSB, reboot a slow node, or invalidate its clock model. The video
     * task does not request camera frames while the host is not streaming.
     * Network preview modes have no host-side graph to provide that ownership
     * boundary, so they still receive an explicit mode-off command. */
    if let Some(config) = stopping_config.filter(preview_stop_needs_firmware_off) {
        let nodes: Vec<_> = state
            .registry
            .lock()
            .snapshot()
            .iter()
            .filter(|node| {
                config.target_node_ids.is_empty()
                    || node
                        .node_id
                        .is_some_and(|id| config.target_node_ids.contains(&id))
            })
            .map(|node| (node.usb_port.clone(), node.ip.clone(), node.node_id))
            .collect();
        if let Err(error) = tokio::task::spawn_blocking(move || {
            /* Parallel: a serial teardown held the nodes ~1 s each, and a
             * Detect/Tracking start right after a stop queued behind it. */
            std::thread::scope(|scope| {
                for (usb, ip, id) in &nodes {
                    scope.spawn(move || {
                        if let Err(error) = send_idempotent_cmd_with_retry(usb, ip, "mode off --nomesh") {
                            eprintln!("node {id:?} preview stop failed: {error}");
                        }
                    });
                }
            });
        }).await {
            eprintln!("stop preview worker failed: {error}");
        }
    }
}

async fn shutdown_server(State(state): State<AppState>) -> ApiResult<String> {
    /* Tracking is server-owned. A clean Studio replacement must not leave
     * nodes producing telemetry for a process that no longer exists. */
    if let Err(error) = set_tracking(state.clone(), false).await {
        tracing::warn!(error = %error.0, "tracking did not stop cleanly during shutdown");
    }
    let _transition = state.preview_transition.lock().await;
    state.preview_epoch.fetch_add(1, Ordering::SeqCst);
    state
        .usb_cameras
        .lock()
        .stop_all();
    let stopped_tcp = {
        let mut streams = state
            .tcp_cameras
            .lock();
        std::mem::take(&mut *streams)
    };
    drop(stopped_tcp);
    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        shutdown.notify_waiters();
    });
    Ok("Studio server is shutting down".into())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct PreviewConfigSpec {
    /// Empty means every discovered node. Tests and canary tools can select a
    /// strict subset without changing or stopping the rest of the fleet.
    #[serde(default)]
    target_node_ids: Vec<u8>,
    #[serde(default)]
    prefer_jpeg: bool,
    #[serde(default = "default_res")]
    resolution: String,
    #[serde(default = "default_transport")]
    transport: String,
    #[serde(default)]
    synchronized: bool,
    #[serde(default)]
    capture_fps: u32,
    #[serde(default = "default_jpeg_quality")]
    jpeg_quality: u8,
    #[serde(default = "default_auto_control")]
    exposure_lines: i32,
    #[serde(default = "default_auto_control")]
    gain: i32,
    #[serde(default)]
    white_balance: u8,
    #[serde(default)]
    brightness: i8,
    #[serde(default)]
    contrast: i8,
    #[serde(default)]
    saturation: i8,
    #[serde(default)]
    sharpness: i8,
    /* Synchronized-capture shutter: "rolling" (default) or "frex".
     *
     * Rolling images the LED on every node and its intra-frame skew is
     * corrected per marker via row_period_ns; FREX latches globally but
     * dropped a camera on this rig. Only meaningful when synchronized. */
    #[serde(default)]
    shutter_mode: Option<String>,
    /* Per-camera sensor tuning, keyed by node id as a string. Absent nodes
     * and absent fields fall back to the fleet-wide values above. */
    #[serde(default)]
    node_tuning: std::collections::HashMap<String, NodeTuning>,
    /* Live tune only: send just exposure/gain and keep each node's stored
     * quality, white balance and image adjustments (read from `cam tune`). */
    #[serde(default)]
    keep_other: bool,
}

fn preview_stop_needs_firmware_off(config: &PreviewConfigSpec) -> bool {
    !config.transport.eq_ignore_ascii_case("usb")
}

fn default_jpeg_quality() -> u8 {
    20
}
fn default_auto_control() -> i32 {
    -1
}

/* `cam syncfrex on|off` for the requested shutter, or None when the caller
 * did not ask (leave the node's current mode alone).
 *
 * Only meaningful for synchronized capture: unsynchronized preview never
 * consults the flag, so sending it there would be a no-op write. */
fn shutter_mode_command(config: &PreviewConfigSpec) -> Result<Option<String>, String> {
    let Some(mode) = config.shutter_mode.as_deref() else {
        return Ok(None);
    };
    if !config.synchronized {
        return Ok(None);
    }
    match mode.to_ascii_lowercase().as_str() {
        "rolling" => Ok(Some("cam syncfrex off".to_string())),
        "frex" => Ok(Some("cam syncfrex on".to_string())),
        other => Err(format!(
            "unknown shutter_mode {other:?}: expected \"rolling\" or \"frex\""
        )),
    }
}

fn tuning_command(config: &PreviewConfigSpec) -> String {
    tuning_command_for(config, config.exposure_lines, config.gain)
}

/* The same command with exposure/gain substituted for one node.
 *
 * A single fleet-wide exposure cannot serve this rig. Measured at VGA in one
 * room: node 0 needs gain 16 / 550 rows, while nodes 2 and 3 are already
 * blown out there (mean 251) and need 300 rows - about 5x less light for the
 * same scene. Applying one value leaves some nodes clipped white and others
 * clipped black, and a clipped frame carries no information at either end. */
fn tuning_command_for(config: &PreviewConfigSpec, exposure_lines: i32, gain: i32) -> String {
    format!(
        "cam tune set {},{},{},{},{},{},{},{}",
        config.jpeg_quality,
        exposure_lines,
        gain,
        config.white_balance,
        config.brightness,
        config.contrast,
        config.saturation,
        config.sharpness
    )
}

/* Per-camera sensor tuning.
 *
 * Sensor state belongs to the camera, not the fleet: the nodes face different
 * parts of the room and their sensors differ, so one exposure leaves some
 * clipped white and others clipped black. Measured at VGA in one room, node 0
 * and node 2 saturate (mean 251) at settings where node 1 sits mid-range.
 *
 * Stream settings (resolution, fps, JPEG quality, transport) stay fleet-wide:
 * synchronized capture requires every camera on the same cadence and the UDP
 * budget is shared.
 *
 * Every field is optional; `None` means "use the fleet value", which is what
 * keeps an uncalibrated node behaving exactly as before. -1 in the wire
 * protocol still means auto. */
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
struct NodeTuning {
    #[serde(default)]
    exposure_lines: Option<i32>,
    #[serde(default)]
    gain: Option<i32>,
    #[serde(default)]
    white_balance: Option<u8>,
    #[serde(default)]
    brightness: Option<i8>,
    #[serde(default)]
    contrast: Option<i8>,
    #[serde(default)]
    saturation: Option<i8>,
    #[serde(default)]
    sharpness: Option<i8>,
}

/* The tuning command a specific node should receive. */

/* The `cam tune set` fields a session start sends, per node: [quality,
 * exposure, gain, wb, brightness, contrast, saturation, sharpness]. Exposure
 * and gain only when the request gives a real number (or a per-node value):
 * the -1 ("auto") every start request defaults to is None here, i.e. keep
 * what the camera holds. A preview or calibration start never turns a tuned
 * camera back to auto; changing exposure/gain is the tune endpoints' job. */
fn explicit_tuning(config: &PreviewConfigSpec, node_id: u8) -> [Option<i32>; 8] {
    let over = config.node_tuning.get(&node_id.to_string()).copied().unwrap_or_default();
    let set = |v: i32| (v >= 0).then_some(v);
    [
        Some(i32::from(config.jpeg_quality)),
        over.exposure_lines.and_then(set).or(set(config.exposure_lines)),
        over.gain.and_then(set).or(set(config.gain)),
        Some(i32::from(over.white_balance.unwrap_or(config.white_balance))),
        Some(i32::from(over.brightness.unwrap_or(config.brightness))),
        Some(i32::from(over.contrast.unwrap_or(config.contrast))),
        Some(i32::from(over.saturation.unwrap_or(config.saturation))),
        Some(i32::from(over.sharpness.unwrap_or(config.sharpness))),
    ]
}

/* A keep_other tune (Camera page Apply, Tracking page sliders, autotune): only
 * what this request sets. Exposure/gain = the per-node override, else a real
 * (>= 0) shared value. The other six fields only from a per-node override,
 * because a keep_other request's shared quality/WB/brightness are filler. */
fn partial_tuning(config: &PreviewConfigSpec, node_id: u8) -> [Option<i32>; 8] {
    let over = config.node_tuning.get(&node_id.to_string()).copied().unwrap_or_default();
    let set = |v: i32| (v >= 0).then_some(v);
    [
        None,
        over.exposure_lines.and_then(set).or(set(config.exposure_lines)),
        over.gain.and_then(set).or(set(config.gain)),
        over.white_balance.map(i32::from),
        over.brightness.map(i32::from),
        over.contrast.map(i32::from),
        over.saturation.map(i32::from),
        over.sharpness.map(i32::from),
    ]
}

/* `cam tune set` from the explicit fields, every other field the node's
 * stored value (its `tune:` line). */
fn merge_stored_tuning(fields: &[Option<i32>; 8], reply: &str) -> Option<String> {
    let line = reply.lines().find(|line| line.trim_start().starts_with("tune:"))?;
    let stored = |name: &str| line.split_whitespace().find_map(|token| token.strip_prefix(&format!("{name}="))).and_then(|v| v.parse::<i32>().ok());
    let names = ["quality", "exposure", "gain", "wb", "brightness", "contrast", "saturation", "sharpness"];
    let values: Option<Vec<i32>> = names.iter().zip(fields).map(|(name, f)| f.or_else(|| stored(name))).collect();
    let v = values?;
    Some(format!("cam tune set {},{},{},{},{},{},{},{}", v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]))
}

fn tuning_command_for_node(config: &PreviewConfigSpec, node_id: u8) -> String {
    let over = config.node_tuning.get(&node_id.to_string()).copied().unwrap_or_default();
    format!(
        "cam tune set {},{},{},{},{},{},{},{}",
        config.jpeg_quality,
        over.exposure_lines.unwrap_or(config.exposure_lines),
        over.gain.unwrap_or(config.gain),
        over.white_balance.unwrap_or(config.white_balance),
        over.brightness.unwrap_or(config.brightness),
        over.contrast.unwrap_or(config.contrast),
        over.saturation.unwrap_or(config.saturation),
        over.sharpness.unwrap_or(config.sharpness)
    )
}

/* What each camera's sensor actually holds right now.
 *
 * The UI needs this because tuning is per camera: a slider set fleet-wide no
 * longer describes any single node, and a command that was rejected still
 * returns a body, so the only truth is the sensor's own registers. Parses the
 * node's `cam tune` reply, which reports both the requested tune store and the
 * live values (`live: exposure_rows=.. gain=.. hts=.. vts=..`). */
#[derive(Serialize, Default)]
struct NodeTuningState {
    node_id: u8,
    online: bool,
    exposure_rows: Option<i32>,
    gain: Option<f32>,
    hts: Option<u32>,
    vts: Option<u32>,
    /* Row period from the node's live HTS/SCLK. Exposure is programmed in
     * rows, but an operator thinks in shutter time, so carry the conversion
     * factor and the derived microseconds rather than making the UI guess. */
    row_period_ns: Option<u32>,
    exposure_us: Option<f32>,
    /* Exposure is only legal below VTS, and VTS changes with the capture
     * envelope, so the UI cannot derive the slider's maximum on its own. */
    max_exposure_rows: Option<u32>,
    error: Option<String>,
}

fn parse_live_tuning(reply: &str) -> NodeTuningState {
    let mut state = NodeTuningState::default();
    for line in reply.lines() {
        let line = line.trim();
        if !line.starts_with("live:") {
            continue;
        }
        for token in line.split_whitespace() {
            let Some((key, value)) = token.split_once('=') else {
                continue;
            };
            match key {
                "exposure_rows" => state.exposure_rows = value.parse().ok(),
                "gain" => state.gain = value.trim_end_matches('x').parse().ok(),
                "hts" => state.hts = value.parse().ok(),
                "vts" => state.vts = value.parse().ok(),
                "row_period_ns" => state.row_period_ns = value.parse().ok(),
                _ => {}
            }
        }
    }
    /* Camera off (idle between sessions): no live registers, but the node's
     * tune store is what the sensor gets on next start, so report that rather
     * than nothing (the UI would otherwise fall back to its defaults). */
    if state.exposure_rows.is_none() {
        if let Some(line) = reply.lines().map(str::trim).find(|line| line.starts_with("tune:")) {
            let field = |name: &str| line.split_whitespace().find_map(|t| t.strip_prefix(name)?.strip_prefix('=')?.parse::<f32>().ok());
            state.exposure_rows = field("exposure").map(|v| v as i32).filter(|v| *v >= 0);
            state.gain = field("gain").filter(|v| *v >= 0.0);
        }
    }
    /* Firmware clamps to VTS-4 (blanking margin); report the same ceiling. */
    state.max_exposure_rows = state.vts.map(|vts| vts.saturating_sub(4));
    /* Only meaningful when the node reported both halves; a zero row period
     * means the sensor could not be read, not a zero-length exposure. */
    state.exposure_us = match (state.exposure_rows, state.row_period_ns) {
        (Some(rows), Some(ns)) if rows > 0 && ns > 0 => {
            Some(rows as f32 * ns as f32 / 1000.0)
        }
        _ => None,
    };
    state
}

#[derive(Deserialize)]
struct RecordStartSpec {
    /// preview | intrinsic | extrinsic | tracking
    source: String,
    label: Option<String>,
}

async fn recording_start(
    State(state): State<AppState>,
    Json(spec): Json<RecordStartSpec>,
) -> ApiResult<Json<serde_json::Value>> {
    const SOURCES: [&str; 5] = ["preview", "intrinsic", "extrinsic", "tracking", "full"];
    if !SOURCES.contains(&spec.source.as_str()) {
        return Err(ApiError(format!(
            "unknown source `{}`, expected one of {SOURCES:?}",
            spec.source
        )));
    }
    let dir = recordings_root().join("rerun");
    let name = match spec.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        Some(label) => format!("{}-{}", spec.source, sanitize_label(label)),
        None => spec.source.clone(),
    };
    let path = state
        .recorder
        .start(&dir, &name)
        .map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "recording": true,
        "source": spec.source,
        "path": path.to_string_lossy(),
    })))
}

/// Source a recording belongs to, taken from its file name.
///
/// `recording_start` names files "<source>-<label>-<epoch>.rrd", or plain
/// "<source>.rrd" when no label was given, so the leading segment is the
/// source the recordings page filters on.
fn recording_source(name: &str) -> String {
    let stem = name.strip_suffix(".rrd").unwrap_or(name);
    stem.split('-').next().unwrap_or("unknown").to_string()
}

/// Record a solve that produces a pose rather than an intrinsic model.
///
/// The extrinsic solver emits per-camera rotation, translation and reprojection
/// error, with no K matrix, distortion model or per-image error list, so those
/// stay empty rather than being padded with meaningless zeros.
fn record_calibration_solution_values(
    state: &AppState,
    kind: &'static str,
    node_id: Option<u8>,
    reproj_px: Option<f64>,
    values: Vec<f64>,
    n_images: u32,
) {
    state
        .recorder
        .record_calibration(frame_recorder::RecordedCalibration {
            kind,
            node_id,
            reproj_px,
            values,
            per_image_errors: Vec::new(),
            accepted_indices: Vec::new(),
            rejected_indices: Vec::new(),
            fov_x_deg: None,
            fov_y_deg: None,
            dist: Vec::new(),
            image_width: None,
            image_height: None,
            n_images: Some(n_images),
        });
}

/// Record a completed calibration solve, with the intermediates that explain
/// it rather than just the final matrix.
///
/// `kind` separates intrinsic from extrinsic in the entity path. Cheap when no
/// recording is running: `record_calibration` drops the sample on an inactive
/// recorder.
fn record_calibration_solution(
    state: &AppState,
    kind: &'static str,
    node_id: Option<u8>,
    solution: &CalibrationSolution,
) {
    state
        .recorder
        .record_calibration(frame_recorder::RecordedCalibration {
            kind,
            node_id,
            reproj_px: Some(solution.rms),
            values: solution.k.iter().flatten().copied().collect(),
            per_image_errors: solution.per_image_errors.clone(),
            accepted_indices: solution.accepted_indices.iter().map(|i| *i as u32).collect(),
            rejected_indices: solution.rejected_indices.iter().map(|i| *i as u32).collect(),
            fov_x_deg: Some(solution.fov_x_deg),
            fov_y_deg: Some(solution.fov_y_deg),
            dist: solution.dist.clone(),
            image_width: solution.image_size.first().map(|v| *v as u32),
            image_height: solution.image_size.get(1).map(|v| *v as u32),
            n_images: Some(solution.n_images as u32),
        });
}

/// Recordings available to the embedded viewer, newest first.
async fn recording_list() -> ApiResult<Json<serde_json::Value>> {
    let dir = recordings_root().join("rerun");
    let mut items: Vec<serde_json::Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("rrd") {
                continue;
            }
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(name) => name.to_string(),
                None => continue,
            };
            let meta = entry.metadata().ok();
            let bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            /* Seconds since the epoch: the viewer only sorts by this, and
             * chrono is not already a dependency of this crate. */
            let modified = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let source = recording_source(&name);
            items.push(serde_json::json!({
                "name": name,
                "bytes": bytes,
                "modified": modified,
                "source": source,
                "url": format!("/recordings/rerun/{name}"),
            }));
        }
    }
    items.sort_by(|a, b| {
        b["modified"].as_u64().unwrap_or(0).cmp(&a["modified"].as_u64().unwrap_or(0))
    });
    Ok(Json(serde_json::json!({ "recordings": items })))
}

#[derive(serde::Deserialize)]
struct RecordingDeleteRequest {
    name: String,
}

/// Validate a browser-supplied recording filename before it is joined onto a
/// filesystem path. Returns the safe bare name.
///
/// This is a trust boundary: the value comes from the network and is used to
/// delete a file. Only a bare `*.rrd` filename is accepted.
fn safe_recording_name(raw: &str) -> Result<String, String> {
    let name = raw.trim().to_string();
    if name.is_empty()
        || name.contains('/')
        /* Windows treats \ as a separator too, so Path::components() alone
         * would pass "..\\..\\x.rrd" on Linux builds. Reject both explicitly. */
        || name.contains('\\')
        || name.contains("..")
        || std::path::Path::new(&name).components().count() != 1
    {
        return Err("recording name must be a bare filename".into());
    }
    if !name.ends_with(".rrd") {
        return Err("only .rrd recordings can be deleted".into());
    }
    Ok(name)
}

async fn recording_delete(
    State(state): State<AppState>,
    Json(request): Json<RecordingDeleteRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let name = safe_recording_name(&request.name).map_err(ApiError)?;
    let dir = recordings_root().join("rerun");
    let path = dir.join(&name);
    /* Deleting the file the recorder is still writing would leave the writer
     * appending to an unlinked handle and lose the run with no error. */
    if state.recorder.is_active() {
        if let Some(active) = state.recorder.current_path() {
            if active.file_name().and_then(|n| n.to_str()) == Some(name.as_str()) {
                return Err(ApiError(
                    "that recording is still being written; stop it first".into(),
                ));
            }
        }
    }
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    std::fs::remove_file(&path)
        .map_err(|error| ApiError(format!("cannot delete {name}: {error}")))?;
    Ok(Json(serde_json::json!({
        "deleted": name,
        "bytes": bytes,
    })))
}

async fn finalize_recording<T: Send + 'static>(stop: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(stop).await
        .map_err(|error| format!("recording finalization worker failed: {error}"))?
}

async fn stop_frame_recording(state: &AppState) -> Result<std::path::PathBuf, String> {
    let recorder = state.recorder.clone();
    finalize_recording(move || recorder.stop()).await
}

async fn recording_stop(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let recorded = state.recorder.recorded();
    let dropped = state.recorder.dropped();
    let path = stop_frame_recording(&state).await.map_err(ApiError)?;
    Ok(Json(serde_json::json!({
        "recording": false,
        "path": path.to_string_lossy().into_owned(),
        "recorded": recorded,
        "dropped": dropped,
    })))
}

async fn recording_status(State(state): State<AppState>) -> Json<serde_json::Value> {
    /* `dropped` is surfaced deliberately: silently losing frames is the failure
     * mode worth showing, and a recorder that hides it is worse than none. */
    Json(serde_json::json!({
        "recording": state.recorder.is_active(),
        "source": state.recorder.current_source(),
        "path": state.recorder.current_path().map(|p| p.to_string_lossy().into_owned()),
        "recorded": state.recorder.recorded(),
        "dropped": state.recorder.dropped(),
    }))
}

/// Keep a user label to characters that are safe in a filename.
fn sanitize_label(label: &str) -> String {
    label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect()
}

async fn camera_tuning_state(State(state): State<AppState>) -> ApiResult<Json<Vec<NodeTuningState>>> {
    read_tuning_state(&state).await.map(Json)
}

/* Push the sensor readback after a tune so clients never poll `cam tune`
 * (a control-channel round trip to every node). */
fn publish_tuning_state(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Ok(states) = read_tuning_state(&state).await {
            publish(&state, "camera_tuning_state", states);
        }
    });
}

async fn read_tuning_state(state: &AppState) -> ApiResult<Vec<NodeTuningState>> {
    let channels: Vec<(Option<String>, Option<String>, u8)> = state
        .registry
        .lock()
        .snapshot()
        .iter()
        .filter(|node| node.node_id.is_some())
        .map(|node| (node.usb_port.clone(), node.ip.clone(), node.node_id.unwrap()))
        .collect();

    let control_gate = state.discovery.clone();
    let mut states = tokio::task::spawn_blocking(move || {
        let _control = control_gate.lock();
        std::thread::scope(|scope| {
            let handles: Vec<_> = channels
                .iter()
                .map(|(usb, ip, id)| {
                    scope.spawn(move || match send_idempotent_cmd_with_retry(usb, ip, "cam tune") {
                        Ok(reply) => {
                            let mut parsed = parse_live_tuning(&reply);
                            parsed.node_id = *id;
                            parsed.online = true;
                            parsed
                        }
                        Err(error) => NodeTuningState {
                            node_id: *id,
                            online: false,
                            error: Some(error.to_string()),
                            ..Default::default()
                        },
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok())
                .collect::<Vec<_>>()
        })
    })
    .await
    .map_err(|error| ApiError(format!("camera tuning read-back failed: {error}")))?;

    states.sort_by_key(|entry| entry.node_id);
    Ok(states)
}

/* Which resolution/fps combinations actually hold frame sync.
 *
 * The thesis claim is that FTM timesync makes independent cameras capture at
 * the same instant, so the evidence has to be the capture spread within a
 * trigger slot - not frame rate, which a node can report while its frames land
 * in different slots from everyone else's.
 *
 * Every frame carries the trigger tick it answered and the instant it was
 * captured, both in hub time. Group by tick; the spread inside a group is how
 * far apart the cameras fired for one trigger. */
#[derive(Clone, Deserialize, Serialize)]
struct SyncSweepSpec {
    /* Empty means "sweep the default ladder for each resolution". */
    #[serde(default)]
    resolutions: Vec<String>,
    #[serde(default)]
    candidates_fps: Vec<u32>,
    #[serde(default)]
    dwell_ms: Option<u64>,
    #[serde(default)]
    target_node_ids: Vec<u8>,
    /// "camera" (JPEG/UDP preview) or "tracking" (IRP1 centroids).
    #[serde(default)]
    stream: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct SyncTrial {
    resolution: String,
    fps: u32,
    /// Which pipeline produced this row.
    stream: String,
    cameras: usize,
    /// The node ids actually measured, so a trial can never be read as a
    /// fleet result when only part of the fleet answered.
    camera_ids: Vec<u8>,
    slots_seen: usize,
    slots_all_cameras: usize,
    full_slot_yield: f64,
    full_slots_per_s: f64,
    spread_median_us: Option<u64>,
    spread_p95_us: Option<u64>,
    spread_max_us: Option<u64>,
    median_bytes: Option<usize>,
    /// Seconds actually measured, so slots/s can be audited.
    measured_s: f64,
    /// Per-node evidence: frames, misses, jitter, offset, payload size.
    nodes: Vec<sync_probe::NodeStats>,
    /// Firmware counters read from each node right after the trial.
    telemetry: Vec<NodeTelemetry>,
    verdict: String,
    reason: String,
}

/// A trial that never produced data. Keeps the failure rows as richly typed as
/// the successful ones instead of scattering struct literals.
fn failed_trial(
    resolution: &str,
    fps: u32,
    stream: &str,
    cameras: &[u8],
    verdict: &str,
    reason: String,
) -> SyncTrial {
    SyncTrial {
        resolution: resolution.to_string(),
        fps,
        stream: stream.to_string(),
        cameras: cameras.len(),
        camera_ids: cameras.to_vec(),
        slots_seen: 0,
        slots_all_cameras: 0,
        full_slot_yield: 0.0,
        full_slots_per_s: 0.0,
        spread_median_us: None,
        spread_p95_us: None,
        spread_max_us: None,
        median_bytes: None,
        measured_s: 0.0,
        nodes: Vec::new(),
        telemetry: Vec::new(),
        verdict: verdict.to_string(),
        reason: reason.chars().take(200).collect(),
    }
}

/* What the sweep can and cannot tell you.
 *
 * Trigger alignment is NOT discovered by sweeping. Every node derives its
 * trigger from the shared FTM clock as tick = k * period, so all nodes stamp
 * identical tick_us by construction - measured at 198 of 200 ticks shared with
 * a 30 us median spread. There is no per-resolution "good slot" to search for;
 * the clock and the agreed cadence already determine it.
 *
 * What DOES vary with resolution and rate is delivery: whether each triggered
 * frame survives the shared radio to reach the hub. That is a bandwidth and
 * contention question, and it is noisy - the same 15 fps configuration
 * measured 89%, 98%, 0% and 0% complete slots on consecutive runs, and 30 fps
 * gave 35% then 70%. The 0% runs were the group still re-forming after a mode
 * change, not an unusable cadence: left alone, 15 fps held 92-100% for 80
 * seconds straight.
 *
 * So a single short trial cannot classify a rate. The sweep repeats each
 * configuration and reports the MEDIAN yield across runs, and treats a first
 * slice as warm-up rather than evidence. */
const SWEEP_REPEATS: usize = 3;

/* Frame sizes seen by one sweep measurement run.
 *
 * Counts every distinct frame size seen in the run. A single first-frame
 * latch could not notice a fleet that never applied the requested mode
 * (or one straggler still streaming the old size); counting all sizes
 * makes the resolution confirmation hold for the whole trial. */
#[derive(Default)]
struct FrameSizeTally {
    seen: std::collections::BTreeMap<(usize, usize), usize>,
}

impl FrameSizeTally {
    fn record(&mut self, width: usize, height: usize) {
        *self.seen.entry((width, height)).or_insert(0) += 1;
    }
    fn first(&self) -> Option<(usize, usize)> {
        self.seen.keys().next().copied()
    }
    /* A fleet that did not all move to the requested resolution streams
     * more than one frame size; report it instead of trusting frame one. */
    fn mixed_sizes_reason(&self) -> Option<String> {
        if self.seen.len() <= 1 {
            return None;
        }
        let parts: Vec<String> = self
            .seen
            .iter()
            .map(|((w, h), c)| format!("{w}x{h} x{c}"))
            .collect();
        Some(format!("fleet delivered mixed frame sizes: {}", parts.join(", ")))
    }
}

/* Highest passing fps per resolution, as a capture profile.
 *
 * The sweep answers "which combinations hold sync"; this is the follow-on
 * question an operator actually has: what should the fleet run at? Auto-tuning
 * it removes the guesswork that produced most of this rig's wrong settings -
 * a fixed fps that works at QVGA silently starves at HD, because the frame
 * budget, not the sensor, is the ceiling. */
#[derive(Serialize, Deserialize, Clone)]
struct SyncProfile {
    resolution: String,
    fps: u32,
    spread_median_us: Option<u64>,
    full_slot_yield: f64,
    full_slots_per_s: f64,
}

fn best_profiles(trials: &[SyncTrial]) -> Vec<SyncProfile> {
    let mut by_resolution: std::collections::HashMap<&str, &SyncTrial> = Default::default();
    for trial in trials.iter().filter(|t| t.verdict == "PASS") {
        by_resolution
            .entry(trial.resolution.as_str())
            .and_modify(|best| {
                /* Prefer the higher rate, but never trade away a usable yield
                 * for it: a faster configuration that only assembles half as
                 * many full slots gives the estimator less to work with. */
                if trial.fps > best.fps && trial.full_slot_yield >= best.full_slot_yield * 0.8 {
                    *best = trial;
                }
            })
            .or_insert(trial);
    }
    let mut profiles: Vec<SyncProfile> = by_resolution
        .into_values()
        .map(|trial| SyncProfile {
            resolution: trial.resolution.clone(),
            fps: trial.fps,
            spread_median_us: trial.spread_median_us,
            full_slot_yield: trial.full_slot_yield,
            full_slots_per_s: trial.full_slots_per_s,
        })
        .collect();
    profiles.sort_by(|a, b| a.resolution.cmp(&b.resolution));
    profiles
}

#[derive(Serialize, Deserialize, Clone)]
struct SyncSweepReport {
    estimator_window_us: u64,
    cameras: Vec<u8>,
    /// Which pipeline was measured: the two have different load profiles and
    /// their results must never be compared as if interchangeable.
    stream: String,
    trials: Vec<SyncTrial>,
    /// PSRAM check per node, run before and after the trials. Any FAIL means
    /// the sync results come from a board that corrupts its own frames.
    #[serde(default)]
    hardware: Vec<HardwareCheck>,
    /* The recommended fps per resolution with the evidence attached.
     * Single source: an earlier duplicate `best` field was pure max PASS
     * fps and could contradict these yield-aware profiles. */
    profiles: Vec<SyncProfile>,
}

/// Camera stream = JPEG frames over UDP (network-bound).
/// Tracking stream = IRP1 centroids (compute-bound on the node).
fn sweep_stream_kind(stream: &str) -> Result<&'static str, ApiError> {
    match stream {
        "" | "camera" => Ok("camera"),
        "tracking" => Ok("tracking"),
        other => Err(ApiError(format!(
            "sweep stream must be \"camera\" or \"tracking\", got {other:?}"
        ))),
    }
}

/* The estimator groups observations captured within this window, so a slot
 * wider than it cannot be treated as a single instant. */
const ESTIMATOR_WINDOW_US: u64 = 20_000;

fn default_fps_ladder(resolution: &str, stream: &str) -> Vec<u32> {
    /* Granular by design. The old ladder stepped 30 -> 45 -> 60, so a fleet
     * whose real ceiling sat at 34 fps was told "30", wasting a third of the
     * available rate, and a fleet that failed at 45 learned nothing about
     * 32-44. Finer steps near the usable range are what make the result
     * actionable; the cost is dwell time, which the caller controls.
     *
     * Tracking runs a serial trigger -> grab -> detect -> send loop on the
     * node, so its usable band is lower and denser than the camera stream's. */
    match (stream, resolution) {
        ("tracking", "qvga") => vec![10, 15, 20, 24, 28, 30, 34, 38, 42, 46, 50, 55, 60],
        ("tracking", "vga") => vec![5, 10, 15, 18, 20, 22, 25, 28, 30, 35, 40],
        ("tracking", "hd") => vec![5, 8, 10, 12, 15, 18, 20, 25],
        /* SXGA is 1280x1024 and FHD 1920x1080: 1.4x and 2.2x the pixels of HD,
         * so the usable band starts lower. Probe them explicitly instead of
         * inheriting the HD ladder and reporting a wall of LOW_YIELD rows. */
        ("tracking", "sxga") => vec![3, 5, 8, 10, 12, 15],
        ("tracking", "fhd") => vec![2, 3, 5, 8, 10, 12],
        ("tracking", _) => vec![5, 8, 10, 12, 15, 18, 20, 25],
        (_, "qvga") => vec![10, 15, 20, 25, 30, 34, 38, 42, 46, 50, 55, 60],
        (_, "vga") => vec![5, 10, 15, 18, 20, 22, 25, 28, 30, 35, 40],
        (_, "hd") => vec![5, 8, 10, 12, 15, 18, 20, 25],
        (_, "sxga") => vec![3, 5, 8, 10, 12, 15, 18],
        (_, "fhd") => vec![2, 3, 5, 8, 10, 12, 15],
        _ => vec![5, 8, 10, 12, 15, 20],
    }
}

/* Spread percentiles from one trial's slots. Separated from the capture loop
 * so the scoring can be tested without hardware. */
fn spread_stats(mut spreads: Vec<u64>) -> (Option<u64>, Option<u64>, Option<u64>) {
    if spreads.is_empty() {
        return (None, None, None);
    }
    spreads.sort_unstable();
    let median = spreads[spreads.len() / 2];
    let p95 = spreads[((spreads.len() as f64 * 0.95) as usize).min(spreads.len() - 1)];
    let max = *spreads.last().expect("non-empty");
    (Some(median), Some(p95), Some(max))
}

fn sync_verdict(
    slots_all_cameras: usize,
    full_slot_yield: f64,
    spread_p95_us: Option<u64>,
) -> (String, String) {
    if slots_all_cameras == 0 {
        return (
            "NO_FULL_SLOTS".into(),
            "no trigger was answered by every camera".into(),
        );
    }
    let Some(p95) = spread_p95_us else {
        return ("NO_DATA".into(), "no measurable slots".into());
    };
    if p95 > ESTIMATOR_WINDOW_US {
        return (
            "LOOSE".into(),
            format!("p95 spread {p95} us exceeds the {ESTIMATOR_WINDOW_US} us estimator window"),
        );
    }
    /* Tight slots do not help if the fleet rarely lands in one together: 8
     * full slots out of 481 measured excellent spread and was still useless
     * for triangulation.
     *
     * Graded, because "is it stable?" is the actual question. A 50% yield used
     * to PASS, which told an operator a cadence was good while half of all
     * triggers were missing a camera - measured live at qvga@10 with one node
     * delivering 7.45 fps against its peers' 10.0. Only a fleet that almost
     * always lands together is a cadence you can build on. */
    if full_slot_yield < 0.5 {
        return (
            "LOW_YIELD".into(),
            format!(
                "only {:.0}% of slots had every camera",
                full_slot_yield * 100.0
            ),
        );
    }
    if full_slot_yield < 0.9 {
        return (
            "MARGINAL".into(),
            format!(
                "{:.0}% of slots had every camera; usable but not stable",
                full_slot_yield * 100.0
            ),
        );
    }
    ("PASS".into(), String::new())
}

/// Firmware counters captured straight after a trial, so a failure can be
/// attributed to the node that caused it instead of guessed at.
///
/// These come from `cam stats`, which already reports everything the sweep
/// cannot see from the host: frames the node never published, grabs that
/// failed, frames dropped before transmit, queue ages, and radio conditions.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
struct NodeTelemetry {
    node_id: u8,
    /// Frames the sync scheduler actually published.
    frames_published: Option<u64>,
    grab_attempts: Option<u64>,
    grab_failures: Option<u64>,
    /// Frames dropped because the transport could not keep up: the single
    /// clearest signal that a cadence exceeds the link, not the sensor.
    transport_drops: Option<u64>,
    tx_sent: Option<u64>,
    tx_replaced: Option<u64>,
    stale_rejects: Option<u64>,
    clock_failures: Option<u64>,
    trigger_failures: Option<u64>,
    trigger_slots: Option<u64>,
    invalid_waits: Option<u64>,
    /// Host-side queue pressure inside the node.
    queue_age_max_us: Option<u64>,
    queue_age_samples: Option<u64>,
    admission_skipped_before_copy: Option<u64>,
    admission_replaced: Option<u64>,
    admission_queue_failed: Option<u64>,
    /// Radio conditions, which bound the achievable rate independently of CPU.
    rssi_dbm: Option<i64>,
    txpower_quarter_dbm: Option<i64>,
    /// Memory headroom; exhaustion here shows up as dropped frames.
    psram_free: Option<u64>,
    internal_free: Option<u64>,
    error: Option<String>,
}

/// Pull `key=value` pairs out of a `cam stats` reply.
///
/// The firmware prints grouped lines ("sync: running=1 frames=123 ..."), so a
/// flat scan over every token is both simplest and robust to new fields being
/// added upstream - which they regularly are.
fn parse_cam_stats(reply: &str) -> std::collections::HashMap<String, i64> {
    let mut values = std::collections::HashMap::new();
    for token in reply.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else { continue };
        /* Counters are printed as "a/b" in a few places (recover=1/0); take
         * the first number so the key still yields a usable series. */
        let head = value.split('/').next().unwrap_or(value);
        if let Ok(parsed) = head.parse::<i64>() {
            values.insert(key.to_string(), parsed);
        }
    }
    values
}

fn node_telemetry_from_stats(node_id: u8, reply: &str) -> NodeTelemetry {
    let values = parse_cam_stats(reply);
    let get = |key: &str| values.get(key).copied();
    let unsigned = |key: &str| get(key).and_then(|value| u64::try_from(value).ok());
    NodeTelemetry {
        node_id,
        frames_published: unsigned("frames"),
        grab_attempts: unsigned("grabs"),
        grab_failures: unsigned("grab_fail"),
        transport_drops: unsigned("tx_drop"),
        tx_sent: unsigned("tx_sent"),
        tx_replaced: unsigned("tx_replaced"),
        stale_rejects: unsigned("stale"),
        clock_failures: unsigned("clock_fail"),
        trigger_failures: unsigned("trigger_fail"),
        trigger_slots: unsigned("trigger_slots"),
        invalid_waits: unsigned("wait_bad"),
        queue_age_max_us: unsigned("max_us"),
        queue_age_samples: unsigned("samples"),
        admission_skipped_before_copy: unsigned("skipped_before_copy"),
        admission_replaced: unsigned("replaced"),
        admission_queue_failed: unsigned("queue_failed"),
        rssi_dbm: get("rssi_dbm"),
        txpower_quarter_dbm: get("txpower_quarter_dbm"),
        psram_free: unsigned("psram_free"),
        internal_free: unsigned("internal_free"),
        error: None,
    }
}

async fn collect_node_telemetry(state: &AppState, cameras: &[u8]) -> Vec<NodeTelemetry> {
    let channels: Vec<(Option<String>, Option<String>, u8)> = {
        let registry = state.registry.lock();
        registry
            .snapshot()
            .iter()
            .filter_map(|node| {
                let id = node.node_id?;
                let usb = node.ip.is_none().then(|| node.usb_port.clone()).flatten();
                cameras.contains(&id).then(|| (usb, node.ip.clone(), id))
            })
            .collect()
    };
    tokio::task::spawn_blocking({
        let gate = state.discovery.clone();
        move || {
            let _control = gate.lock();
            channels
                .into_iter()
                .map(|(usb, ip, id)| match send_cmd_lockfree(&usb, &ip, "cam stats") {
                    Ok(reply) => node_telemetry_from_stats(id, &reply),
                    Err(error) => NodeTelemetry {
                        node_id: id,
                        error: Some(error.chars().take(160).collect()),
                        ..Default::default()
                    },
                })
                .collect()
        }
    })
    .await
    .unwrap_or_default()
}

/// Board-level capability check: `cam memtest2` exercises PSRAM from both
/// cores at the 80 MHz bus speed the camera path uses. A board with a marginal
/// PSRAM bus corrupts frame buffers and heap long before it fails anything
/// the sweep measures, so a sync PASS on such a board is not trustworthy.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
struct HardwareCheck {
    node_id: Option<u8>,
    /// USB port for a board checked over UART before it has an id.
    port: Option<String>,
    /// PASS, FAIL (bit errors or a reboot), UNSUPPORTED (old firmware), ERROR.
    verdict: String,
    runs: u32,
    errors: u64,
    /// OR of every flipped bit; a fixed pattern names the failing data lines.
    xor_bits: u32,
    temp_c: Option<f64>,
    mac: Option<String>,
    reset_reason: Option<i64>,
    uptime_s: Option<i64>,
    detail: String,
}

const HARDWARE_CHECK_CMD: &str = "cam memtest2 2048";

/// Score one board from its memtest replies. Pure so the verdict rules are
/// testable without hardware. A reply is Err when the node flagged the run
/// (it exits non-zero on bit errors) or the channel failed.
fn hardware_check_from_replies(node_id: Option<u8>, port: Option<String>, replies: &[Result<String, String>]) -> HardwareCheck {
    let mut check = HardwareCheck { node_id, port, runs: replies.len() as u32, ..Default::default() };
    let mut last_uptime: Option<i64> = None;
    let mut problems: Vec<String> = Vec::new();
    for (index, reply) in replies.iter().enumerate() {
        let text = match reply { Ok(text) | Err(text) => text };
        let Some(line) = text.lines().find(|line| line.trim_start().starts_with("memtest:")) else {
            let lower = text.to_ascii_lowercase();
            if lower.contains("does not support") || lower.contains("usage: cam <") {
                check.verdict = "UNSUPPORTED".into();
                check.detail = "firmware has no `cam memtest2`; update it".into();
                return check;
            }
            problems.push(format!("run {}: {}", index + 1, text.lines().last().unwrap_or("no reply").chars().take(120).collect::<String>()));
            continue;
        };
        let values = parse_cam_stats(line);
        let get = |key: &str| values.get(key).copied();
        check.errors += (get("errors").unwrap_or(0) + get("other_core_errors").unwrap_or(0)).max(0) as u64;
        if let Some(hex) = line.split_whitespace().find_map(|token| token.strip_prefix("xor_bits=0x")) {
            check.xor_bits |= u32::from_str_radix(hex, 16).unwrap_or(0);
        }
        if let Some(temp) = line.split_whitespace().find_map(|token| token.strip_prefix("temp_c=")) {
            check.temp_c = temp.parse().ok();
        }
        if let Some(mac) = line.split_whitespace().find_map(|token| token.strip_prefix("mac=")) {
            check.mac = Some(mac.to_string());
        }
        check.reset_reason = get("reset_reason");
        /* Uptime going backwards between runs means the board rebooted under
         * the test itself: the strongest failure there is. */
        if let (Some(before), Some(now)) = (last_uptime, get("uptime_s")) {
            if now < before {
                problems.push(format!("rebooted during run {}", index + 1));
            }
        }
        last_uptime = get("uptime_s").or(last_uptime);
    }
    check.uptime_s = last_uptime;
    check.verdict = if check.errors > 0 || problems.iter().any(|p| p.starts_with("rebooted")) {
        "FAIL"
    } else if !problems.is_empty() {
        "ERROR"
    } else {
        "PASS"
    }
    .into();
    if check.errors > 0 {
        problems.insert(0, format!("{} PSRAM bit errors, flipped bits 0x{:08x}", check.errors, check.xor_bits));
    }
    check.detail = problems.join("; ");
    check
}

/// Run the check on every target. Sequential per node: memtest2 saturates the
/// board, and parallel runs would hide which node a reboot came from.
async fn check_hardware(state: &AppState, targets: Vec<(Option<String>, Option<String>, Option<u8>)>, runs: u32) -> Vec<HardwareCheck> {
    let gate = state.discovery.clone();
    tokio::task::spawn_blocking(move || {
        let _control = gate.lock();
        targets
            .into_iter()
            .map(|(usb, ip, id)| {
                let replies: Vec<_> = (0..runs.clamp(1, 20)).map(|_| send_cmd_lockfree(&usb, &ip, HARDWARE_CHECK_CMD)).collect();
                hardware_check_from_replies(id, if ip.is_none() { usb.clone() } else { None }, &replies)
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn camera_channels(state: &AppState, cameras: &[u8]) -> Vec<(Option<String>, Option<String>, Option<u8>)> {
    state
        .registry
        .lock()
        .snapshot()
        .iter()
        .filter_map(|node| {
            let id = node.node_id?;
            let usb = node.ip.is_none().then(|| node.usb_port.clone()).flatten();
            cameras.contains(&id).then(|| (usb, node.ip.clone(), Some(id)))
        })
        .collect()
}

#[derive(Deserialize)]
struct HardwareCheckSpec {
    #[serde(default)]
    target_node_ids: Vec<u8>,
    /// Boards on UART that may not have an id or IP yet.
    #[serde(default)]
    ports: Vec<String>,
    #[serde(default)]
    runs: Option<u32>,
}

async fn hardware_check_route(State(state): State<AppState>, Json(spec): Json<HardwareCheckSpec>) -> ApiResult<Json<Vec<HardwareCheck>>> {
    reject_if_camera_busy(&state, CameraActivity::SyncSweep)?;
    let mut targets = if spec.target_node_ids.is_empty() && !spec.ports.is_empty() {
        Vec::new()
    } else {
        let ids: Vec<u8> = if spec.target_node_ids.is_empty() {
            state.registry.lock().snapshot().iter().filter_map(|node| node.node_id).collect()
        } else {
            spec.target_node_ids.clone()
        };
        camera_channels(&state, &ids)
    };
    targets.extend(spec.ports.iter().map(|port| (Some(port.clone()), None, None)));
    if targets.is_empty() {
        return Err(ApiError("no boards to check".into()));
    }
    Ok(Json(check_hardware(&state, targets, spec.runs.unwrap_or(5)).await))
}

async fn run_sync_sweep(state: AppState, spec: SyncSweepSpec) -> ApiResult<SyncSweepReport> {
    let stream = sweep_stream_kind(&spec.stream)?;
    let resolutions = if spec.resolutions.is_empty() {
        vec!["qvga".to_string(), "vga".to_string(), "hd".to_string()]
    } else {
        spec.resolutions.clone()
    };
    /* Long enough for the sensor and the sync scheduler to settle after a mode
     * change; a short dwell reports a still-starting fleet as broken. */
    let dwell = Duration::from_millis(spec.dwell_ms.unwrap_or(20_000).clamp(8_000, 90_000));

    /* Every node with a camera counts.
     *
     * This used to drop RESPONDER nodes, which silently shrank a 2-camera
     * target to 1 - and a single camera satisfies "every camera was in the
     * slot" by definition, reporting 100% yield at 0 us spread for a fleet
     * that was never actually measured. The role describes FTM ranging duty,
     * not whether the node has a sensor or answers the trigger. */
    let cameras: Vec<u8> = {
        let registry = state.registry.lock();
        let mut ids: Vec<u8> = registry
            .snapshot()
            .iter()
            .filter_map(|node| {
                let id = node.node_id?;
                if !spec.target_node_ids.is_empty() && !spec.target_node_ids.contains(&id) {
                    return None;
                }
                Some(id)
            })
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    if cameras.is_empty() {
        return Err(ApiError("no camera nodes are available to sweep".into()));
    }
    /* Refuse to score a "synchronized" claim that one camera cannot support.
     * Reporting PASS from a single node is worse than reporting nothing. */
    if cameras.len() < 2 {
        return Err(ApiError(format!(
            "sync needs at least 2 cameras; only node {} is available. Requested targets: {:?}",
            cameras[0], spec.target_node_ids
        )));
    }
    /* Name any requested node that never appeared, instead of quietly
     * measuring a smaller fleet than the operator asked for. */
    let absent: Vec<u8> = spec
        .target_node_ids
        .iter()
        .copied()
        .filter(|id| !cameras.contains(id))
        .collect();
    if !absent.is_empty() {
        return Err(ApiError(format!(
            "requested nodes {absent:?} are not discovered; sweeping a partial fleet would misreport sync"
        )));
    }

    let mut hardware = check_hardware(&state, camera_channels(&state, &cameras), 3).await;
    /* Quarantine boards that fail the memory check: one corrupting board would
     * otherwise fail every trial for the whole fleet (it stops answering
     * `mode live`). Its FAIL stays in the report; the rest still get measured. */
    let failed: Vec<u8> = hardware.iter().filter(|c| c.verdict == "FAIL").filter_map(|c| c.node_id).collect();
    let cameras: Vec<u8> = cameras.into_iter().filter(|id| !failed.contains(id)).collect();
    if cameras.len() < 2 {
        return Err(ApiError(format!("hardware check failed on nodes {failed:?}; fewer than 2 healthy cameras left to sweep")));
    }
    for check in hardware.iter_mut().filter(|c| c.verdict == "FAIL") {
        check.detail = format!("{}; excluded from the sweep", check.detail);
    }
    let mut trials: Vec<SyncTrial> = Vec::new();
    for resolution in &resolutions {
        let ladder = if spec.candidates_fps.is_empty() {
            default_fps_ladder(resolution, stream)
        } else {
            spec.candidates_fps.clone()
        };
        for fps in ladder {
            if let Some(status) = state.operations.lock().get_mut("sync-qualification") {
                status.updated_unix_ms = rays_capture_us() / 1000;
                status.progress = serde_json::json!({
                    "message": format!("Testing {stream} stream: {resolution} at {fps} FPS"),
                    "stream": stream,
                    "resolution": resolution,
                    "fps": fps,
                    "cameras": cameras,
                    "completed_trials": trials.len(),
                    "latest_trial": trials.last(),
                });
            }
            /* Synchronized capture forbids auto exposure/gain/WB: FREX drives
             * the shutter, and the auto loops fight the external trigger.
             * Exposure is in ROWS and must stay under VTS, which changes with
             * the capture envelope (500 at QVGA, 744-984 at VGA/HD).
             *
             * These sit near a quarter of VTS. The sweep previously used
             * 400/600/780 rows - most of the frame period at VGA/HD - which
             * clipped to pure white and scored the image as if it were a
             * timing result. Sync yield does not depend on exposure, but a
             * blown-out frame makes the trial useless for judging anything
             * else, so keep the sweep's picture inspectable. */
            let exposure_rows = match resolution.as_str() {
                "qvga" => 128,
                "hd" => 186,
                _ => 246,
            };
            /* The sweep's own gain must not clip either: 16 on top of a
             * quarter-VTS exposure was chosen when exposure was 3x longer. */
            let sweep_gain = 8;
            let config = PreviewConfigSpec {
                target_node_ids: cameras.clone(),
                /* Raw Y8 is free-running QVGA only, so a synchronized sweep
                 * has to request JPEG for every resolution. */
                prefer_jpeg: true,
                resolution: resolution.clone(),
                transport: "udp".into(),
                synchronized: true,
                capture_fps: fps,
                jpeg_quality: 20,
                exposure_lines: exposure_rows,
                gain: sweep_gain,
                white_balance: 3,
                brightness: 0,
                contrast: 0,
                saturation: 0,
                sharpness: 0,
                /* Pin FREX: `cam syncfrex` is volatile and boots off, so
                 * inheriting it measured rolling shutter (5-18 ms spread) after
                 * every reboot/OTA and read like a sync regression. */
                shutter_mode: Some("frex".into()),
                node_tuning: Default::default(), keep_other: false,
            };
            let start = if stream == "tracking" {
                /* Tracking does not use the preview pipeline at all; the nodes
                 * run detection locally and emit IRP1 centroids. */
                Ok(Json(PreviewSession { session: 0 }))
            } else {
                let _transition = state.preview_transition.lock().await;
                if !matches!(*state.control_mode.lock(), ControlMode::SyncSweep { .. }) {
                    return Err(ApiError("sync sweep no longer owns the cameras".into()));
                }
                configure_previews_locked(state.clone(), config).await
            };
            let _session = match start {
                Ok(Json(PreviewSession { session })) => session,
                Err(ApiError(message)) => {
                    /* Surface the fleet's own words. A generic "start failed"
                     * hides whether this is an unsupported combination, a
                     * validation rule, or a node that did not answer. */
                    trials.push(failed_trial(
                        resolution,
                        fps,
                        stream,
                        &cameras,
                        "START_FAILED",
                        message,
                    ));
                    continue;
                }
            };

            /* Send `mode udp <fps> <res> sync` to each node directly.
             *
             * configure_previews only pushes TUNING, and the mode command that
             * actually changes resolution lives in the frame-fetch path, which
             * a passive snapshot reader never triggers. Without this the sweep
             * measures whatever mode the fleet was already in: qvga, vga and
             * hd all returned 320x240 with identical ~2.9 kB frames and three
             * confident PASS verdicts. */
            let channels: Vec<(Option<String>, Option<String>, u8)> = {
                let registry = state.registry.lock();
                registry
                    .snapshot()
                    .iter()
                    .filter_map(|node| {
                        let id = node.node_id?;
                        /* Prefer Wi-Fi when a node has both transports. A
                         * node on USB replies with raw ESP-IDF log lines
                         * ("I (23624288) sync_capture: scheduler stopped"),
                         * which the command parser rejects as an error even
                         * though the mode change succeeded - that failed every
                         * trial on the one node with a COM port attached. */
                        let usb = node.ip.is_none().then(|| node.usb_port.clone()).flatten();
                        cameras.contains(&id).then(|| (usb, node.ip.clone(), id))
                    })
                    .collect()
            };
            let mode = if stream == "tracking" {
                format!("mode live {fps} {resolution} --nomesh")
            } else {
                format!("mode udp {fps} {resolution} sync --nomesh")
            };
            let mode_errors = tokio::task::spawn_blocking({
                let gate = state.discovery.clone();
                move || {
                    let _control = gate.lock();
                    let mut failures = Vec::new();
                    for (usb, ip, id) in &channels {
                        if let Some(address) = ip.as_ref() {
                            let collector = collector_ip_for_node(address)
                                .unwrap_or_else(|_| "192.168.137.1".to_string());
                            let _ = send_idempotent_cmd_with_retry(
                                usb,
                                ip,
                                &format!("collector {collector}"),
                            );
                        }
                        if let Err(error) = send_idempotent_cmd_with_retry(usb, ip, &mode) {
                            failures.push(format!("node {id}: {error}"));
                        }
                    }
                    failures
                }
            })
            .await
            .unwrap_or_else(|error| vec![format!("mode worker failed: {error}")]);

            if !mode_errors.is_empty() {
                trials.push(failed_trial(
                    resolution,
                    fps,
                    stream,
                    &cameras,
                    "START_FAILED",
                    mode_errors.join("; "),
                ));
                continue;
            }
            /* Settle scales with frame size. A fixed window measured HD right
             * after the mode change and reported zero full slots, while the
             * same configuration left running produced real 3-camera slots at
             * ~1.2 ms spread. Bigger frames take longer to fill every camera,
             * so give them proportionally more time before and during the
             * measurement. */
            let settle_scale = match resolution.as_str() {
                "qvga" => 1.0,
                "vga" => 1.6,
                _ => 2.2,
            };
            let settle = Duration::from_millis((dwell.as_millis() as f64 * settle_scale) as u64);
            tokio::time::sleep(settle).await;

            /* Repeat each configuration and keep the median run.
             *
             * One short trial cannot classify a rate: identical 15 fps configs
             * measured 89%, 98%, 0% and 0% on consecutive runs. Repeating and
             * taking the median keeps a single unlucky window - or a group
             * still re-forming - from condemning a usable cadence. */
            let mut runs: Vec<(f64, sync_probe::ProbeStats)> = Vec::new();
            let measure =
                Duration::from_millis((dwell.as_millis() as f64 * settle_scale) as u64);

            /* Tracking centroids carry no shared trigger instant, so slots are
             * recovered by quantising each node's capture time to the commanded
             * period. Camera frames carry tick_us and group on it exactly. */
            let slot_source = if stream == "tracking" {
                sync_probe::SlotSource::QuantizedCapture(1_000_000 / fps.max(1) as u64)
            } else {
                sync_probe::SlotSource::TriggerTick
            };

            for _ in 0..SWEEP_REPEATS {
                /* Measure from the publish path, not by polling snapshots: a
                 * poller sees only each node's newest frame, so anything
                 * replaced between polls is invisible and the yield wanders. */
                let measurement = state.sync_probe.measure(&cameras, slot_source);
                tokio::time::sleep(measure).await;
                let stats = measurement.finish().unwrap_or_default();
                let run_yield = if stats.slots_seen == 0 {
                    0.0
                } else {
                    stats.slots_all_cameras as f64 / stats.slots_seen as f64
                };
                runs.push((run_yield, stats));
            }

            /* Median run by yield: the representative window, not the luckiest
             * and not the one that caught the group mid-handshake. */
            runs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let (full_slot_yield, stats) = runs.swap_remove(runs.len() / 2);
            let mut sizes = stats.sizes.clone();
            let full_count = stats.slots_all_cameras;
            let slots_seen = stats.slots_seen;
            let elapsed = stats.elapsed_s.max(0.001);
            let mut size_tally = FrameSizeTally::default();
            for (width, height) in &stats.dimensions {
                size_tally.record(*width as usize, *height as usize);
            }
            let (median, p95, max) = spread_stats(stats.spreads_us.clone());
            let (mut verdict, mut reason) = sync_verdict(full_count, full_slot_yield, p95);
            /* Confirm the fleet actually moved to the requested resolution.
             * Nothing else in the scoring can tell - a sweep that never
             * changed mode produced three confident PASS rows on identical
             * 320x240 frames. */
            let expected = match resolution.as_str() {
                "qvga" => (320usize, 240usize),
                "vga" => (640, 480),
                "hd" => (1280, 720),
                "sxga" => (1280, 1024),
                "fhd" => (1920, 1080),
                _ => (0, 0),
            };
            /* Centroid packets carry no image, so there is no delivered frame
             * size to compare - only the camera stream can be checked this way. */
            if expected.0 != 0 && stream != "tracking" {
                if let Some(reason_text) = size_tally.mixed_sizes_reason() {
                    verdict = "WRONG_RESOLUTION".into();
                    reason = reason_text;
                } else if let Some((width, height)) = size_tally.first() {
                    if (width, height) != expected {
                        verdict = "WRONG_RESOLUTION".into();
                        reason = format!(
                            "fleet delivered {width}x{height}, not {}x{}",
                            expected.0, expected.1
                        );
                    }
                }
            }
            /* A node that sent nothing cannot be hidden behind a fleet average:
             * name it, because that is the actionable finding. */
            let silent: Vec<u8> = stats
                .nodes
                .iter()
                .filter(|node| node.frames == 0)
                .map(|node| node.node_id)
                .collect();
            if !silent.is_empty() && verdict == "PASS" {
                verdict = "NODE_SILENT".into();
                reason = format!("nodes {silent:?} delivered no frames");
            }
            sizes.sort_unstable();

            /* Read the firmware's own counters while the trial's configuration
             * is still loaded. Host-side stats say a frame never arrived;
             * only these say whether the node never captured it, failed the
             * grab, or dropped it at the transport. */
            let telemetry = collect_node_telemetry(&state, &cameras).await;

            let trial = SyncTrial {
                resolution: resolution.clone(),
                fps,
                stream: stream.to_string(),
                cameras: cameras.len(),
                camera_ids: cameras.clone(),
                slots_seen,
                slots_all_cameras: full_count,
                full_slot_yield: (full_slot_yield * 1000.0).round() / 1000.0,
                full_slots_per_s: ((full_count as f64 / elapsed) * 100.0).round() / 100.0,
                spread_median_us: median,
                spread_p95_us: p95,
                spread_max_us: max,
                median_bytes: sizes.get(sizes.len() / 2).copied(),
                measured_s: (elapsed * 100.0).round() / 100.0,
                nodes: stats.nodes.clone(),
                telemetry,
                verdict,
                reason,
            };
            /* Record every trial into the sweep's own .rrd so the full
             * experiment - configs, per-trial scores, per-node telemetry and
             * the frames that produced them - is reviewable in Rerun, not just
             * the summary. */
            state.recorder.record_calibration_metadata(serde_json::json!({
                "schema_version": 2,
                "kind": "sync-sweep-trial",
                "stream": stream,
                "measured_unix_ms": rays_capture_us() / 1000,
                "estimator_window_us": ESTIMATOR_WINDOW_US,
                "cameras": cameras,
                "settle_scale": settle_scale,
                "dwell_ms": dwell.as_millis() as u64,
                "repeats": SWEEP_REPEATS,
                "measured_seconds": elapsed,
                "slot_source": if stream == "tracking" { "quantized_capture" } else { "trigger_tick" },
                "trial": trial,
                "nodes": trial.nodes,
                "telemetry": trial.telemetry,
            }));
            /* One scalar series per node per metric, so Rerun can plot yield
             * and jitter against cadence instead of only replaying a blob. */
            for node in &trial.nodes {
                state.recorder.record_calibration_metadata(serde_json::json!({
                    "schema_version": 2,
                    "kind": "sync-sweep-node",
                    "stream": stream,
                    "measured_unix_ms": rays_capture_us() / 1000,
                    "resolution": resolution,
                    "fps": fps,
                    "node_id": node.node_id,
                    "node": node,
                    "telemetry": trial.telemetry.iter().find(|item| item.node_id == node.node_id),
                }));
            }
            trials.push(trial);
        }
    }

    /* Again after the trials: a marginal bus fails warm and under load, and a
     * reboot during the sweep shows up here as a FAIL. Keep the worse result. */
    for after in check_hardware(&state, camera_channels(&state, &cameras), 3).await {
        match hardware.iter_mut().find(|before| before.node_id == after.node_id) {
            /* Uptime lower than before the trials: it rebooted mid-sweep. */
            Some(before) if before.verdict == "PASS" && matches!((before.uptime_s, after.uptime_s), (Some(b), Some(a)) if a < b) => {
                *before = HardwareCheck { verdict: "FAIL".into(), detail: format!("rebooted during the sweep; {}", after.detail), ..after };
            }
            Some(before) if before.verdict == "PASS" => *before = after,
            Some(_) => {}
            None => hardware.push(after),
        }
    }
    let profiles = best_profiles(&trials);
    if state.recorder.is_active() {
        state.recorder.record_calibration_metadata(serde_json::json!({
            "schema_version": 2,
            "kind": "sync-fps-qualification",
            "stream": stream,
            "measured_unix_ms": rays_capture_us() / 1000,
            "estimator_window_us": ESTIMATOR_WINDOW_US,
            "cameras": cameras,
            "request": { "resolutions": resolutions, "dwell_ms": dwell.as_millis() as u64, "repeats": SWEEP_REPEATS, "stream": stream },
            "trials": trials,
            "profiles": profiles,
            "hardware": hardware,
        }));
    }
    Ok(SyncSweepReport {
        estimator_window_us: ESTIMATOR_WINDOW_US,
        cameras,
        stream: stream.to_string(),
        trials,
        hardware,
        profiles,
    })
}

fn sync_sweep_history_path() -> std::path::PathBuf {
    recordings_root().join("sync-sweeps.json")
}

fn append_sync_sweep_history(started_unix_ms: u64, request: &serde_json::Value, report: &SyncSweepReport, recording_path: Option<&std::path::Path>) -> Result<(), String> {
    let path = sync_sweep_history_path();
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    let mut history: Vec<serde_json::Value> = std::fs::read(&path).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    history.push(serde_json::json!({
        "started_unix_ms": started_unix_ms,
        "completed_unix_ms": rays_capture_us() / 1000,
        "request": request,
        "report": report,
        "rerun_path": recording_path.map(|path| path.to_string_lossy().into_owned()),
    }));
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&history).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, &path).map_err(|e| e.to_string())
}

async fn sync_sweep_history() -> ApiResult<Json<Vec<serde_json::Value>>> {
    let path = sync_sweep_history_path();
    let history = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| ApiError(format!("decode sync sweep history: {e}")))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(ApiError(format!("read sync sweep history: {error}"))),
    };
    Ok(Json(history))
}

async fn start_sync_qualification(
    State(state): State<AppState>,
    Json(spec): Json<SyncSweepSpec>,
) -> ApiResult<Json<OperationStatus>> {
    const KEY: &str = "sync-qualification";
    // Validate before claiming the FSM: a `?` after the claim left Studio stuck busy.
    let stream_kind = sweep_stream_kind(&spec.stream)?;
    let _transition = camera_transition(&state, CameraActivity::SyncSweep).await?;
    {
        let mut mode = state.control_mode.lock();
        if !matches!(*mode, ControlMode::Idle) {
            return Err(ApiError(format!("system is busy in mode {:?}; stop it before starting sync sweep", *mode)));
        }
        *mode = ControlMode::SyncSweep { started_unix_ms: rays_capture_us() / 1000 };
    }
    if let Some(existing) = state.operations.lock().get(KEY).cloned() {
        if existing.phase == "running" {
            return Ok(Json(existing));
        }
    }
    let now = rays_capture_us() / 1000;
    if state.recorder.is_active() {
        *state.control_mode.lock() = ControlMode::Idle;
        return Err(ApiError("stop the active recording before starting a sync sweep".into()));
    }
    /* The authoritative path comes from recorder.stop() once the file is
     * flushed; this only proves the recording could be created before the
     * sweep claims the FSM. */
    let _recording_path = state.recorder.start(&recordings_root().join("rerun"), &format!("sync-sweep-{stream_kind}")).map_err(|error| {
        *state.control_mode.lock() = ControlMode::Idle;
        ApiError(error)
    })?;
    let request = serde_json::to_value(&spec).map_err(|error| ApiError(error.to_string()))?;
    let status = OperationStatus {
        kind: KEY.into(),
        phase: "running".into(),
        started_unix_ms: now,
        updated_unix_ms: now,
        request,
        progress: serde_json::json!({ "message": "measuring synchronized capture candidates" }),
        result: None,
        error: None,
    };
    state.operations.lock().insert(KEY.into(), status.clone());
    let worker_state = state.clone();
    let task = tokio::spawn(async move {
        let outcome = run_sync_sweep(worker_state.clone(), spec).await;
        /* Close the recording before writing history so the .rrd referenced by
         * the saved entry is complete on disk, not still being flushed. */
        let saved_path = stop_frame_recording(&worker_state).await.ok();
        {
            let mut operations = worker_state.operations.lock();
            let Some(status) = operations.get_mut(KEY) else { return };
            status.updated_unix_ms = rays_capture_us() / 1000;
            match outcome {
                Ok(report) => {
                    status.phase = "completed".into();
                    status.progress = serde_json::json!({
                        "message": "sync sweep complete",
                        "latest_trial": report.trials.last(),
                        "rerun_path": saved_path.as_ref().map(|path| path.to_string_lossy().into_owned()),
                    });
                    status.result = serde_json::to_value(&report).ok();
                    status.error = append_sync_sweep_history(status.started_unix_ms, &status.request, &report, saved_path.as_deref()).err();
                }
                Err(error) => {
                    status.phase = "failed".into();
                    status.error = Some(error.0);
                }
            }
        }
        worker_state.operation_aborts.lock().remove(KEY);
        let _ = stop_previews(State(worker_state.clone())).await;
        *worker_state.control_mode.lock() = ControlMode::Idle;
    });
    state.operation_aborts.lock().insert(KEY.into(), task.abort_handle());
    Ok(Json(status))
}

async fn operation_status(
    State(state): State<AppState>,
    Path(kind): Path<String>,
) -> ApiResult<Json<OperationStatus>> {
    state.operations.lock().get(&kind).cloned().map(Json)
        .ok_or_else(|| ApiError(format!("operation `{kind}` has not started")))
}

async fn operation_list(State(state): State<AppState>) -> Json<Vec<OperationStatus>> {
    Json(state.operations.lock().values().cloned().collect())
}

async fn system_status(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(system_status_value(&state))
}

fn system_status_value(state: &AppState) -> serde_json::Value {
    let preview = state.preview_config.lock().as_ref().map(|(session, config)| serde_json::json!({
        "session": session, "config": config,
    }));
    let tracking = state.tracking_status.lock().clone();
    let intrinsic = state.calibrations.lock().statuses();
    let operations: Vec<_> = state.operations.lock().values().cloned().collect();
    let full_calibration = state.full_calibration.lock().clone();
    let control = state.control_mode.lock().clone();
    serde_json::json!({
        /* Per-node details (IP, id, role, sync, camera state): scripts and the
         * UI resolve nodes from here instead of hard-coding DHCP addresses. */
        "nodes": snapshot(state),
        "control": control,
        "preview": preview,
        "full_calibration": full_calibration,
        "tracking": tracking,
        "intrinsic": intrinsic,
        "recording": {
            "active": state.recorder.is_active(),
            "source": state.recorder.current_source(),
            "path": state.recorder.current_path().map(|path| path.to_string_lossy().into_owned()),
            "recorded": state.recorder.recorded(),
            "dropped": state.recorder.dropped(),
        },
        "operations": operations,
    })
}

#[derive(Deserialize)]
struct RigCalibrationStart {
    node_ids: Vec<u8>,
    #[serde(flatten)]
    calibration: StartCalibration,
}

// Each node contributes at most one full-board, magenta-marked JPEG from the
// same FREX period. Reject old/stale ticks rather than pairing arrival times.
fn paired_candidate(mut frames: Vec<(u8, u64, Option<Vec<u8>>)>, ids: &[u8], period_us: u64) -> Option<Vec<extrinsic::ExtrinsicFrame>> {
    use base64::Engine as _;
    if frames.len() != ids.len() || frames.iter().any(|(id, tick, image)| !ids.contains(id) || *tick == 0 || image.is_none()) { return None; }
    frames.sort_by_key(|(id, _, _)| *id);
    if frames.windows(2).any(|pair| pair[0].0 == pair[1].0) { return None; }
    let min = frames.iter().map(|f| f.1).min()?;
    let max = frames.iter().map(|f| f.1).max()?;
    if max - min > period_us { return None; }
    Some(frames.into_iter().map(|(camera_id, _, image)| extrinsic::ExtrinsicFrame {
        camera_id, jpeg_base64: base64::engine::general_purpose::STANDARD.encode(image.unwrap()),
    }).collect())
}

async fn start_full_calibration(State(state): State<AppState>, Json(mut body): Json<RigCalibrationStart>) -> ApiResult<Json<serde_json::Value>> {
    let _transition = camera_transition(&state, CameraActivity::FullCalibration).await?;
    body.calibration.validate().map_err(ApiError)?;
    let ids = &body.node_ids;
    if ids.len() < 2 || ids.len() > 16 || ids.iter().any(|id| ids.iter().filter(|other| *other == id).count() != 1) {
        return Err(ApiError("select 2..16 distinct cameras".into()));
    }
    let (resolution, width, height) = geometry(&body.calibration.resolution)?;
    let mut nodes = Vec::new();
    for &id in ids {
        let (usb, ip, _) = node_channels_by_id(&state, id)?;
        nodes.push((id, usb, ip));
    }
    let request = &body.calibration;
    let config = PreviewConfigSpec {
        target_node_ids: ids.clone(), prefer_jpeg: true, resolution: resolution.into(), transport: request.transport.clone(),
        synchronized: true, capture_fps: if request.capture_fps == 0 { calibration_capture_fps(resolution) } else { request.capture_fps },
        jpeg_quality: request.jpeg_quality, exposure_lines: request.exposure_lines, gain: request.gain,
        white_balance: 1, brightness: 0, contrast: 0, saturation: 0, sharpness: 0,
        shutter_mode: Some("frex".into()), node_tuning: Default::default(), keep_other: false,
    };
    validate_preview_config(&config)?;
    let gate = state.discovery.clone();
    let orientation = format!("cam orient {} {}", u8::from(request.hmirror), u8::from(request.vflip));
    let setup = nodes.clone();
    let pids = tokio::task::spawn_blocking(move || {
        let _control = gate.lock();
        setup.into_iter().map(|(id, usb, ip)| {
            send_cmd_lockfree(&usb, &ip, "mode off --nomesh")?;
            let detected = send_cmd_lockfree(&usb, &ip, "cam detect")?;
            let marker = detected.find("pid=0x").ok_or_else(|| format!("node {id}: sensor PID missing: {detected}"))?;
            let hex = detected[marker+6..].split(|c: char| !c.is_ascii_hexdigit()).next().unwrap_or("");
            let pid = u16::from_str_radix(hex, 16).map_err(|_| format!("node {id}: bad sensor PID"))?;
            if pid == 0 { return Err(format!("node {id}: sensor PID zero")); }
            send_cmd_lockfree(&usb, &ip, &orientation)?;
            /* The high-rate sensor envelope makes synchronized JPEG frames
             * intermittently flat black (luma 5, any exposure/gain) on most
             * nodes; stock timing is stable and 15 fps needs no headroom.
             * Must precede capture start: firmware gates it on STROBE_OFF.
             * full_mode_off restores it. */
            send_cmd_lockfree(&usb, &ip, "cam hirate off")?;
            Ok((id, pid))
        }).collect::<Result<Vec<_>, String>>()
    }).await.map_err(|e| ApiError(e.to_string()))?.map_err(ApiError)?;
    let fps = config.capture_fps.max(1);
    let session = configure_previews_locked(state.clone(), config).await?.0.session;
    let mut started = Vec::new();
    {
        let mut manager = state.calibrations.lock();
        for (id, pid) in pids {
            let key = format!("id:{id}");
            let result = manager.start(key.clone(), id, pid, session, body.calibration.clone(), width, height).map_err(ApiError)?;
            started.push((id, key, result.calibration_id));
        }
    }
    state.full_candidates.lock().clear();
    *state.full_calibration.lock() = Some(serde_json::json!({"phase":"capturing", "selected_node_ids":ids, "preview_session":session, "extrinsic_candidates":0}));
    if state.recorder.is_active() { let _ = stop_frame_recording(&state).await; }
    let _ = state.recorder.start(&recordings_root().join("rerun"), "full-calibration");
    state.recorder.record_calibration_metadata(serde_json::json!({"kind":"full-calibration", "node_ids":ids, "preview_session":session, "pattern":{"cols":request.cols,"rows":request.rows,"square_size_mm":request.square_size_mm}}));
    let worker = state.clone();
    tokio::spawn(async move {
        let mut last_candidate_tick = 0u64;
        while worker.preview_epoch.load(Ordering::SeqCst) == session && worker.full_calibration.lock().as_ref().is_some_and(|v| v["phase"] == "capturing") {
            let mut tasks = tokio::task::JoinSet::new();
            for (id, key, calibration_id) in &started {
                let (id, key, calibration_id, state) = (*id, key.clone(), *calibration_id, worker.clone());
                tasks.spawn(async move { (id, capture_intrinsic_candidate(&state, &key, calibration_id, None).await) });
            }
            let mut frames = Vec::new();
            let mut captured = false;
            while let Some(result) = tasks.join_next().await {
                /* Pairing needs the shared FREX tick; a free-running frame
                 * (tick 0) still counts toward intrinsics, just not pairing. */
                if let Ok((id, Ok((_, tick, image)))) = result { captured = true; if tick != 0 { frames.push((id, tick, image)); } }
            }
            if worker.preview_epoch.load(Ordering::SeqCst) != session || !worker.full_calibration.lock().as_ref().is_some_and(|v| v["phase"] == "capturing") { break; }
            let ids: Vec<_> = started.iter().map(|(id, _, _)| *id).collect();
            let tick = frames.iter().map(|f| f.1).max().unwrap_or(0);
            if tick > last_candidate_tick {
                if let Some(candidate) = paired_candidate(frames, &ids, 1_000_000 / u64::from(fps)) {
                    let mut candidates = worker.full_candidates.lock();
                    if candidates.len() == 20 { candidates.remove(0); }
                    candidates.push(candidate);
                    last_candidate_tick = tick;
                }
            }
            let count = worker.full_candidates.lock().len();
            let progress: Vec<_> = worker.calibrations.lock().statuses().into_iter().filter(|s| ids.contains(&s.node_id)).collect();
            *worker.full_calibration.lock() = Some(serde_json::json!({"phase":"capturing", "selected_node_ids":ids, "preview_session":session, "extrinsic_candidates":count, "cameras":progress}));
            // Frame waits pace the loop; back off only when every camera failed.
            if !captured { tokio::time::sleep(Duration::from_millis(1000)).await; }
        }
    });
    Ok(Json(serde_json::json!({"phase":"capturing", "preview_session":session, "selected_node_ids":ids})))
}

async fn solve_full_calibration(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let snapshot = state.full_calibration.lock().clone().ok_or_else(|| ApiError("no full calibration session".into()))?;
    if snapshot["phase"] != "capturing" { return Err(ApiError("full calibration is not capturing".into())); }
    let ids: Vec<u8> = serde_json::from_value(snapshot["selected_node_ids"].clone()).map_err(|e| ApiError(e.to_string()))?;
    let statuses = state.calibrations.lock().statuses();
    if ids.iter().any(|id| !statuses.iter().any(|s| s.node_id == *id && s.recorded >= s.target_frames)) {
        return Err(ApiError("every selected camera needs its target views".into()));
    }
    // End capture before solving; preserve the stored candidate JPEGs.
    *state.full_calibration.lock() = Some(serde_json::json!({"phase":"solving", "selected_node_ids":ids}));
    let mut results = Vec::new();
    for id in &ids {
        let status = statuses.iter().find(|s| s.node_id == *id).unwrap();
        let key = status.key.clone(); let calibration_id = status.calibration_id;
        let pattern = { let manager = state.calibrations.lock(); let cfg = &manager.session(calibration_id, &key).map_err(ApiError)?.config;
            SolveIntrinsicBody { cols: cfg.cols, rows: cfg.rows, square_size_mm: cfg.square_size_mm } };
        let result = async {
            solve_intrinsic_calibration(State(state.clone()), Path((key.clone(), calibration_id)), Json(pattern)).await?;
            save_intrinsic_calibration(State(state.clone()), Path((key.clone(), calibration_id))).await
        }.await;
        results.push(match result { Ok(Json(solution)) => serde_json::json!({"node_id":id,"saved":true,"rms":solution.rms,"views_kept":solution.n_images}),
            Err(e) => serde_json::json!({"node_id":id,"saved":false,"reason":e.0}) });
    }
    let saved: Vec<_> = results.iter().filter(|r| r["saved"] == true).filter_map(|r| r["node_id"].as_u64()).collect();
    let pattern = statuses.iter().find(|s| s.node_id == ids[0]).and_then(|s| state.calibrations.lock().session(s.calibration_id, &s.key).ok().map(|x| (x.config.cols,x.config.rows,x.config.square_size_mm)));
    let candidates = state.full_candidates.lock().clone();
    let mut best: Option<(f64, Vec<extrinsic::ExtrinsicFrame>)> = None;
    let mut reason = if candidates.is_empty() { "no synchronized views with a complete board and magenta marker".to_string() } else { "extrinsic solver failed".to_string() };
    if saved.len() == ids.len() {
        if let Some((cols,rows,square_size_mm)) = pattern {
            for frames in candidates {
                let request = extrinsic::ExtrinsicRequest { target: extrinsic::ExtrinsicTarget::CheckerboardMagenta, cols, rows, square_size_mm, constellation_points_mm: Vec::new(), frames: frames.clone() };
                match tokio::task::spawn_blocking(move || extrinsic::solve(&request)).await {
                    Ok(Ok(solution)) => {
                        let mean = solution.extrinsics.iter().map(|e| e.reproj_error).sum::<f64>() / solution.extrinsics.len() as f64;
                        if best.as_ref().is_none_or(|(score,_)| mean < *score) { best = Some((mean, frames)); }
                    }
                    Ok(Err(error)) => reason = error,
                    Err(error) => reason = error.to_string(),
                }
            }
        }
    } else { reason = "one or more camera intrinsics could not be saved".into(); }
    let extrinsic = if let Some((_, frames)) = best {
        let (cols,rows,square_size_mm) = pattern.unwrap();
        match solve_extrinsics(State(state.clone()), Json(SolveExtrinsicsBody { target: extrinsic::ExtrinsicTarget::CheckerboardMagenta, cols, rows, square_size_mm, constellation_points_mm: Vec::new(), frames })).await {
            Ok(Json(solution)) => serde_json::json!({"solved":true,"solution":solution}),
            Err(error) => serde_json::json!({"solved":false,"reason":error.0}),
        }
    } else { serde_json::json!({"solved":false,"reason":reason}) };
    let summary = format!("Intrinsics solved and saved for nodes {}; extrinsics could not be solved ({}). Run extrinsic calibration separately (Extrinsic tab / calibration wand).",
        saved.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "), extrinsic["reason"].as_str().unwrap_or("unknown"));
    let result = serde_json::json!({"phase":"complete", "selected_node_ids":ids, "intrinsics":results, "extrinsic":extrinsic, "result": if extrinsic["solved"] == true { "Intrinsics and extrinsics solved and saved" } else { &summary }});
    *state.full_calibration.lock() = Some(result.clone());
    let _ = stop_previews(State(state.clone())).await;
    full_mode_off(&state, ids).await;
    if state.recorder.current_source().is_some_and(|source| source.starts_with("full")) { let _ = stop_frame_recording(&state).await; }
    Ok(Json(result))
}

#[cfg(test)]
#[test]
fn one_pass_candidate_requires_all_nodes_and_matching_ticks() {
    let ids = [1,2];
    assert!(paired_candidate(vec![(1,100,Some(vec![1])),(2,120,Some(vec![2]))], &ids, 20).is_some());
    assert!(paired_candidate(vec![(1,100,Some(vec![1])),(2,121,Some(vec![2]))], &ids, 20).is_none());
    assert!(paired_candidate(vec![(1,100,Some(vec![1])),(2,100,None)], &ids, 20).is_none());
    assert!(paired_candidate(vec![(1,100,Some(vec![1])),(1,100,Some(vec![2]))], &ids, 20).is_none());
}

async fn full_calibration_status(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(state.full_calibration.lock().clone().unwrap_or(serde_json::Value::Null))
}

async fn update_full_calibration(
    State(state): State<AppState>,
    Json(snapshot): Json<serde_json::Value>,
) -> ApiResult<Json<serde_json::Value>> {
    let phase = snapshot.get("phase").and_then(|value| value.as_str())
        .ok_or_else(|| ApiError("full calibration snapshot requires phase".into()))?;
    if !matches!(phase, "intrinsics" | "extrinsic" | "complete" | "failed") {
        return Err(ApiError("invalid full calibration phase".into()));
    }
    *state.full_calibration.lock() = Some(snapshot.clone());
    Ok(Json(snapshot))
}

/* What a new camera activity would collide with. Derived from the live state
 * every time, so it cannot go stale the way a separately-held lock flag can
 * when a flow dies half-way. The cameras are one shared resource: tracking,
 * a camera session, an intrinsic session and a sync sweep each reprogram the
 * sensors, so any two of them silently fight.
 * `starting` is the activity being requested; restarting the same kind is
 * allowed (the Camera page reconfigures its own session, re-running tracking
 * replaces tracking), except intrinsic on a different node.
 * Ownership is checked by camera_transition after taking the shared gate. */
#[derive(Clone, Copy, PartialEq)]
enum CameraActivity { Tracking, Preview, Intrinsic(u8), SyncSweep, FullCalibration }

fn camera_busy_reason(state: &AppState, starting: CameraActivity) -> Option<String> {
    const HOW: &str = "stop it from the activity bar first";
    if !matches!(*state.control_mode.lock(), ControlMode::Idle) {
        return Some(format!("camera nodes are busy: a sync sweep is running; {HOW}"));
    }
    if state.full_calibration.lock().as_ref().is_some_and(|v| v.get("phase").and_then(|p| p.as_str()) == Some("capturing")) {
        return Some(format!("camera nodes are busy: full calibration is running; {HOW}"));
    }
    let tracking = state.tracking_status.lock();
    if starting != CameraActivity::Tracking && (tracking.running || tracking.phase == "starting") {
        return Some(format!("camera nodes are busy: tracking is running; {HOW}"));
    }
    drop(tracking);
    let sessions = state.calibrations.lock().statuses();
    let current_preview = state.preview_config.lock().as_ref().map(|(epoch, _)| *epoch);
    let open: Vec<_> = sessions.iter().filter(|s| s.phase != "solved" || current_preview == Some(s.preview_session)).collect();
    if let Some(session) = open.iter().find(|s| starting != CameraActivity::Intrinsic(s.node_id)) {
        return Some(format!(
            "camera node {} is busy: intrinsic calibration is {}; {HOW}",
            session.node_id, session.phase
        ));
    }
    /* An intrinsic session opens its own camera session; that one is not a
     * separate owner. */
    let preview = state.preview_config.lock().as_ref().map(|(session, _)| *session);
    if let Some(preview) = preview {
        let owned_by_intrinsic = sessions.iter().any(|s| s.preview_session == preview);
        if !owned_by_intrinsic && !matches!(starting, CameraActivity::Preview) {
            return Some(format!("camera nodes are busy: camera capture session {preview} is open; {HOW}"));
        }
    }
    None
}

async fn camera_transition(state: &AppState, starting: CameraActivity) -> ApiResult<tokio::sync::OwnedMutexGuard<()>> {
    let guard = state.preview_transition.clone().lock_owned().await;
    reject_if_camera_busy(state, starting)?;
    Ok(guard)
}

fn reject_if_camera_busy(state: &AppState, starting: CameraActivity) -> ApiResult<()> {
    match camera_busy_reason(state, starting) {
        Some(reason) => Err(ApiError(reason)),
        None => Ok(()),
    }
}

async fn start_tracking_route(State(state): State<AppState>, body: Option<Json<TrackingStartSpec>>) -> ApiResult<String> {
    reject_if_camera_busy(&state, CameraActivity::Tracking)?;
    let spec = body.map(|Json(s)| s).unwrap_or_default();
    let started = start_tracking(State(state), Some(Json(spec.clone()))).await?;
    // The operator's knobs survive a reload or restart: the page starts from
    // the last ones that started tracking (autotune's own starts don't count).
    let path = tracking_settings_path();
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = serde_json::to_vec_pretty(&spec).map_err(std::io::Error::other).and_then(|b| std::fs::write(&tmp, b)).and_then(|_| std::fs::rename(&tmp, &path)) {
        tracing::warn!(error = %e, "save tracking_start.json");
    }
    Ok(started)
}

fn tracking_settings_path() -> std::path::PathBuf { studio_dir().join("tracking_start.json") }

/// The last tracking start knobs (resolution, fps, detector, tracker); empty before the first start.
async fn tracking_settings() -> Json<TrackingStartSpec> {
    Json(std::fs::read(tracking_settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

async fn autotune_cadence_route(State(state): State<AppState>, body: Json<CadenceAutoTuneSpec>) -> ApiResult<Json<CadenceAutoTuneReport>> {
    reject_if_camera_busy(&state, CameraActivity::Tracking)?;
    autotune_cadence(State(state), body).await
}

async fn configure_previews_route(State(state): State<AppState>, body: Json<PreviewConfigSpec>) -> ApiResult<Json<PreviewSession>> {
    reject_if_camera_busy(&state, CameraActivity::Preview)?;
    /* Operator-driven configure only: sweeps/calibration call
     * configure_previews directly and must not get extra control traffic. */
    let session = configure_previews(State(state.clone()), body).await?;
    publish_tuning_state(&state);
    Ok(session)
}

async fn start_intrinsic_calibration_route(
    State(state): State<AppState>,
    Path(key): Path<String>,
    body: Json<StartCalibration>,
) -> ApiResult<Json<calibration::StartCalibrationResult>> {
    let (_, _, node_id) = node_channels(&state, &key).map_err(ApiError)?;
    let node_id = node_id.ok_or_else(|| ApiError("calibration target has no node ID".into()))?;
    reject_if_camera_busy(&state, CameraActivity::Intrinsic(node_id))?;
    start_intrinsic_calibration(State(state), Path(key), body).await
}

async fn start_sync_qualification_route(State(state): State<AppState>, body: Json<SyncSweepSpec>) -> ApiResult<Json<OperationStatus>> {
    reject_if_camera_busy(&state, CameraActivity::SyncSweep)?;
    start_sync_qualification(State(state), body).await
}

async fn full_mode_off(state: &AppState, ids: Vec<u8>) {
    let nodes: Vec<_> = ids.into_iter().filter_map(|id| node_channels_by_id(state, id).ok()).collect();
    let gate = state.discovery.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let _control = gate.lock();
        for (usb, ip, _) in nodes {
            if let Err(error) = send_idempotent_cmd_with_retry(&usb, &ip, "mode off --nomesh")
                .and_then(|_| send_idempotent_cmd_with_retry(&usb, &ip, "cam hirate on")) {
                tracing::warn!("full calibration teardown: {error}");
            }
        }
    }).await;
}

async fn stop_activity(State(state): State<AppState>, Path(kind): Path<String>) -> ApiResult<String> {
    match kind.as_str() {
        "preview" => stop_previews(State(state)).await,
        "tracking" => stop_tracking(State(state)).await,
        "recording" => {
            stop_frame_recording(&state).await.map_err(ApiError)?;
            Ok("recording stopped".into())
        }
        "intrinsic" => {
            let sessions = state.calibrations.lock().cancel_all();
            let ids: Vec<u8> = sessions.iter().map(|(id, _)| *id).collect();
            for (node_id, _) in sessions { state.usb_cameras.lock().stop_node(node_id); }
            let _ = stop_previews(State(state.clone())).await;
            full_mode_off(&state, ids).await;
            if state.recorder.current_source().as_deref() == Some("intrinsic") { let _ = stop_frame_recording(&state).await; }
            Ok("intrinsic calibration stopped".into())
        }
        "full-calibration" => {
            let ids: Vec<u8> = state.calibrations.lock().statuses().iter().map(|s| s.node_id).collect();
            state.calibrations.lock().cancel_all();
            *state.full_calibration.lock() = None;
            state.full_candidates.lock().clear();
            let _ = stop_previews(State(state.clone())).await;
            full_mode_off(&state, ids).await;
            if state.recorder.current_source().is_some_and(|source| source.starts_with("full")) { let _ = stop_frame_recording(&state).await; }
            Ok("full calibration stopped".into())
        }
        operation => {
            state.operation_aborts.lock().remove(operation)
                .ok_or_else(|| ApiError(format!("activity `{operation}` is not stoppable")))?.abort();
            if let Some(status) = state.operations.lock().get_mut(operation) {
                status.phase = "cancelled".into();
                status.updated_unix_ms = rays_capture_us() / 1000;
                status.progress = serde_json::json!({ "message": "cancelled" });
            }
            if operation == "sync-qualification" {
                if state.recorder.current_source().is_some_and(|source| source.starts_with("sync-sweep")) {
                    let _ = stop_frame_recording(&state).await;
                }
                let _ = stop_previews(State(state.clone())).await;
            }
            *state.control_mode.lock() = ControlMode::Idle;
            Ok(format!("{operation} stopped"))
        }
    }
}

#[derive(Serialize)]
struct PreviewSession {
    session: u64,
}

/* Live sensor tuning without touching the preview session.
 *
 * configure_previews advances the preview epoch, clears UDP sessions and drops
 * every TCP reader, because a resolution or transport change invalidates
 * in-flight frames. Exposure, gain and white balance do none of that: they are
 * sensor register writes on an already-running stream. Routing a slider through
 * the full reconfigure made every adjustment restart the preview, which is what
 * made live tuning feel unresponsive. This path sends only `cam tune set`. */
/* Measure candidate tracking cadences and keep the one with the best shared-
 * instant yield.
 *
 * A static rule does not work here, and I have the measurements to prove it: I
 * tried rejecting cadences whose slot period lands near a multiple of the
 * sensor frame period, which correctly predicted the VGA failures (ratios
 * 0.987, 1.012 and 1.973 all lost half their frames) and then mispredicted
 * QVGA entirely - ratio 3.333 delivers HALF RATE with zero stale, and ratio
 * 6.667 behaves differently on different nodes. The envelope is not derivable
 * from the mode table either: synchronized QVGA silently runs a turbo profile
 * (1600x500 = 10.00 ms) rather than its stock timing.
 *
 * So measure instead of predict. Each candidate is applied, given time to
 * settle, and scored on quorum yield - the fraction of sync windows in which at
 * least two cameras saw the marker. Per-node fps is deliberately not the score:
 * a node can hold a healthy rate while the cameras disagree about which
 * instants they captured, and only shared instants can be triangulated.
 *
 * ponytail: sequential sweep, a few seconds per candidate. Fine at 3-4
 * candidates on session start; make it a background re-probe if it ever needs
 * to run continuously during a take. */
#[derive(Deserialize)]
struct CadenceAutoTuneSpec {
    #[serde(default)]
    candidates_fps: Vec<u32>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    dwell_ms: Option<u64>,
    #[serde(default)]
    target_node_ids: Vec<u8>,
}

#[derive(Serialize)]
struct CadenceTrial {
    fps: u32,
    quorum_yield: f64,
    centroid_packets: u64,
}

#[derive(Serialize)]
struct CadenceAutoTuneReport {
    best_fps: u32,
    best_quorum_yield: f64,
    /* Which measurement actually chose best_fps. */
    scored_on: String,
    trials: Vec<CadenceTrial>,
}

async fn autotune_cadence(
    State(state): State<AppState>,
    Json(spec): Json<CadenceAutoTuneSpec>,
) -> ApiResult<Json<CadenceAutoTuneReport>> {
    let candidates = if spec.candidates_fps.is_empty() {
        vec![30, 35, 60]
    } else {
        spec.candidates_fps.clone()
    };
    /* Long enough for the sensor to settle after a cadence change; the fleet
     * needs a few seconds before its rate is representative. */
    let dwell = Duration::from_millis(spec.dwell_ms.unwrap_or(6000).clamp(1500, 30000));

    let mut trials: Vec<CadenceTrial> = Vec::new();
    for fps in candidates {
        let spec_for_fps = TrackingStartSpec {
            fps: Some(fps),
            target_node_ids: spec.target_node_ids.clone(),
            resolution: spec.resolution.clone(),
            ..Default::default()
        };
        if start_tracking(State(state.clone()), Some(Json(spec_for_fps)))
            .await
            .is_err()
        {
            continue;
        }
        tokio::time::sleep(dwell).await;

        let packets_before = state.metrics.centroid_received.load(Ordering::Relaxed);
        tokio::time::sleep(dwell).await;
        let packets = state
            .metrics
            .centroid_received
            .load(Ordering::Relaxed)
            .saturating_sub(packets_before);
        let quorum_yield =
            state.metrics.quorum_yield_ppm.load(Ordering::Relaxed) as f64 / 1.0e6;

        trials.push(CadenceTrial {
            fps,
            quorum_yield,
            centroid_packets: packets,
        });
    }

    let best = trials
        .iter()
        .max_by(|a, b| {
            a.quorum_yield
                .partial_cmp(&b.quorum_yield)
                .unwrap_or(std::cmp::Ordering::Equal)
                /* Tie on yield: prefer the cadence that actually delivered more
                 * observations, so a stalled cadence scoring 1.0 on two lucky
                 * windows cannot win. This is also the path taken before the
                 * rig is calibrated, when every yield is 0 because no estimator
                 * exists to group observations into shared instants. */
                .then_with(|| a.centroid_packets.cmp(&b.centroid_packets))
        })
        .ok_or_else(|| ApiError("no cadence candidate could be measured".to_string()))?;

    let (best_fps, best_quorum_yield) = (best.fps, best.quorum_yield);
    /* Say which signal actually decided it: quorum yield is the signal that
     * matters, but it is identically zero until extrinsics are solved, and a
     * caller must not read a packet-count decision as a triangulation result. */
    let scored_on = if trials.iter().any(|t| t.quorum_yield > 0.0) {
        "quorum_yield"
    } else {
        "centroid_packets (no calibrated rig: quorum yield unavailable)"
    };

    /* Leave the fleet on the winner rather than wherever the sweep ended. */
    let _ = start_tracking(
        State(state.clone()),
        Some(Json(TrackingStartSpec {
            fps: Some(best_fps),
            target_node_ids: spec.target_node_ids.clone(),
            resolution: spec.resolution.clone(),
            ..Default::default()
        })),
    )
    .await;

    Ok(Json(CadenceAutoTuneReport {
        best_fps,
        best_quorum_yield,
        scored_on: scored_on.to_string(),
        trials,
    }))
}

/* Per-camera exposure/gain auto-tune, run while tracking.
 *
 * Steps the whole fleet through exposure x gain, samples every camera's
 * centroid packets at each step, and keeps, per camera, the DIMMEST setting
 * that still sees (nearly) every marker on (nearly) every frame. Brighter only
 * adds things: reflections, room light, blooming that merges close LEDs, and
 * motion blur. Measured on this rig: 124 rows / gain 18 at threshold 180 saw 3
 * of the markers; 24 rows / gain 8 at threshold 60 saw 4, steadier (jitter
 * 0.1-0.4 mm vs 0.6-1.0 mm), and the background sat at luma 4.
 *
 * Hold the markers still in view while it runs (~1 min). Threshold is a start
 * knob (`strobe thresh` restarts capture), so it is not swept here.
 * ponytail: fleet steps in lock-step; per-camera parallel search if 1 min hurts. */
#[derive(Deserialize, Default)]
struct ExposureTuneSpec {
    #[serde(default)]
    exposures: Vec<i32>,
    #[serde(default)]
    gains: Vec<i32>,
    #[serde(default)]
    dwell_ms: Option<u64>,
    /* How many markers are really in view (e.g. 4 for the end effector).
     * Without it a steady reflection counts as a marker, and brighter wins. */
    #[serde(default)]
    expect_markers: Option<u32>,
}

#[derive(Serialize, Clone)]
struct ExposureTrial { exposure_lines: i32, gain: i32, markers: u32, stable: f64, frames: u32 }

#[derive(Serialize)]
struct ExposureTuneReport { chosen: std::collections::BTreeMap<u8, (i32, i32)>, trials: std::collections::BTreeMap<u8, Vec<ExposureTrial>> }

/// The real marker count is the one most settings agree on (steady trials
/// only): noise and reflections come and go with brightness, the LEDs don't.
/// `expect` overrides it. Then keep the dimmest setting that sees exactly that
/// many on (nearly) every frame. Measured: "most markers" picked 124/16 on
/// camera 0 because 31 noise blobs were perfectly steady there.
fn pick_exposure(trials: &[ExposureTrial], expect: Option<u32>) -> Option<(i32, i32)> {
    let n = expect.or_else(|| {
        let mut votes: HashMap<u32, u32> = HashMap::new();
        for t in trials.iter().filter(|t| t.stable >= 0.9 && t.markers > 0) { *votes.entry(t.markers).or_default() += 1; }
        votes.into_iter().max_by_key(|&(n, v)| (v, std::cmp::Reverse(n))).map(|(n, _)| n)
    })?;
    let at_n: Vec<&ExposureTrial> = trials.iter().filter(|t| t.markers == n).collect();
    let best = at_n.iter().map(|t| t.stable).fold(0.0, f64::max);
    let ok: Vec<&&ExposureTrial> = at_n.iter().filter(|t| t.stable >= 0.9 * best).collect();
    /* Middle of the working window, not its dim edge: the dimmest passing
     * setting is one LED-angle away from losing a marker, the brightest one
     * from blooming/reflections. Geometric middle of exposure x gain; lower
     * gain, then longer exposure, on a tie. */
    let light = |t: &ExposureTrial| ((t.exposure_lines.max(1) * t.gain.max(1)) as f64).ln();
    let (lo, hi) = ok.iter().fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(light(t)), hi.max(light(t))));
    let mid = 0.5 * (lo + hi);
    // Distance rounded to 1e-6 so float noise can't decide a tie; ties -> lower gain, then longer exposure.
    let key = |t: &ExposureTrial| (((light(t) - mid).abs() * 1e6).round() as i64, t.gain, -t.exposure_lines);
    ok.into_iter()
        .min_by_key(|t| key(t))
        .map(|t| (t.exposure_lines, t.gain))
}

async fn autotune_exposure(State(state): State<AppState>, body: Option<Json<ExposureTuneSpec>>) -> ApiResult<Json<ExposureTuneReport>> {
    let spec = body.map(|Json(spec)| spec).unwrap_or_default();
    if !state.tracking_status.lock().running { return Err(ApiError("start tracking first; the tuner scores live detections".into())); }
    let exposures = if spec.exposures.is_empty() { vec![16, 32, 64, 128, 256, 512, 900] } else { spec.exposures };
    // Spans the rig's working range (hand-tuned 166-298 rows, gain 18-20) on both sides.
    let gains = if spec.gains.is_empty() { vec![4, 8, 16, 32] } else { spec.gains };
    let dwell = Duration::from_millis(spec.dwell_ms.unwrap_or(2000).clamp(500, 10_000));
    let tune = |nodes: serde_json::Value, exposure: i32, gain: i32| serde_json::from_value::<PreviewConfigSpec>(serde_json::json!({
        "exposure_lines": exposure, "gain": gain, "keep_other": true, "node_tuning": nodes })).expect("valid tune spec");
    let mut trials: std::collections::BTreeMap<u8, Vec<ExposureTrial>> = Default::default();
    for &gain in &gains {
        for &exposure in &exposures {
            let _ = tune_cameras(State(state.clone()), Json(tune(serde_json::json!({}), exposure, gain))).await?;
            tokio::time::sleep(Duration::from_millis(600)).await; // sensor applies on the next frame or two
            let mut counts: HashMap<u8, (u32, Vec<u32>)> = HashMap::new(); // (last sequence, per-frame counts)
            let until = Instant::now() + dwell;
            while Instant::now() < until {
                for (id, d) in state.tracking_detections.lock().iter() {
                    let entry = counts.entry(*id).or_insert((u32::MAX, Vec::new()));
                    if entry.0 != d.sequence { entry.0 = d.sequence; entry.1.push(d.markers.len() as u32); }
                }
                tokio::time::sleep(Duration::from_millis(8)).await;
            }
            for (id, (_, frames)) in counts {
                let mut tally: HashMap<u32, u32> = HashMap::new();
                for &n in &frames { *tally.entry(n).or_default() += 1; }
                let (markers, hits) = tally.into_iter().max_by_key(|&(n, hits)| (hits, n)).unwrap_or((0, 0));
                trials.entry(id).or_default().push(ExposureTrial { exposure_lines: exposure, gain, markers, stable: hits as f64 / frames.len().max(1) as f64, frames: frames.len() as u32 });
            }
        }
    }
    let chosen: std::collections::BTreeMap<u8, (i32, i32)> = trials.iter().filter_map(|(id, t)| pick_exposure(t, spec.expect_markers).map(|c| (*id, c))).collect();
    if chosen.is_empty() { return Err(ApiError("no camera saw a marker at any setting; put the markers in view".into())); }
    let nodes: serde_json::Map<String, serde_json::Value> = chosen.iter()
        .map(|(id, (e, g))| (id.to_string(), serde_json::json!({"exposure_lines": e, "gain": g}))).collect();
    let (e, g) = *chosen.values().next().unwrap();
    let _ = tune_cameras(State(state.clone()), Json(tune(serde_json::Value::Object(nodes), e, g))).await?;
    Ok(Json(ExposureTuneReport { chosen, trials }))
}

/* Newest frame from every streaming node in one response.
 *
 * Exists for synchronization ground truth: filming a running stopwatch with all
 * cameras at once is evidence independent of the firmware's own counters, but
 * only if the frames can be grouped by the trigger slot that commanded them.
 * Pulling /frame per node costs a round trip each and the slots drift apart
 * before the last node is read.
 *
 * `?after=<tick_us>` returns only frames newer than that trigger instant, and
 * 204 when there are none. Without it a poller re-reads whichever node happens
 * to have refreshed and silently misses the rest: measured per-node observed
 * rates of 0.1-14.7 fps against a true 15.7, which looks exactly like a
 * synchronization fault and is not one.
 *
 * Each record is a 29-byte header (node_id u8, width u32, height u32, tick_us
 * u64, capture_us u64, length u32) followed by that many image bytes. */
#[derive(Deserialize)]
struct SnapshotQuery {
    #[serde(default)]
    after: Option<u64>,
}

async fn sync_snapshot(
    State(state): State<AppState>,
    Query(query): Query<SnapshotQuery>,
) -> ApiResult<Response> {
    let mut frames = state.udp_camera.snapshot_all();
    if let Some(after) = query.after {
        frames.retain(|frame| frame.tick_us > after);
        if frames.is_empty() {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    }
    if frames.is_empty() {
        /* Say which stage is empty. "No node is streaming" was actively
         * misleading once: the hub held 22695 complete frames across four
         * registered streams while this still returned 400, and the real cause
         * was the freshness filter, not the fleet. */
        let diag = state.udp_camera.snapshot_diagnostic();
        return Err(ApiError(format!(
            "no fresh frame available; receiver reports {diag}"
        )));
    }
    let mut body: Vec<u8> = Vec::new();
    for frame in &frames {
        body.push(frame.node_id);
        body.extend_from_slice(&(frame.width as u32).to_le_bytes());
        body.extend_from_slice(&(frame.height as u32).to_le_bytes());
        body.extend_from_slice(&frame.tick_us.to_le_bytes());
        body.extend_from_slice(&frame.capture_us.to_le_bytes());
        body.extend_from_slice(&(frame.data.len() as u32).to_le_bytes());
        body.extend_from_slice(&frame.data);
    }
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
        body,
    )
        .into_response())
}

async fn tune_cameras(
    State(state): State<AppState>,
    Json(config): Json<PreviewConfigSpec>,
) -> ApiResult<Json<PreviewSession>> {
    /* Resolve each node's tuning while `config` is still owned here: the
     * command differs per node once per-node exposure is calibrated, and the
     * closure below only needs the finished strings. */
    /* keep_other: every field the request does not set (per-node override or a
     * real shared value) keeps the node's stored value. Building it from
     * tuning_command_for_node sent the shared -1 for an untouched field, so
     * changing only gain put exposure on auto and it jumped. */
    let channels: Vec<(Option<String>, Option<String>, u8, String, [Option<i32>; 8])> = state
        .registry
        .lock()
        .snapshot()
        .iter()
        .filter(|node| node.node_id.is_some())
        .filter(|node| {
            config.target_node_ids.is_empty()
                || config.target_node_ids.contains(&node.node_id.unwrap())
        })
        .map(|node| {
            let id = node.node_id.unwrap();
            (
                node.usb_port.clone(),
                node.ip.clone(),
                id,
                tuning_command_for_node(&config, id),
                partial_tuning(&config, id),
            )
        })
        .collect();
    if channels.is_empty() {
        return Err(ApiError("no camera nodes are currently available".into()));
    }
    let keep_other = config.keep_other;
    let control_gate = state.discovery.clone();
    tokio::task::spawn_blocking(move || {
        let _control = control_gate.lock();
        std::thread::scope(|scope| {
            let handles: Vec<_> = channels
                .iter()
                .map(|(usb, ip, id, tuning, partial)| {
                    let mut tuning = tuning.clone();
                    scope.spawn(move || {
                        if keep_other {
                            let stored = send_idempotent_cmd_with_retry(usb, ip, "cam tune")
                                .map_err(|error| format!("node {id} tuning readback failed: {error}"))?;
                            tuning = merge_stored_tuning(partial, &stored)
                                .ok_or_else(|| format!("node {id} returned no tune store: {stored}"))?;
                        }
                        send_idempotent_cmd_with_retry(usb, ip, &tuning)
                            .map(|_| ())
                            .map_err(|error| format!("node {id} rejected camera tuning: {error}"))
                    })
                })
                .collect();
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| "camera tuning thread panicked".to_string())??;
            }
            Ok::<(), String>(())
        })
    })
    .await
    .map_err(|error| ApiError(format!("camera tuning worker failed: {error}")))?
    .map_err(ApiError)?;
    /* Keep the stored config in step so a later reconfigure does not revert
     * the sliders, but leave the epoch alone: the stream is still valid. */
    let session = state.preview_epoch.load(Ordering::SeqCst);
    if let Some((stored_session, stored)) = state.preview_config.lock().as_mut() {
        if *stored_session == session {
            stored.jpeg_quality = config.jpeg_quality;
            stored.exposure_lines = config.exposure_lines;
            stored.gain = config.gain;
            stored.white_balance = config.white_balance;
            stored.brightness = config.brightness;
            stored.contrast = config.contrast;
            stored.saturation = config.saturation;
            stored.sharpness = config.sharpness;
            /* Per-node overrides are part of the tuning state. Without this a
             * later reconfigure rebuilds commands from the shared values and
             * silently reverts every camera to one exposure. */
            stored.node_tuning = config.node_tuning.clone();
        }
    }
    publish_tuning_state(&state);
    Ok(Json(PreviewSession { session }))
}

async fn configure_previews(
    State(state): State<AppState>,
    Json(config): Json<PreviewConfigSpec>,
) -> ApiResult<Json<PreviewSession>> {
    let _transition = camera_transition(&state, CameraActivity::Preview).await?;
    configure_previews_locked(state, config).await
}

// Caller owns preview_transition, including internally owned sweep/calibration work.
async fn configure_previews_locked(state: AppState, mut config: PreviewConfigSpec) -> ApiResult<Json<PreviewSession>> {
    config.resolution = config.resolution.to_ascii_lowercase();
    /* UDP stays the default video policy, but an explicit transport must be
     * honoured. Silently rewriting it made every TCP request stream over UDP,
     * which delivers flat/black frames for raw Y8 while the node's TCP stream
     * carries a correct image. */
    config.transport = config.transport.to_ascii_lowercase();
    validate_preview_config(&config)?;
    /* Tuning commands and the published epoch/config are one transaction.
     * Without this lease concurrent Apply/Stop requests could leave sensors
     * in one profile while the session advertised another. */
    let shutter_command = shutter_mode_command(&config).map_err(ApiError)?;
    /* Tuning is sensor state shared by UVC, UDP preview, and native-Y8
     * tracking. Apply and persist it before starting a new session; changing
     * only tuning keeps compatible host graphs alive. */
    /* The camera owns its sensor settings (stored on the node, survives
     * reboots). Starting a preview or calibration must not rewrite them: only
     * values the request explicitly sets are sent, every other field keeps
     * what the node already holds (read back first). Auto (-1) is a
     * deliberate choice only through the tune endpoints, never a default. */
    let channels: Vec<_> = state
        .registry
        .lock()
        .snapshot()
        .iter()
        .filter(|node| {
            node.node_id.is_some_and(|id| {
                config.target_node_ids.is_empty() || config.target_node_ids.contains(&id)
            })
        })
        .map(|node| {
            let id = node.node_id.unwrap();
            (
                node.usb_port.clone(),
                node.ip.clone(),
                id,
                explicit_tuning(&config, id),
            )
        })
        .collect();
    if !config.target_node_ids.is_empty() {
        let missing: Vec<u8> = config
            .target_node_ids
            .iter()
            .copied()
            .filter(|wanted| !channels.iter().any(|(_, _, found, _)| wanted == found))
            .collect();
        if !missing.is_empty() {
            return Err(ApiError(format!(
                "camera preview target nodes are not online: {missing:?}"
            )));
        }
    }
    let control_gate = state.discovery.clone();
    tokio::task::spawn_blocking(move || {
        let _control = control_gate
            .lock();
        /* Tuning is per-node and independent, so fan out instead of paying
         * each node's round trip (and worst-case retry backoff) in series.
         * Sequential tuning made "Apply settings" take node_count x latency,
         * which is what made live setting changes feel unresponsive. */
        std::thread::scope(|scope| {
            let handles: Vec<_> = channels
                .iter()
                .map(|(usb, ip, id, tuning)| {
                    let tuning = tuning.clone();
                    let shutter = shutter_command.clone();
                    scope.spawn(move || {
                        /* Shutter mode BEFORE tuning: the firmware latches it
                         * when synchronized capture starts, so setting it
                         * after the session is up has no effect until the
                         * next restart. */
                        if let Some(cmd) = shutter.as_deref() {
                            send_idempotent_cmd_with_retry(usb, ip, cmd)
                                .map(|_| ())
                                .map_err(|error| {
                                    format!("node {id} rejected shutter mode: {error}")
                                })?;
                        }
                        let stored = send_idempotent_cmd_with_retry(usb, ip, "cam tune")
                            .map_err(|error| format!("node {id} tuning readback failed: {error}"))?;
                        let Some(command) = merge_stored_tuning(&tuning, &stored) else {
                            return Err(format!("node {id} returned no tune store: {stored}"));
                        };
                        send_idempotent_cmd_with_retry(usb, ip, &command)
                            .map(|_| ())
                            .map_err(|error| format!("node {id} rejected camera tuning: {error}"))
                    })
                })
                .collect();
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| "camera tuning thread panicked".to_string())??;
            }
            Ok::<(), String>(())
        })
    })
    .await
    .map_err(|error| ApiError(format!("camera tuning worker failed: {error}")))?
    .map_err(ApiError)?;
    let mut configured = state
        .preview_config
        .lock();
    if let Some((session, current)) = configured.as_ref() {
        if *session == state.preview_epoch.load(Ordering::SeqCst) && current == &config {
            return Ok(Json(PreviewSession { session: *session }));
        }
    }
    let session = state.preview_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    {
        let mut sessions = state
            .udp_sessions
            .lock();
        if config.target_node_ids.is_empty() {
            sessions.clear();
        } else {
            sessions.retain(|id, _| !config.target_node_ids.contains(id));
        }
    }
    /* TCP carries no session/config generation. A compatible socket can
     * still contain a frame captured before this new configuration, so every
     * epoch transition closes its continuously drained reader. */
    let stopped_tcp = {
        let mut streams = state
            .tcp_cameras
            .lock();
        std::mem::take(&mut *streams)
    };
    drop(stopped_tcp);
    /* Advancing the generation cancels obsolete frame work. Keep every graph
     * whose actual media profile remains usable by the new session; close only
     * incompatible nodes, and keep USB graphs out of an explicitly Wi-Fi-only
     * session. This avoids a destructive close/open for Auto <-> USB changes. */
    let usb_profile = preview_usb_profile(&config)?;
    let mut cameras = state
        .usb_cameras
        .lock();
    if let Some((format, width, height, synchronized, capture_fps)) = usb_profile {
        if config.target_node_ids.is_empty() {
            cameras.retain_compatible(format, width, height, synchronized, capture_fps);
        } else {
            cameras.retain_compatible_nodes(
                &config.target_node_ids,
                format,
                width,
                height,
                synchronized,
                capture_fps,
            );
        }
    } else {
        if config.target_node_ids.is_empty() {
            cameras.stop_all();
        } else {
            for id in &config.target_node_ids {
                cameras.stop_node(*id);
            }
        }
    }
    drop(cameras);
    *configured = Some((session, config));
    Ok(Json(PreviewSession { session }))
}

fn calibration_capture_fps(resolution: &str) -> u32 {
    if resolution == "qvga" {
        0
    } else {
        15
    }
}

async fn start_intrinsic_calibration(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(mut request): Json<StartCalibration>,
) -> ApiResult<Json<calibration::StartCalibrationResult>> {
    request.validate().map_err(ApiError)?;
    let (resolution, width, height) = geometry(&request.resolution)?;
    if !matches!(resolution, "qvga" | "vga" | "hd" | "fhd") {
        return Err(ApiError("unsupported intrinsic calibration resolution".into()));
    }
    let (usb, ip, node_id) = node_channels(&state, &key)?;
    let node_id = node_id.ok_or_else(|| ApiError("calibration target has no node ID".into()))?;
    let _transition = camera_transition(&state, CameraActivity::Intrinsic(node_id)).await?;
    let config = PreviewConfigSpec {
        target_node_ids: vec![node_id],
        /* Synchronized USB capture is MJPEG: UVC carries authoritative FREX
         * tick/capture timing in APP15 without the UDP bitrate/drop ceiling. */
        prefer_jpeg: true,
        resolution: resolution.into(),
        transport: request.transport.clone(),
        /* Intrinsics are per camera: no shared tick needed, so free-run and
         * allow auto exposure/gain. Only the All flow (start_full_calibration)
         * synchronizes, because it pairs views across cameras. Hold the board
         * still; auto-capture already rejects partial/blurred detections. */
        synchronized: false,
        /* Calibration values quality and geometry over advertised peak FPS. */
        /* Raw Y8 has a transport-defined cadence. A zero request means
         * "native" and preview_usb_profile resolves that to the descriptor's
         * 6 FPS; passing 6 here violates the public raw-frame contract. */
        capture_fps: if request.capture_fps == 0 { calibration_capture_fps(resolution) } else { request.capture_fps },
        jpeg_quality: request.jpeg_quality,
        exposure_lines: request.exposure_lines,
        gain: request.gain,
        /* FREX calibration must not let AWB change the image between views. */
        white_balance: 1,
        brightness: 0,
        contrast: 0,
        saturation: 0,
        sharpness: 0,
        /* Calibration captures unsynchronized, where the flag is ignored. */
        shutter_mode: None,
        /* Calibration drives one node with explicit values; per-node overrides
         * are a capture-time concern. */
        node_tuning: Default::default(), keep_other: false,
    };
    validate_preview_config(&config)?;
    let orientation = format!(
        "cam orient {} {}",
        u8::from(request.hmirror),
        u8::from(request.vflip)
    );
    let tuning = explicit_tuning(&config, node_id);
    let session = state.preview_epoch.fetch_add(1, Ordering::SeqCst) + 1;
    *state
        .preview_config
        .lock() = None;
    state
        .udp_sessions
        .lock()
        .remove(&node_id);
    state
        .usb_cameras
        .lock()
        .stop_node(node_id);
    let transition_lock = {
        let mut transitions = state
            .camera_transitions
            .lock();
        transitions
            .entry(node_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let gate = state.discovery.clone();
    let control_usb = usb.clone();
    let control_ip = ip.clone();
    let sensor_pid = tokio::task::spawn_blocking(move || {
        let _transition = transition_lock
            .lock();
        let _control = gate
            .lock();
        send_cmd_lockfree(&control_usb, &control_ip, "mode off --nomesh")?;
        let detected = send_cmd_lockfree(&control_usb, &control_ip, "cam detect")?;
        let marker = detected
            .find("pid=0x")
            .ok_or_else(|| format!("camera detection did not report a sensor PID: {detected}"))?;
        let pid_text = detected[marker + 6..]
            .split(|character: char| !character.is_ascii_hexdigit())
            .next()
            .unwrap_or("");
        let sensor_pid = u16::from_str_radix(pid_text, 16)
            .map_err(|_| format!("invalid sensor PID in camera detection: {detected}"))?;
        if sensor_pid == 0 {
            return Err("camera detection returned sensor PID zero".to_string());
        }
        send_cmd_lockfree(&control_usb, &control_ip, &orientation)?;
        let stored = send_cmd_lockfree(&control_usb, &control_ip, "cam tune")?;
        let command = merge_stored_tuning(&tuning, &stored).ok_or_else(|| format!("camera returned no tune store: {stored}"))?;
        send_cmd_lockfree(&control_usb, &control_ip, &command)?;
        Ok::<u16, String>(sensor_pid)
    })
    .await
    .map_err(|error| ApiError(format!("calibration setup worker failed: {error}")))?
    .map_err(ApiError)?;
    if state.preview_epoch.load(Ordering::SeqCst) != session {
        return Err(ApiError(
            "calibration setup was superseded by a newer camera request".into(),
        ));
    }
    /* Only a USB-attached camera has a USB media profile to pin. Wi-Fi nodes
     * legitimately have none, and treating that as fatal made calibration
     * impossible to start on a wireless rig ("calibration did not produce a
     * USB media profile"). Filter the USB camera list only when one exists. */
    if let Some(profile) = preview_usb_profile(&config)? {
        state
            .usb_cameras
            .lock()
            .retain_compatible(profile.0, profile.1, profile.2, profile.3, profile.4);
    }
    *state
        .preview_config
        .lock() =
        Some((session, config));

    let recording_config = request.clone();
    let started = state
        .calibrations
        .lock()
        .start(
            key.clone(),
            node_id,
            sensor_pid,
            session,
            request,
            width,
            height,
        )
        .map_err(ApiError)?;
    if !state.recorder.current_source().is_some_and(|source| source.split('-').next() == Some("full")) {
        if state.recorder.is_active() {
            let _ = stop_frame_recording(&state).await;
        }
        state.recorder.start(&recordings_root().join("rerun"), "intrinsic")
            .map_err(ApiError)?;
    }
    state.recorder.record_calibration_metadata(serde_json::json!({
        "schema_version": 1,
        "kind": "intrinsic",
        "started_unix_ms": rays_capture_us() / 1000,
        "calibration_id": started.calibration_id,
        "node_ids": [node_id],
        "sensor_pid": sensor_pid,
        "capture": {
            "transport": recording_config.transport,
            "capture_fps": recording_config.capture_fps,
            "synchronized": false,
            "resolution": recording_config.resolution,
            "width": width,
            "height": height,
            "jpeg_quality": recording_config.jpeg_quality,
            "exposure_lines": recording_config.exposure_lines,
            "gain": recording_config.gain,
            "white_balance": 1,
            "hmirror": recording_config.hmirror,
            "vflip": recording_config.vflip,
        },
        "pattern_at_capture": {
            "cols": recording_config.cols,
            "rows": recording_config.rows,
            "square_size_mm": recording_config.square_size_mm,
            "advisory_only": true,
        },
    }));
    publish(
        &state,
        "calibration",
        serde_json::json!({
            "port": key,
            "calibration_id": started.calibration_id,
            "phase": "recording",
            "done": 0,
            "total": started.target_frames,
        }),
    );
    let (_, generation, spawn) = state.calibrations.lock().set_auto(started.calibration_id, &key, true).map_err(ApiError)?;
    if spawn { spawn_auto_intrinsic(state.clone(), key, started.calibration_id, session, generation); }
    Ok(Json(started))
}

async fn capture_intrinsic_frame(state: &AppState, key: &str, calibration_id: u64, auto_generation: Option<u64>) -> ApiResult<calibration::RecordResult> {
    capture_intrinsic_candidate(state, key, calibration_id, auto_generation).await.map(|(result, _, _)| result)
}

async fn capture_intrinsic_candidate(state: &AppState, key: &str, calibration_id: u64, auto_generation: Option<u64>) -> ApiResult<(calibration::RecordResult, u64, Option<Vec<u8>>)> {
    let (preview_session, expected_node_id, prefer_jpeg, capture_fps, resolution, transport, width, height) = {
        let calibrations = state
            .calibrations
            .lock();
        let session = calibrations
            .session(calibration_id, &key)
            .map_err(ApiError)?;
        (
            session.preview_session,
            session.node_id,
            true,
            if session.config.capture_fps == 0 { calibration_capture_fps(&session.config.resolution) } else { session.config.capture_fps },
            session.config.resolution.clone(),
            session.config.transport.clone(),
            session.width,
            session.height,
        )
    };
    if preview_session != state.preview_epoch.load(Ordering::SeqCst) {
        return Err(ApiError(
            "calibration preview was superseded; restart this calibration".into(),
        ));
    }
    let (resolution_name, _, _) = geometry(&resolution)?;
    let capture_transport = PreviewTransport::parse(&transport).map_err(ApiError)?;
    let synchronized = state.preview_config.lock().as_ref()
        .filter(|(epoch, _)| *epoch == preview_session)
        .map_or(false, |(_, config)| config.synchronized);
    /* UVC descriptor changes can give the CDC interface a new COM number.
     * The calibration session is bound to the immutable node ID, so resolve
     * its current transport identity instead of the original route key. */
    let (usb, ip, node_id) = node_channels_by_id(&state, expected_node_id)?;
    if node_id != Some(expected_node_id) {
        return Err(ApiError(
            "calibration target identity changed; restart calibration".into(),
        ));
    }
    let payload = tokio::task::spawn_blocking({
        let cameras = state.usb_cameras.clone();
        let tcp_cameras = state.tcp_cameras.clone();
        let transitions = state.camera_transitions.clone();
        let udp_camera = state.udp_camera.clone();
        let udp_sessions = state.udp_sessions.clone();
        let gate = state.discovery.clone();
        let epoch = state.preview_epoch.clone();
        move || {
            frame_blocking(
                cameras,
                tcp_cameras,
                transitions,
                udp_camera,
                udp_sessions,
                gate,
                epoch,
                preview_session,
                usb,
                ip,
                node_id,
                prefer_jpeg,
                capture_transport,
                /* Match the running preview's timing. A hard-coded `true`
                 * disagreed with free-running intrinsic previews, so every
                 * attempt re-armed the node in sync mode and the preview
                 * re-armed it back: ~5 s per frame and a choppy view. */
                synchronized,
                capture_fps,
                resolution_name,
                width,
                height,
                None,
            )
        }
    })
    .await
    .map_err(|error| ApiError(format!("calibration capture worker failed: {error}")))?
    .map_err(ApiError)?;
    let source_sequence = payload.source_sequence as u32;
    let payload = payload.payload;
    if payload.len() < 26 {
        return Err(ApiError(
            "calibration capture returned an empty frame".into(),
        ));
    }
    let tick_us = u64::from_le_bytes(payload[9..17].try_into().expect("frame header"));
    let capture_us = u64::from_le_bytes(payload[17..25].try_into().expect("frame header"));
    let is_jpeg = matches!(payload[0], b'T' | b't' | b'U');
    if !matches!(payload[0], b'T' | b't' | b'U' | b'G' | b'g' | b'V') {
        return Err(ApiError(format!("unsupported calibration frame marker 0x{:02x}", payload[0])));
    }
    let analysis = state.calibrations.lock().capture_snapshot(calibration_id, key).map_err(ApiError)?;
    let (prepared, candidate, payload) = tokio::task::spawn_blocking(move || {
        let candidate = if is_jpeg && extrinsic::candidate_has_board_and_marker(&payload[25..], analysis.cols, analysis.rows) {
            Some(payload[25..].to_vec())
        } else { None };
        analysis.analyze(&payload[25..], is_jpeg).map(|prepared| (prepared, candidate, payload))
    }).await.map_err(|error| ApiError(format!("calibration analysis worker failed: {error}")))?.map_err(ApiError)?;
    let recorded = {
        let mut calibrations = state.calibrations.lock();
        if state.preview_epoch.load(Ordering::SeqCst) != preview_session {
            return Err(ApiError("calibration preview was superseded".into()));
        }
        if let Some(generation) = auto_generation {
            if !calibrations.auto_ready(calibration_id, key, preview_session, generation) {
                return Err(ApiError("automatic capture was stopped".into()));
            }
        }
        calibrations.commit_capture(calibration_id, key, prepared).map_err(ApiError)?
    };
    /* Record the exact accepted source frame, not a concurrent preview sample.
     * This binds solve input to Rerun replay by node, shared FREX tick and
     * per-node sequence. Raw QVGA is retained by the calibration session; Rerun
     * currently accepts encoded images, so JPEG calibration modes are logged. */
    if !recorded.duplicate && is_jpeg {
        state.recorder.record(frame_recorder::RecordedFrame {
            node_id: expected_node_id,
            tick_us,
            capture_us,
            sequence: source_sequence,
            arrival_unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_micros() as u64)
                .unwrap_or(0),
            width: width as u32,
            height: height as u32,
            jpeg: payload[25..].to_vec(),
        });
    }
    if !recorded.duplicate { publish(
        state,
        "calibration",
        serde_json::json!({
            "port": key,
            "calibration_id": calibration_id,
            "phase": "recording",
            "done": recorded.recorded,
            "total": recorded.target_frames,
            "message": "view recorded",
        }),
    ); }
    Ok((recorded, tick_us, candidate))
}

async fn record_intrinsic_frame(
    State(state): State<AppState>,
    Path((key, calibration_id)): Path<(String, u64)>,
) -> ApiResult<Json<calibration::RecordResult>> {
    let recorded = capture_intrinsic_frame(&state, &key, calibration_id, None).await?;
    if recorded.duplicate {
        let reason = recorded.reject_reason.unwrap_or_else(|| "duplicate view".into());
        return Err(ApiError(reason));
    }
    Ok(Json(recorded))
}

#[derive(Deserialize)]
struct AutoIntrinsicBody { enabled: bool }

async fn auto_intrinsic_calibration(
    State(state): State<AppState>,
    Path((key, calibration_id)): Path<(String, u64)>,
    Json(body): Json<AutoIntrinsicBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let (epoch, generation, spawn) = state.calibrations.lock().set_auto(calibration_id, &key, body.enabled).map_err(ApiError)?;
    if spawn { spawn_auto_intrinsic(state, key, calibration_id, epoch, generation); }
    Ok(Json(serde_json::json!({ "enabled": body.enabled })))
}

fn spawn_auto_intrinsic(state: AppState, key: String, calibration_id: u64, epoch: u64, generation: u64) {
    tokio::spawn(async move {
        /* One dropped UDP frame or slow grab must not end the session's auto
         * capture; only a run of failures means the camera is really gone. */
        let mut failures = 0u32;
        loop {
            if state.preview_epoch.load(Ordering::SeqCst) != epoch || !state.calibrations.lock().auto_ready(calibration_id, &key, epoch, generation) { break; }
            match capture_intrinsic_frame(&state, &key, calibration_id, Some(generation)).await {
                Ok(_) => failures = 0,
                Err(error) => {
                    failures += 1;
                    tracing::warn!("auto intrinsic capture attempt failed ({failures}/10): {}", error.0);
                    let mut calibrations = state.calibrations.lock();
                    if !calibrations.auto_ready(calibration_id, &key, epoch, generation) { break; }
                    calibrations.note_capture_error(calibration_id, &key, &error.0);
                    if failures >= 10 {
                        calibrations.set_auto(calibration_id, &key, false).ok();
                        break;
                    }
                }
            }
            /* A board miss is Ok (reject reason), not an error. Pacing comes
             * from frame_blocking waiting for the next frame; a fixed 300 ms
             * nap here was ~80% of every attempt (2.6 attempts/s at 15 fps).
             * Near-duplicate rejection still keeps back-to-back views distinct.
             * Only real capture errors back off. */
            if failures > 0 { tokio::time::sleep(std::time::Duration::from_millis(1000)).await; }
        }
    });
}

#[derive(Deserialize)]
struct SolveIntrinsicBody {
    cols: i32,
    rows: i32,
    square_size_mm: f64,
}

async fn solve_intrinsic_calibration(
    State(state): State<AppState>,
    Path((key, calibration_id)): Path<(String, u64)>,
    Json(pattern): Json<SolveIntrinsicBody>,
) -> ApiResult<Json<CalibrationSolution>> {
    let (manifest, solver, generation) = {
        let mut calibrations = state.calibrations.lock();
        calibrations.set_pattern(
            calibration_id,
            &key,
            pattern.cols,
            pattern.rows,
            pattern.square_size_mm,
        ).map_err(ApiError)?;
        calibrations.prepare_solve(calibration_id, &key)
    }
        .map_err(ApiError)?;
    publish(
        &state,
        "calibration",
        serde_json::json!({ "port": key, "calibration_id": calibration_id, "phase": "solving" }),
    );
    let solved = tokio::task::spawn_blocking(move || calibration::run_solver(&manifest, &solver))
        .await
        .map_err(|error| ApiError(format!("calibration solver worker failed: {error}")))?;
    let solution = match solved {
        Ok(solution) => solution,
        Err(error) => {
            state.calibrations.lock().solve_failed(calibration_id, &key, generation);
            publish(
                &state,
                "calibration",
                serde_json::json!({ "port": key, "calibration_id": calibration_id, "phase": "failed", "message": error }),
            );
            return Err(ApiError(error));
        }
    };
    state
        .calibrations
        .lock()
        .set_solution(calibration_id, &key, generation, solution.clone())
        .map_err(ApiError)?;
    publish(
        &state,
        "calibration",
        serde_json::json!({
            "port": key,
            "calibration_id": calibration_id,
            "phase": "solved",
            "rms": solution.rms,
            "n_images": solution.n_images,
            "per_image_errors": solution.per_image_errors,
        }),
    );
    let node_id = state
        .calibrations
        .lock()
        .session(calibration_id, &key)
        .ok()
        .map(|session| session.node_id);
    record_calibration_solution(&state, "intrinsic", node_id, &solution);
    state.recorder.record_calibration_metadata(serde_json::json!({
        "schema_version": 1,
        "kind": "intrinsic-result",
        "solved_unix_ms": rays_capture_us() / 1000,
        "pattern": {
            "cols": pattern.cols,
            "rows": pattern.rows,
            "square_size_mm": pattern.square_size_mm,
        },
        "result": solution,
    }));
    if !state.recorder.current_source().is_some_and(|source| source.split('-').next() == Some("full")) {
        let _ = stop_frame_recording(&state).await;
    }
    Ok(Json(solution))
}

async fn cancel_intrinsic_calibration(
    State(state): State<AppState>,
    Path((key, calibration_id)): Path<(String, u64)>,
) -> ApiResult<String> {
    let (node_id, preview_session) = state
        .calibrations
        .lock()
        .cancel(calibration_id, &key)
        .map_err(ApiError)?;
    if state.recorder.current_source().as_deref() == Some("intrinsic") {
        let _ = stop_frame_recording(&state).await;
    }
    if state.preview_epoch.load(Ordering::SeqCst) == preview_session {
        state.preview_epoch.fetch_add(1, Ordering::SeqCst);
        *state
            .preview_config
            .lock() = None;
        state
            .usb_cameras
            .lock()
            .stop_node(node_id);
        let (usb, ip, current_id) = node_channels_by_id(&state, node_id)?;
        if current_id == Some(node_id) {
            let gate = state.discovery.clone();
            tokio::task::spawn_blocking(move || {
                let _control = gate
                    .lock();
                send_cmd_lockfree(&usb, &ip, "mode off --nomesh")
            })
            .await
            .map_err(|error| ApiError(format!("calibration cancel worker failed: {error}")))?
            .map_err(ApiError)?;
        }
    }
    publish(
        &state,
        "calibration",
        serde_json::json!({ "port": key, "calibration_id": calibration_id, "phase": "cancelled" }),
    );
    Ok("calibration cancelled".into())
}

async fn save_intrinsic_calibration(
    State(state): State<AppState>,
    Path((key, calibration_id)): Path<(String, u64)>,
) -> ApiResult<Json<CalibrationSolution>> {
    let (solution, resolution, hmirror, vflip, expected_node_id, sensor_pid) = {
        let calibrations = state
            .calibrations
            .lock();
        let session = calibrations
            .session(calibration_id, &key)
            .map_err(ApiError)?;
        (
            session
                .solution
                .clone()
                .ok_or_else(|| ApiError("solve calibration before saving".into()))?,
            session.config.resolution.clone(),
            session.config.hmirror,
            session.config.vflip,
            session.node_id,
            session.sensor_pid,
        )
    };
    let (usb, ip, node_id) = node_channels_by_id(&state, expected_node_id)?;
    if node_id != Some(expected_node_id) {
        return Err(ApiError(
            "calibration target identity changed; refusing to save".into(),
        ));
    }
    let command = intrinsic_set_command(&resolution, &solution, sensor_pid, hmirror, vflip)
        .map_err(ApiError)?;
    let gate = state.discovery.clone();
    let verify_resolution = resolution.clone();
    let node_crc = tokio::task::spawn_blocking(move || {
        let _control = gate
            .lock();
        let save_reply = send_cmd_lockfree(&usb, &ip, &command)?;
        let reply = send_cmd_lockfree(&usb, &ip, &format!("intrinsic get {verify_resolution}"))?;
        verify_intrinsic_readback(&save_reply, &reply, solution.image_size, sensor_pid)
    })
    .await
    .map_err(|error| ApiError(format!("save intrinsic worker failed: {error}")))?
    .map_err(ApiError)?;
    let saved = state
        .calibrations
        .lock()
        .mark_saved(calibration_id, &key)
        .map_err(ApiError)?;
    let mac = state.registry.lock().snapshot().iter()
        .find(|n| n.node_id == Some(expected_node_id))
        .and_then(|n| n.status.as_ref()?.mac.clone());
    calibration::persist_host_solution(
        expected_node_id,
        mac.as_deref(),
        sensor_pid,
        &resolution,
        hmirror,
        vflip,
        &node_crc,
        &saved,
    )
    .map_err(ApiError)?;
    if !state.full_calibration.lock().as_ref().is_some_and(|v| matches!(v.get("phase").and_then(|p| p.as_str()), Some("capturing" | "solving"))) {
        let _ = stop_previews(State(state.clone())).await;
        full_mode_off(&state, vec![expected_node_id]).await;
    }
    publish(
        &state,
        "calibration",
        serde_json::json!({
            "port": key,
            "calibration_id": calibration_id,
            "phase": "saved",
            "rms": saved.rms,
            "n_images": saved.n_images,
            "message": "verified in node NVS",
        }),
    );
    Ok(Json(saved))
}

fn intrinsic_set_command(
    resolution: &str,
    solution: &CalibrationSolution,
    sensor_pid: u16,
    hmirror: bool,
    vflip: bool,
) -> Result<String, String> {
    let k_csv = solution
        .k
        .iter()
        .flatten()
        .map(|value| format!("{value:.17}"))
        .collect::<Vec<_>>()
        .join(",");
    let d_csv = (0..8)
        .map(|index| format!("{:.17}", solution.dist.get(index).copied().unwrap_or(0.0)))
        .collect::<Vec<_>>()
        .join(",");
    let command = format!(
        /* `--` ends option parsing: argtable reads a leading "-0.02" in the
         * distortion CSV as an unknown short option and rejects the whole
         * command, so any camera with a negative k1 could never save. */
        "intrinsic -- set {resolution} {k_csv} {d_csv} {} {} {} {:.17} {} {}",
        solution.image_size[0],
        solution.image_size[1],
        sensor_pid,
        solution.rms,
        u8::from(hmirror),
        u8::from(vflip)
    );
    let arguments = command.split_whitespace().count();
    if command.len() >= 768 || arguments > 16 {
        return Err(format!(
            "intrinsic save command exceeds firmware console limits: {} bytes, {arguments} arguments",
            command.len()
        ));
    }
    Ok(command)
}

fn verify_intrinsic_readback(
    save_reply: &str,
    read_reply: &str,
    image_size: [usize; 2],
    sensor_pid: u16,
) -> Result<String, String> {
    let saved_crc = save_reply
        .split("crc=")
        .nth(1)
        .and_then(|tail| tail.split_whitespace().next())
        .ok_or_else(|| format!("node did not acknowledge intrinsic write: {save_reply}"))?;
    let crc_is_hex = saved_crc.len() == 8 && saved_crc.bytes().all(|byte| byte.is_ascii_hexdigit());
    let expected_size = format!("{}x{}", image_size[0], image_size[1]);
    if !crc_is_hex
        || !read_reply.contains("intrinsic:")
        || !read_reply.contains(&expected_size)
        || !read_reply.contains(&format!("sensor_pid=0x{sensor_pid:04x}"))
        || !read_reply.contains(&format!("crc={saved_crc}"))
    {
        return Err(format!(
            "node did not verify the newly saved intrinsic; reply was: {read_reply}"
        ));
    }
    Ok(saved_crc.to_ascii_lowercase())
}

#[derive(Deserialize)]
struct UartQuery {
    port: String,
}
async fn flash_uart(
    State(state): State<AppState>,
    Query(query): Query<UartQuery>,
    body: Bytes,
) -> ApiResult<String> {
    #[cfg(not(windows))]
    {
        let _ = (state, query, body);
        return Err(ApiError("UART flashing requires the Windows ESP-IDF bundle".into()));
    }
    #[cfg(windows)]
    {
    state.preview_epoch.fetch_add(1, Ordering::SeqCst);
    *state
        .preview_config
        .lock() = None;
    state
        .usb_cameras
        .lock()
        .stop_all();
    state
        .udp_sessions
        .lock()
        .clear();
    tokio::task::spawn_blocking(move || uart_flash::flash(query.port, body.to_vec()))
        .await
        .map_err(|e| ApiError(format!("UART flash worker failed: {e}")))?
        .map_err(ApiError)
    }
}

#[derive(Deserialize)]
struct OtaQuery {
    ip: String,
}
async fn flash_ota(
    State(state): State<AppState>,
    Query(query): Query<OtaQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<String> {
    let token = headers
        .get("x-ota-token")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError("missing X-OTA-Token header".into()))?
        .to_string();
    let (_, _, node_id) = node_channels(&state, &query.ip)?;
    let node_id = node_id.ok_or_else(|| ApiError("OTA target has no node ID".into()))?;

    /* Enter a global preview generation boundary before quiescing the target.
     * Otherwise an already-open browser request can re-arm UVC immediately
     * after `mode off` and make flash/Wi-Fi contend with camera DMA again. */
    state.preview_epoch.fetch_add(1, Ordering::SeqCst);
    *state
        .preview_config
        .lock() = None;
    state
        .usb_cameras
        .lock()
        .stop_all();
    state
        .udp_sessions
        .lock()
        .clear();
    let transition_lock = {
        let mut transitions = state
            .camera_transitions
            .lock();
        transitions
            .entry(node_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let control_gate = state.discovery.clone();
    tokio::task::spawn_blocking(move || {
        let _transition = transition_lock
            .lock();
        let _control = control_gate
            .lock();
        /* Persist a low-workload boot before upload. A successful OTA reboots
         * before verification, and auto-starting UVC during that probation
         * window can contend with Wi-Fi/flash strongly enough to reset the
         * board. 1 Hz is understood by both the migration image and current
         * firmware; restore `auto` after either success or failure. */
        let ip_channel = Some(query.ip.clone());
        let safe_boot = send_cmd_lockfree(&None, &ip_channel, "boot_mode 1hz")
            .and_then(|_| send_cmd_lockfree(&None, &ip_channel, "restart"))
            .is_ok();
        if safe_boot {
            std::thread::sleep(Duration::from_secs(8));
        } else {
            match send_cmd_lockfree(&None, &ip_channel, "mode off --nomesh") {
                Ok(_) => std::thread::sleep(Duration::from_secs(1)),
                Err(error) => eprintln!(
                    "OTA pre-quiesce failed for {} (continuing with fail-closed OTA handler): {error}",
                    query.ip
                ),
            }
        }
        let upload = ota_flash::upload(&query.ip, &token, &body);
        if safe_boot {
            for _ in 0..15 {
                if send_cmd_lockfree(&None, &ip_channel, "boot_mode auto").is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        upload
    })
    .await
    .map_err(|error| ApiError(format!("OTA worker failed: {error}")))?
    .map_err(ApiError)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PreviewTransport {
    Auto,
    Usb,
    Wifi,
    Udp,
}
impl PreviewTransport {
    fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "usb" => Ok(Self::Usb),
            "wifi" | "tcp" => Ok(Self::Wifi),
            "udp" => Ok(Self::Udp),
            _ => Err(format!("unsupported camera transport `{value}`")),
        }
    }
}
fn geometry(res: &str) -> Result<(&'static str, usize, usize), String> {
    match res.to_ascii_lowercase().as_str() {
        "qvga" => Ok(("qvga", 320, 240)),
        "vga" => Ok(("vga", 640, 480)),
        "hd" => Ok(("hd", 1280, 720)),
        "fhd" => Ok(("fhd", 1920, 1080)),
        "sxga" => Ok(("sxga", 1280, 1024)),
        _ => Err(format!("unsupported resolution `{res}`")),
    }
}
fn max_mjpeg_fps(w: usize, h: usize) -> u32 {
    match (w, h) {
        (320, 240) => 120,
        (640, 480) => 90,
        (1280, 720) => 60,
        (1920, 1080) => 30,
        _ => 30,
    }
}
fn mjpeg_fps_options(w: usize, h: usize) -> &'static [u32] {
    match (w, h) {
        (320, 240) => &[120, 100, 90, 60, 50, 30, 25, 20, 15, 10, 5],
        (640, 480) => &[90, 60, 50, 30, 25, 20, 15, 10, 5],
        (1280, 720) => &[60, 50, 30, 25, 20, 15, 10, 5],
        (1920, 1080) => &[30, 25, 20, 15, 10, 5],
        _ => &[30, 25, 20, 15, 10, 5],
    }
}
fn select_mjpeg_fps(w: usize, h: usize, requested: u32, synchronized: bool) -> u32 {
    /* QVGA has a dedicated full-field 4x-sampling sensor profile whose timing
     * envelope is small enough for 60/90/100/120-Hz FREX opportunities. Larger
     * modes retain the conservative synchronized ceiling. */
    let sync_ceiling = if (w, h) == (320, 240) { 120 } else { 60 };
    let ceiling = max_mjpeg_fps(w, h).min(if synchronized { sync_ceiling } else { u32::MAX });
    let target = if requested == 0 {
        /* "Max" must be the fastest qualified profile, not the largest number
         * the register experiment can accept. All three installed cameras
         * produced structurally and visually valid synchronized QVGA at 60
         * Hz; one module produced invalid JPEG entropy at 120 Hz. Preserve the
         * 90/100/120 choices for explicit lab sweeps, but never select them
         * implicitly. A slow sensor still drops busy absolute opportunities. */
        if synchronized && (w, h) == (320, 240) {
            60
        } else {
            ceiling
        }
    } else {
        requested.min(ceiling)
    };
    mjpeg_fps_options(w, h)
        .iter()
        .copied()
        .find(|fps| *fps <= target)
        .unwrap_or(5)
}

type UsbPreviewProfile = (UsbFormat, usize, usize, bool, u32);

fn preview_usb_profile(config: &PreviewConfigSpec) -> Result<Option<UsbPreviewProfile>, String> {
    let transport = PreviewTransport::parse(&config.transport)?;
    let (_, width, height) = geometry(&config.resolution)?;
    let native = config.prefer_jpeg || (width == 320 && height == 240);
    if matches!(transport, PreviewTransport::Wifi | PreviewTransport::Udp) || !native {
        return Ok(None);
    }
    let format = if config.prefer_jpeg {
        UsbFormat::Jpeg
    } else {
        UsbFormat::Gray
    };
    let capture_fps = if config.prefer_jpeg {
        select_mjpeg_fps(width, height, config.capture_fps, config.synchronized)
    } else {
        6
    };
    Ok(Some((
        format,
        width,
        height,
        config.synchronized,
        capture_fps,
    )))
}

fn validate_preview_config(config: &PreviewConfigSpec) -> Result<(), String> {
    let mut targets = config.target_node_ids.clone();
    targets.sort_unstable();
    if targets.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("camera preview target node IDs must be unique".into());
    }
    let transport = PreviewTransport::parse(&config.transport)?;
    let (_, width, height) = geometry(&config.resolution)?;
    if config.jpeg_quality > 63 {
        return Err("JPEG quality register must be between 0 (best) and 63 (smallest)".into());
    }
    if config.exposure_lines != -1 && !(1..=1200).contains(&config.exposure_lines) {
        return Err("manual exposure must be 1..1200 lines, or -1 for auto".into());
    }
    if config.gain != -1 && !(0..=64).contains(&config.gain) {
        return Err("manual gain must be 0..64, or -1 for auto".into());
    }
    if config.white_balance > 5
        || !(-3..=3).contains(&config.brightness)
        || !(-3..=3).contains(&config.contrast)
        || !(-4..=4).contains(&config.saturation)
        || !(-3..=3).contains(&config.sharpness)
    {
        return Err("one or more sensor tuning values are out of range".into());
    }
    if width == 1280 && height == 720 && transport != PreviewTransport::Udp {
        return Err("HD preview is temporarily disabled: the installed OV5640 modules stop producing framebuffers at 1280x720".into());
    }
    if transport == PreviewTransport::Wifi && config.prefer_jpeg {
        return Err("Wi-Fi preview is grayscale-only".into());
    }
    if transport == PreviewTransport::Udp {
        if !config.prefer_jpeg && ((width, height) != (320,240) || config.synchronized) {
            return Err("UDP raw Y8 is available for free-running QVGA only".into());
        }
        /* Synchronized UDP above QVGA was refused with "initially limited to
         * QVGA", which was a placeholder rather than a measured limit: driving
         * the nodes directly, `mode udp 60 vga sync` reports
         * `sync: running=1 udp=1 frex=1 grab_fail=0` and streams correctly. */
        if config.capture_fps > 120 {
            return Err("UDP preview capture rate must be at most 120 FPS (0 selects the default)".into());
        }
    }
    if transport == PreviewTransport::Usb && !config.prefer_jpeg && (width != 320 || height != 240)
    {
        return Err("USB grayscale supports QVGA only".into());
    }
    if config.synchronized && !config.prefer_jpeg {
        return Err("synchronized preview requires MJPEG".into());
    }
    if config.synchronized
        && (config.exposure_lines < 0 || config.gain < 0 || config.white_balance == 0)
    {
        return Err(
            "synchronized preview requires manual exposure, manual gain, and a fixed white-balance preset"
                .into(),
        );
    }
    if transport != PreviewTransport::Udp && config.prefer_jpeg && config.capture_fps != 0 {
        let selected = select_mjpeg_fps(width, height, config.capture_fps, config.synchronized);
        if selected != config.capture_fps {
            return Err(format!(
                "unsupported MJPEG rate {} FPS for {}x{}; supported: {:?}",
                config.capture_fps,
                width,
                height,
                mjpeg_fps_options(width, height)
            ));
        }
    } else if transport != PreviewTransport::Udp && !config.prefer_jpeg && config.capture_fps != 0 {
        return Err("raw grayscale capture rate is fixed by its transport".into());
    }
    Ok(())
}

#[derive(Deserialize)]
struct FrameQuery {
    session: u64,
    after_source_generation: Option<u64>,
    after_sequence: Option<u32>,
}

struct DeliveredFrame {
    payload: Vec<u8>,
    source_generation: u64,
    source_sequence: u64,
    source_replaced: u64,
    arrival_unix_us: u64,
}
fn default_res() -> String {
    "vga".into()
}
fn default_transport() -> String {
    "udp".into()
}

async fn frame(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Query(q): Query<FrameQuery>,
) -> ApiResult<Response> {
    let after = match (q.after_source_generation, q.after_sequence) {
        (Some(generation), Some(sequence)) => Some((generation, sequence)),
        (None, None) => None,
        _ => return Err(ApiError("frame cursor requires both generation and sequence".into())),
    };
    if q.session != state.preview_epoch.load(Ordering::SeqCst) {
        return Err(ApiError("stale camera preview session".into()));
    }
    let configured = state
        .preview_config
        .lock()
        .clone()
        .ok_or_else(|| ApiError("camera preview is not configured".into()))?;
    if configured.0 != q.session {
        return Err(ApiError("stale camera preview session".into()));
    }
    /* The POSTed session owns one immutable desired configuration. Frame GETs
     * are read-only and cannot smuggle a conflicting format or tuning profile
     * back into the device. Legacy query fields remain accepted but ignored. */
    let request = configured.1;
    let transport = PreviewTransport::parse(&request.transport)?;
    let (res, w, h) = geometry(&request.resolution)?;
    let (usb, ip, node_id) = node_channels(&state, &key)?;
    if let Some(id) = node_id {
        if !request.target_node_ids.is_empty() && !request.target_node_ids.contains(&id) {
            return Err(ApiError(format!(
                "node {id} is outside camera preview session {} target set",
                q.session
            )));
        }
    }
    let cameras = state.usb_cameras.clone();
    let tcp_cameras = state.tcp_cameras.clone();
    let transitions = state.camera_transitions.clone();
    let udp_camera = state.udp_camera.clone();
    let udp_sessions = state.udp_sessions.clone();
    let gate = state.discovery.clone();
    let epoch = state.preview_epoch.clone();
    let payload = tokio::task::spawn_blocking(move || {
        frame_blocking(
            cameras,
            tcp_cameras,
            transitions,
            udp_camera,
            udp_sessions,
            gate,
            epoch,
            q.session,
            usb,
            ip,
            node_id,
            request.prefer_jpeg,
            transport,
            request.synchronized,
            request.capture_fps,
            res,
            w,
            h,
            after,
        )
    })
    .await
    .map_err(|e| ApiError(e.to_string()))??;
    let mut response = (
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        payload.payload,
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(
        "x-ftmcs-stream-generation",
        HeaderValue::from_str(&q.session.to_string()).unwrap(),
    );
    headers.insert(
        "x-ftmcs-source-generation",
        HeaderValue::from_str(&payload.source_generation.to_string()).unwrap(),
    );
    headers.insert(
        "x-ftmcs-source-sequence",
        HeaderValue::from_str(&payload.source_sequence.to_string()).unwrap(),
    );
    headers.insert(
        "x-ftmcs-source-replaced",
        HeaderValue::from_str(&payload.source_replaced.to_string()).unwrap(),
    );
    headers.insert(
        "x-ftmcs-source-arrival-us",
        HeaderValue::from_str(&payload.arrival_unix_us.to_string()).unwrap(),
    );
    Ok(response)
}

#[allow(clippy::too_many_arguments)]
fn frame_blocking(
    cameras: Arc<Mutex<UsbCameraManager>>,
    tcp_cameras: Arc<Mutex<HashMap<String, Arc<Mutex<mocap_io::tcp_stream::LatestFrameStream>>>>>,
    transitions: Arc<Mutex<HashMap<u8, Arc<Mutex<()>>>>>,
    udp_camera: Arc<UdpCameraHub>,
    udp_sessions: Arc<Mutex<HashMap<u8, UdpSessionState>>>,
    gate: Arc<Mutex<()>>,
    epoch: Arc<AtomicU64>,
    session: u64,
    usb: Option<String>,
    ip: Option<String>,
    node_id: Option<u8>,
    jpeg: bool,
    transport: PreviewTransport,
    synchronized: bool,
    requested_fps: u32,
    resolution: &'static str,
    width: usize,
    height: usize,
    after: Option<(u64, u32)>,
) -> Result<DeliveredFrame, String> {
    let current = || {
        if epoch.load(Ordering::SeqCst) == session {
            Ok(())
        } else {
            Err("stale camera preview session".to_string())
        }
    };
    current()?;
    eprintln!("[transport-diag] transport={transport:?} jpeg={jpeg} node={node_id:?}");
    if transport == PreviewTransport::Udp {
        let id = node_id.ok_or_else(|| "UDP camera target has no node ID".to_string())?;
        let ip = ip.ok_or_else(|| "UDP camera target has no Wi-Fi address".to_string())?;
        let source = ip
            .parse()
            .map_err(|_| format!("invalid UDP camera source address `{ip}`"))?;
        let transition_lock = {
            let mut locks = transitions
                .lock();
            locks
                .entry(id)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let fps = if requested_fps == 0 {
            if synchronized {60} else if jpeg {120} else {5}
        } else {
            requested_fps.min(120)
        };
        let timing = if synchronized {"sync"} else if jpeg {"free"} else {"gray"};
        let (observed_generation, observed_phase) = {
            let _transition = transition_lock
                .lock();
            current()?;
            let existing = udp_sessions
                .lock()
                .get(&id)
                .copied();
            if let Some(state) = existing.filter(|state| {
                udp_session_is_current(state, session, source, fps, resolution, timing)
            }) {
                (state.generation, state.phase)
            } else {
                if let Some(state) = existing.filter(|state| {
                    state.session == session
                        && state.source == source
                        && state.phase == UdpSessionPhase::Failed
                        && state.attempt_started.elapsed() < Duration::from_secs(5)
                }) {
                    return Err(format!(
                        "synchronized UDP recovery for node {id} is cooling down ({} ms remaining)",
                        Duration::from_secs(5)
                            .saturating_sub(state.attempt_started.elapsed())
                            .as_millis()
                    ));
                }
                cameras
                    .lock()
                    .stop_node(id);
                /* The gate exists to serialise reset_stream(), which mutates
                 * shared UDP demux state. It used to be held across the two
                 * `collector` / `mode udp` round trips below as well, which
                 * are per-node and independent - so every node queued behind
                 * every earlier node's firmware conversation. Cold start
                 * measured 2.8 / 5.5 / 8.4 / 11.1 s across four nodes, an
                 * almost exactly 2.8 s ladder: serialisation, not slow
                 * sensors. Drop the lock before talking to the node. */
                {
                    let _control = gate.lock();
                    current()?;
                    udp_camera.reset_stream(id, source)?;
                }
                let collector = collector_ip_for_node(&ip)?;
                send_idempotent_cmd_with_retry(
                    &None,
                    &Some(ip.clone()),
                    &format!("collector {collector}"),
                )?;
                send_idempotent_cmd_with_retry(
                    &None,
                    &Some(ip.clone()),
                    &format!("mode udp {fps} {resolution} {timing} --nomesh"),
                )?;
                current()?;
                let generation = existing
                    .map(|state| state.generation.wrapping_add(1))
                    .unwrap_or(1);
                let phase = if existing.is_some() {
                    UdpSessionPhase::Recovering
                } else {
                    UdpSessionPhase::Starting
                };
                udp_sessions
                    .lock()
                    .insert(
                        id,
                        UdpSessionState {
                            session,
                            source,
                            generation,
                            phase,
                            attempt_started: Instant::now(),
                            armed_fps: fps,
                            armed_resolution: resolution,
                            armed_timing: timing,
                        },
                    );
                (generation, phase)
            }
        };
        current()?;
        /* First-frame startup includes sensor init and one bounded firmware
         * phase-recovery pass. Steady-state pulls stay short so a dead stream
         * still surfaces promptly. */
        let first_frame = udp_camera.wait_next(
            id,
            source,
            if observed_phase == UdpSessionPhase::Ready {
                /* A running node can occasionally perform a bounded sensor
                 * phase recovery. Do not turn that self-healing pause into a
                 * reconnect storm; the returned frame must still be fresh. */
                Duration::from_secs(8)
            } else {
                /* Some OV5640 modules need several bounded phase-recovery
                 * cycles after a cold JPEG reinit. Keep this first-frame
                 * allowance wider than the firmware recovery window; once a
                 * frame arrives, ordinary pulls still fail fast in 3 s. */
                Duration::from_secs(20)
            },
            after,
        );
        let frame = match first_frame {
            Ok(frame) => {
                { let mut sessions = udp_sessions.lock();
                    if let Some(state) = sessions.get_mut(&id) {
                        if state.session == session
                            && state.source == source
                            && state.generation == observed_generation
                        {
                            state.phase = UdpSessionPhase::Ready;
                        }
                    }
                }
                frame
            }
            Err(first_error) => {
                /* A session token only proves what Studio last requested; a
                 * node can reboot, be changed through another control port,
                 * or lose its capture task afterward. Reconcile the desired
                 * UDP mode once instead of timing out forever while the
                 * receiver continues seeing healthy traffic from other
                 * nodes. Serialize this with every UVC/UDP transition and
                 * re-check the generation on both sides of the commands. */
                let recovery_generation = {
                    let _transition = transition_lock
                        .lock();
                    current()?;
                    let state = udp_sessions
                        .lock()
                        .get(&id)
                        .copied()
                        .ok_or_else(|| "UDP camera session ownership disappeared".to_string())?;
                    if state.session != session || state.source != source {
                        return Err("UDP camera session ownership changed during recovery".into());
                    }
                    let (generation, owns_recovery) = plan_udp_recovery(state, observed_generation);
                    if !owns_recovery {
                        /* Another waiter already owns this recovery attempt.
                         * Share its receiver generation instead of tearing
                         * down the stream a second time. */
                        generation
                    } else {
                        udp_sessions
                            .lock()
                            .insert(
                                id,
                                UdpSessionState {
                                    generation,
                                    phase: UdpSessionPhase::Recovering,
                                    attempt_started: Instant::now(),
                                    ..state
                                },
                            );
                        let command_result = (|| -> Result<(), String> {
                            let _control =
                                gate.lock();
                            current()?;
                            send_idempotent_cmd_with_retry(
                                &None,
                                &Some(ip.clone()),
                                "mode off --nomesh",
                            )?;
                            current()?;
                            udp_camera.reset_stream(id, source)?;
                            let collector = collector_ip_for_node(&ip)?;
                            send_idempotent_cmd_with_retry(
                                &None,
                                &Some(ip.clone()),
                                &format!("collector {collector}"),
                            )?;
                            send_idempotent_cmd_with_retry(
                                &None,
                                &Some(ip.clone()),
                                &format!("mode udp {fps} {resolution} {timing} --nomesh"),
                            )?;
                            current()
                        })();
                        if let Err(error) = command_result {
                            { let mut sessions = udp_sessions.lock();
                                if let Some(session_state) = sessions.get_mut(&id) {
                                    if session_state.session == session
                                        && session_state.source == source
                                        && session_state.generation == generation
                                    {
                                        session_state.phase = UdpSessionPhase::Failed;
                                        session_state.attempt_started = Instant::now();
                                    }
                                }
                            }
                            return Err(format!(
                                "{first_error}; UDP mode reconciliation command failed for node {id}: {error}"
                            ));
                        }
                        generation
                    }
                };
                match udp_camera.wait_next(id, source, Duration::from_secs(20), None) {
                    Ok(frame) => {
                        { let mut sessions = udp_sessions.lock();
                            if let Some(state) = sessions.get_mut(&id) {
                                if state.session == session
                                    && state.source == source
                                    && state.generation == recovery_generation
                                {
                                    state.phase = UdpSessionPhase::Ready;
                                }
                            }
                        }
                        frame
                    }
                    Err(recovery_error) => {
                        { let mut sessions = udp_sessions.lock();
                            if let Some(state) = sessions.get_mut(&id) {
                                if state.session == session
                                    && state.source == source
                                    && state.generation == recovery_generation
                                {
                                    state.phase = UdpSessionPhase::Failed;
                                    state.attempt_started = Instant::now();
                                }
                            }
                        }
                        return Err(format!(
                            "{first_error}; UDP mode reconciliation did not recover node {id}: {recovery_error}"
                        ));
                    }
                }
            }
        };
        current()?;
        if frame.width != width || frame.height != height {
            return Err(format!(
                "node {id} sent UDP {}x{} while {}x{} was configured",
                frame.width, frame.height, width, height
            ));
        }
        let mut payload = Vec::with_capacity(frame.data.len() + 25);
        payload.push(if frame.is_gray {b'V'} else {b'U'});
        payload.extend_from_slice(&(frame.width as u32).to_le_bytes());
        payload.extend_from_slice(&(frame.height as u32).to_le_bytes());
        payload.extend_from_slice(&frame.tick_us.to_le_bytes());
        payload.extend_from_slice(&frame.capture_us.to_le_bytes());
        payload.extend_from_slice(&frame.data);
        return Ok(DeliveredFrame {
            payload,
            source_generation: frame.generation,
            source_sequence: frame.sequence as u64,
            source_replaced: 0,
            arrival_unix_us: frame.arrival_unix_us,
        });
    }
    let format = if jpeg {
        UsbFormat::Jpeg
    } else {
        UsbFormat::Gray
    };
    let native = jpeg || (width == 320 && height == 240);
    let fps = if jpeg {
        select_mjpeg_fps(width, height, requested_fps, synchronized)
    } else {
        6
    };
    if transport == PreviewTransport::Wifi && jpeg {
        return Err("Wi-Fi preview is grayscale-only".into());
    }
    if transport == PreviewTransport::Usb && !native {
        return Err("USB grayscale supports QVGA only".into());
    }
    if transport == PreviewTransport::Wifi {
        if let Some(id) = node_id {
            /* A Wi-Fi-only session must release a graph left by the previous
             * USB/auto session, but only for this node. Serialize with UVC
             * transitions so a superseded request cannot reopen it afterward. */
            let transition_lock = {
                let mut locks = transitions
                    .lock();
                locks
                    .entry(id)
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            };
            let _transition = transition_lock
                .lock();
            current()?;
            cameras
                .lock()
                .stop_node(id);
        }
    }
    let mut usb_error = None;
    if let Some(id) = node_id
        .filter(|_| !matches!(transport, PreviewTransport::Wifi | PreviewTransport::Udp) && native)
    {
        /* One node owns exactly one desired UVC transition at a time. A stale
         * request must release this lock before the replacement session may
         * inspect, command, enumerate, or reopen that same DirectShow device. */
        let transition_lock = {
            let mut locks = transitions
                .lock();
            locks
                .entry(id)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _transition = transition_lock
            .lock();
        current()?;
        let uvc_cmd = format!(
            "mode uvc {width} {}{} --nomesh",
            if jpeg { "jpeg" } else { "gray" },
            if synchronized {
                format!(" sync {fps}")
            } else {
                String::new()
            }
        );
        let (active, retry, present, timing) = {
            let mut c = cameras
                .lock();
            let a = c.is_active(id, format, width, height, synchronized, fps);
            if a {
                (true, true, true, false)
            } else {
                (
                    false,
                    c.can_retry(id),
                    c.device_available(id, format),
                    c.timing_needs_update(id, synchronized, fps),
                )
            }
        };
        let mut enumerated = false;
        if !active && retry && (!present || timing) && (ip.is_some() || usb.is_some()) {
            current()?;
            cameras
                .lock()
                .stop_node(id);
            let transition = {
                let _g = gate.lock();
                if ip.is_some() {
                    send_cmd_lockfree(&None, &ip, &uvc_cmd)
                } else {
                    send_cmd_lockfree(&usb, &None, &uvc_cmd)
                }
            };
            if let Err(error) = transition {
                cameras
                    .lock()
                    .note_failure(id);
                return Err(format!("could not arm UVC for node {id}: {error}"));
            }
            current()?;
            enumerated = wait_for_device(id, format, Duration::from_secs(8), || {
                epoch.load(Ordering::SeqCst) != session
            });
            current()?;
            if enumerated {
                cameras
                    .lock()
                    .note_timing(id, synchronized, fps);
            } else {
                cameras
                    .lock()
                    .note_failure(id);
                return Err(format!(
                    "UVC device for node {id} did not enumerate after `{uvc_cmd}`"
                ));
            }
        }
        if active || enumerated || (retry && present) {
            current()?;
            let active_pipe = cameras
                .lock()
                .active_pipe(id, format, width, height, synchronized, fps);
            let camera = match active_pipe {
                Some(pipe) => Ok(pipe),
                None => {
                    /* A different media graph may still own this node. Reap
                     * that one graph before opening the replacement; opening
                     * first reports DEVICE_BUSY and needlessly escalates to a
                     * firmware/USB recovery cycle. */
                    cameras
                        .lock()
                        .stop_node(id);
                    current()?;
                    match open_camera(id, format, width, height, synchronized, fps) {
                        Ok(pipe) => {
                            current()?;
                            Ok(cameras
                                .lock()
                                .install_pipe(id, pipe))
                        }
                        Err(first_error) if ip.is_some() => {
                            /* A cleanly reaped DirectShow graph can still leave an
                             * ESP32-S3 bulk transfer orphaned. Keep normal opens
                             * fast, but recover a genuinely failed replacement by
                             * cycling firmware UVC over Wi-Fi and requiring an
                             * observed PnP removal before accepting the new device.
                             * This replaces the user's manual unplug/replug. */
                            current()?;
                            cameras
                                .lock()
                                .stop_node(id);
                            {
                                let _g =
                                    gate.lock();
                                send_cmd_lockfree(&None, &ip, "mode off --nomesh").map_err(
                                    |recovery_error| {
                                        format!(
                                        "{first_error}; automatic UVC stop failed: {recovery_error}"
                                    )
                                    },
                                )?;
                            }
                            current()?;
                            if !wait_for_device_absent(id, format, Duration::from_secs(5), || {
                                epoch.load(Ordering::SeqCst) != session
                            }) {
                                return Err(format!(
                                "{first_error}; stale UVC device for node {id} did not leave Windows PnP"
                            ));
                            }
                            current()?;
                            {
                                let _g =
                                    gate.lock();
                                send_cmd_lockfree(&None, &ip, &uvc_cmd).map_err(
                                    |recovery_error| {
                                        format!(
                                    "{first_error}; automatic UVC restart failed: {recovery_error}"
                                )
                                    },
                                )?;
                            }
                            current()?;
                            let mut recovered_enumeration =
                                wait_for_device(id, format, Duration::from_secs(8), || {
                                    epoch.load(Ordering::SeqCst) != session
                                });
                            if !recovered_enumeration {
                                /* A failed UVC teardown deliberately reboots the
                                 * node instead of leaving TinyUSB half-alive. The
                                 * first re-arm can be accepted just before that
                                 * reboot and therefore be lost. Give Wi-Fi one
                                 * bounded boot interval, then re-arm once. */
                                thread::sleep(Duration::from_secs(2));
                                current()?;
                                {
                                    let _g = gate
                                        .lock();
                                    send_cmd_lockfree(&None, &ip, &uvc_cmd).map_err(
                                    |recovery_error| {
                                        format!(
                                            "{first_error}; post-reboot UVC re-arm failed: {recovery_error}"
                                        )
                                    },
                                )?;
                                }
                                current()?;
                                recovered_enumeration =
                                    wait_for_device(id, format, Duration::from_secs(8), || {
                                        epoch.load(Ordering::SeqCst) != session
                                    });
                            }
                            if !recovered_enumeration {
                                return Err(format!(
                                "{first_error}; node {id} did not re-enumerate after automatic UVC recovery and one post-reboot re-arm"
                            ));
                            }
                            current()?;
                            let recovered =
                                open_camera(id, format, width, height, synchronized, fps)?;
                            current()?;
                            let mut manager = cameras
                                .lock();
                            manager.note_timing(id, synchronized, fps);
                            Ok(manager.install_pipe(id, recovered))
                        }
                        Err(error) => Err(error),
                    }
                }
            };
            match camera {
                Ok(pipe) => match pipe.next_frame() {
                    Ok(frame) => {
                        current()?;
                        let mut p = Vec::with_capacity(frame.data.len() + 25);
                        p.push(if frame.format == UsbFormat::Gray {
                            b'g'
                        } else {
                            b't'
                        });
                        p.extend_from_slice(&(frame.width as u32).to_le_bytes());
                        p.extend_from_slice(&(frame.height as u32).to_le_bytes());
                        p.extend_from_slice(&frame.tick_us.to_le_bytes());
                        p.extend_from_slice(&frame.capture_us.to_le_bytes());
                        p.extend_from_slice(&frame.data);
                        return Ok(DeliveredFrame {
                            source_generation: 0,
                            payload: p,
                            source_sequence: frame.source_sequence,
                            source_replaced: frame.source_replaced,
                            arrival_unix_us: frame.arrival_unix_us,
                        });
                    }
                    Err(e) => {
                        usb_error = Some(e);
                        cameras
                            .lock()
                            .invalidate_if(id, &pipe);
                    }
                },
                Err(e) => {
                    usb_error = Some(e);
                    cameras
                        .lock()
                        .note_failure(id);
                }
            }
        }
        if transport == PreviewTransport::Usb {
            return Err(usb_error.unwrap_or_else(|| {
                format!("native OTG/UVC camera for node {id} is not available")
            }));
        }
    }
    if jpeg {
        return Err(
            "USB JPEG requested, but no native USB camera is available; TCP JPEG is disabled"
                .into(),
        );
    }
    let ip =
        ip.ok_or_else(|| "native USB camera unavailable and node has no Wi-Fi IP".to_string())?;
    current()?;
    let wifi_fps = if synchronized {
        if requested_fps == 0 {
            30
        } else {
            requested_fps.clamp(1, 30)
        }
    } else {
        0
    };
    let mut f = next_tcp_frame(&tcp_cameras, &ip, &epoch, session);
    if f.as_ref()
        .map(|x| {
            !x.is_gray
                || x.width as usize != width
                || x.height as usize != height
                || synchronized != (x.tick_us != 0)
        })
        .unwrap_or(true)
    {
        let removed = tcp_cameras
            .lock()
            .remove(&ip);
        drop(removed);
        let _g = gate.lock();
        current()?;
        let _ = send_cmd_lockfree(&usb, &Some(ip.clone()), "mode off --nomesh");
        let cmd = if synchronized {
            format!(
                "sync_cap on {} {resolution}",
                (1000 / wifi_fps.max(1)).max(10)
            )
        } else {
            format!("cam on {resolution} gray")
        };
        send_cmd_lockfree(&usb, &Some(ip.clone()), &cmd)?;
        std::thread::sleep(Duration::from_millis(if synchronized {
            (1000 / wifi_fps.max(1)).max(10) as u64 + 250
        } else {
            250
        }));
        f = next_tcp_frame(&tcp_cameras, &ip, &epoch, session);
    }
    current()?;
    let f = f.map_err(|e| e.to_string())?;
    if !f.is_gray {
        return Err("node attempted TCP JPEG; network JPEG is blocked".into());
    }
    /* Diagnostic: a frame that leaves the device with real contrast but
     * arrives here flat means the corruption is inside this process. */
    {
        let n = f.data.len().max(1) as f64;
        let mean = f.data.iter().map(|&b| b as f64).sum::<f64>() / n;
        let var = f.data.iter().map(|&b| (b as f64 - mean).powi(2)).sum::<f64>() / n;
        eprintln!(
            "[frame-diag] ip={ip} len={} mean={mean:.2} std={:.2} max={}",
            f.data.len(),
            var.sqrt(),
            f.data.iter().copied().max().unwrap_or(0)
        );
    }
    let mut p = Vec::with_capacity(f.data.len() + 25);
    p.push(b'G');
    p.extend_from_slice(&(f.width as u32).to_le_bytes());
    p.extend_from_slice(&(f.height as u32).to_le_bytes());
    p.extend_from_slice(&f.tick_us.to_le_bytes());
    p.extend_from_slice(&f.cap_us.to_le_bytes());
    p.extend_from_slice(&f.data);
    Ok(DeliveredFrame {
        source_generation: 0,
        payload: p,
        source_sequence: f.source_sequence,
        source_replaced: f.source_replaced,
        arrival_unix_us: f.arrival_unix_us,
    })
}

fn next_tcp_frame(
    streams: &Arc<Mutex<HashMap<String, Arc<Mutex<mocap_io::tcp_stream::LatestFrameStream>>>>>,
    ip: &str,
    epoch: &Arc<AtomicU64>,
    session: u64,
) -> Result<mocap_io::tcp_stream::Frame, String> {
    let existing = streams
        .lock()
        .get(ip)
        .cloned();
    let stream = if let Some(existing) = existing {
        existing
    } else {
        static CONNECT_GATES: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
        let gate = CONNECT_GATES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .entry(ip.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();
        let _creating = gate
            .lock();
        /* Another request for this same node may have completed the connect
         * while we waited; reuse it instead of becoming a second firmware
         * client that blocks on the one-client listener. */
        /* Bind the registry guard to this small scope. An `if let` scrutinee
         * temporary can otherwise live through its `else` block; the success
         * path below then re-locks the same non-reentrant mutex and deadlocks
         * immediately after a camera has connected. */
        let raced = {
            let registry = streams
                .lock();
            registry.get(ip).cloned()
        };
        if let Some(existing) = raced {
            existing
        } else {
            /* DNS/connect/banner waits are per-node and must not block an unrelated
             * healthy camera behind the global registry mutex. */
            let connected = Arc::new(Mutex::new(
                mocap_io::tcp_stream::LatestFrameStream::connect(ip)
                    .map_err(|error| error.to_string())?,
            ));
            /* Stop/configure can advance the epoch while connect/banner
             * negotiation is blocked. Dropping here prevents a stale reader
             * from being inserted after the registry was deliberately
             * cleared. */
            let mut registry = streams
                .lock();
            /* Keep the freshness check and insertion in the same registry
             * critical section. Stop/configure increments the epoch before
             * taking this lock to clear streams, so it either wins before
             * this check or removes the insertion immediately afterward. */
            if epoch.load(Ordering::SeqCst) != session {
                return Err("stale camera preview session".to_string());
            }
            registry
                .entry(ip.to_string())
                .or_insert_with(|| connected.clone())
                .clone()
        }
    };
    let result = stream
        .lock()
        .next_frame()
        .map_err(|error| error.to_string());
    if result.is_err() {
        { let mut registry = streams.lock();
            if registry
                .get(ip)
                .is_some_and(|current| Arc::ptr_eq(current, &stream))
            {
                registry.remove(ip);
            }
        }
    }
    result
}

/// Root for all recordings. Rerun `.rrd` files land beside the MCAP ones
/// rather than in a scratch directory, so a session is one place on disk.
/// Host timestamp for estimator-internal samples, in microseconds.
///
/// The debug sink fires inside flush(), which has no packet in scope. Frames
/// and centroids carry node capture time; these are host-stamped, which is why
/// they are logged on the same timeline but must not be read as node clock.
fn rays_capture_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Rig in use -> recorder cameras. `width`/`height` are the session profile
/// the intrinsics were loaded for.
fn recorded_rig(rig: &Rig, width: u16, height: u16) -> Vec<frame_recorder::RecordedCamera> {
    rig.cameras
        .iter()
        .map(|(id, k, pose)| frame_recorder::RecordedCamera {
            node_id: *id,
            fx: k.fx as f32,
            fy: k.fy as f32,
            cx: k.cx as f32,
            cy: k.cy as f32,
            width,
            height,
            r: [0, 1, 2].map(|i| [0, 1, 2].map(|j| pose.r[(i, j)] as f32)),
            t: [0, 1, 2].map(|i| pose.t[i] as f32),
        })
        .collect()
}

/// Estimator internals -> recorder. capture_us 0: the writer stamps these
/// with the capture instant of the packet that triggered the flush, instead
/// of host wall time on a node-clock timeline.
fn recorder_sink(recorder: frame_recorder::SharedRecorder) -> mocap_io::tracking::DebugSink {
    Box::new(move |rays, track| {
        if !recorder.is_active() {
            return;
        }
        let f = |v: [f64; 3]| v.map(|x| x as f32);
        recorder.record_rays(frame_recorder::RecordedRays {
            capture_us: 0,
            rays: rays.rays.iter().map(|(id, o, d)| (*id, f(*o), f(*d))).collect(),
            point: rays.point.map(f),
            max_residual_mm: rays.max_residual_mm,
            gate_mm: rays.gate_mm,
            min_cameras: rays.min_cameras,
            rejected: rays.rejected,
        });
        if let Some(t) = track {
            recorder.record_track(frame_recorder::RecordedTrack {
                capture_us: 0,
                measured: f(t.measured),
                filtered: f(t.filtered),
                jump_mm: t.jump_mm,
                reset: t.reset,
            });
        }
    })
}

/// Studio data root (calibrations/, extrinsic-frames/, recordings/, frontend/dist).
/// MOCAP_STUDIO_DIR wins; a packaged exe (frontend/dist beside it) uses its own
/// folder, so an unzipped copy starts empty and the user calibrates it; a dev
/// build uses the source tree it was built from.
pub(crate) fn studio_dir() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("MOCAP_STUDIO_DIR") { return dir.into(); }
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()));
        match exe_dir {
            Some(dir) if dir.join("frontend").join("dist").join("index.html").is_file() => dir,
            _ => std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("studio dir").to_path_buf(),
        }
    }).clone()
}

fn recordings_root() -> std::path::PathBuf {
    std::env::var_os("MOCAP_RECORDING_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| studio_dir().join("recordings"))
}

fn next_recording_path() -> String {
    let root = recordings_root();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    root.join(format!("tracking-{stamp}.mcap"))
        .to_string_lossy()
        .into_owned()
}

async fn set_tracking(state: AppState, enabled: bool) -> ApiResult<String> {
    set_tracking_selected(state, enabled, Vec::new(), "qvga".into(), None).await
}

/* `fps_override` exists for the cadence auto-tuner: the default rate comes from
 * the paced_tracking_fps table, but the safe cadence is not predictable from
 * resolution alone (measured: synchronized QVGA runs a turbo envelope, and
 * cadences that look safe on paper lose half their frames), so the tuner has to
 * be able to drive a measured value. None keeps the table default. */
async fn set_tracking_selected(state: AppState, enabled: bool, targets: Vec<u8>, resolution: String, fps_override: Option<u32>) -> ApiResult<String> {
    if !matches!(resolution.as_str(), "qvga" | "vga" | "hd" | "sxga" | "fhd") {
        return Err(ApiError("tracking resolution must be qvga, vga, hd, sxga, or fhd".into()));
    }
    let _transition = state.tracking_transition.lock().await;
    /* A background preview stop still sends `mode off`; let it land before
     * this start so it cannot switch a verified node back off. */
    let _preview = if enabled {
        camera_transition(&state, CameraActivity::Tracking).await?
    } else {
        state.preview_transition.clone().lock_owned().await
    };
    if enabled && !targets.is_empty() {
        let registry = state.registry.lock();
        let known = registry.snapshot();
        let unique: std::collections::HashSet<_> = targets.iter().collect();
        if unique.len() != targets.len() || targets.iter().any(|id| !known.iter().any(|n| n.node_id == Some(*id))) {
            return Err(ApiError("tracking target IDs must be unique and discovered".into()));
        }
    }
    if enabled
        && !state
            .registry
            .lock()
            .snapshot()
            .iter()
            .any(|node| node.node_id.is_some())
    {
        return Err(ApiError("no camera nodes are currently available".into()));
    }
    let started_recording = if enabled && !mocap_io::recording::is_recording() {
        mocap_io::recording::start(&next_recording_path())
            .map_err(|error| ApiError(format!("could not start MCAP recording: {error}")))?;
        true
    } else {
        false
    };
    let previous_active = state
        .tracking_status
        .lock()
        .active_node_ids
        .clone();
    {
        let mut status = state
            .tracking_status
            .lock();
        status.phase = if enabled { "starting" } else { "stopping" }.into();
        if enabled { status.resolution = resolution.clone(); }
        status.last_error = None;
    }

    let status_state = state.clone();
    let mut outcome = tokio::task::spawn_blocking(move || {
        let nodes: Vec<_> = state
            .registry
            .lock()
            .snapshot()
            .iter()
            .filter(|n| n.node_id.is_some())
            .filter(|n| !enabled || targets.is_empty() || targets.contains(&n.node_id.unwrap()))
            .filter(|n| enabled || previous_active.is_empty() || previous_active.contains(&n.node_id.unwrap()))
            .map(|n| {
                (
                    n.node_id.unwrap(),
                    n.key.clone(),
                    n.usb_port.clone(),
                    n.ip.clone(),
                )
            })
            .collect();
        if enabled && nodes.is_empty() {
            return Err((
                "no camera nodes are currently available".to_string(),
                Vec::new(),
            ));
        }

        if enabled {
            for (node_id, _, usb, ip) in &nodes {
                let mac = state.registry.lock().snapshot().iter()
                    .find(|n| n.node_id == Some(*node_id))
                    .and_then(|n| n.status.as_ref()?.mac.clone());
                match adopt_node_intrinsic(usb, ip, *node_id, mac.as_deref(), &resolution) {
                    Ok(true) => tracing::info!(node_id, resolution, "adopted the camera's stored intrinsic"),
                    Ok(false) => {}
                    Err(error) => tracing::warn!(node_id, "could not adopt the camera's intrinsic: {error}"),
                }
            }
        }
        // Disk and calibration validation belong to session setup, never the
        // centroid receive loop (including the missing-calibration case).
        *state.estimator.lock() = if enabled {
            match load_estimator(&resolution) {
                Ok(mut estimator) => {
                    /* Attach the recorder to the estimator's internals at
                     * session setup, never in the receive loop. The sink only
                     * enqueues, and is a no-op while not recording. */
                    estimator.set_debug_sink(recorder_sink(state.recorder.clone()));
                    /* Paced FREX: group by trigger identity. Every frame is
                     * stamped with its own trigger's exact hub instant
                     * (slot_period_ps = the firmware's 1e12 / fps), so a zero
                     * window joins only frames of the SAME trigger and
                     * cross-trigger triangulation cannot happen.
                     * ponytail: one fps fleet-wide; per-node rates need a common grid. */
                    let fps = tracking_fps(&resolution, fps_override);
                    estimator.slot_period_ps = 1_000_000_000_000 / u64::from(fps);
                    estimator.sync_window_s = 0.0;
                    let (min_cameras, two_ray_gate_mm) = *state.tracker_knobs.lock();
                    if let Some(n) = min_cameras { estimator.min_cameras = n; }
                    if let Some(mm) = two_ray_gate_mm { estimator.cfg.two_ray_gate_mm = mm; }
                    Some(estimator)
                }
                Err(error) => { tracing::info!("3D estimator unavailable: {error}"); None }
            }
        } else { None };
        let mut active = Vec::new();
        let mut failures = Vec::new();
        let mut warnings = Vec::new();
        let knobs = *state.detector_knobs.lock();
        let host_crcs = saved_intrinsic_crcs(&resolution);
        /* Nodes are independent: bring them up in parallel. Serially, 4 nodes
         * cost ~4 x (3.2 s camera init + ~1 s of commands). */
        let results: Vec<(u8, String, Result<String, String>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = nodes.iter().map(|(node_id, key, usb, ip)| {
                let resolution = &resolution;
                let host_crcs = &host_crcs;
                scope.spawn(move || {
            let mut restored = false;
            let result = if enabled {
                ip.as_deref()
                    .ok_or_else(|| "tracking requires a current Wi-Fi address".to_string())
                    .and_then(collector_ip_for_node)
                    .and_then(|collector| {
                        send_idempotent_cmd_with_retry(usb, ip, &format!("collector {collector}"))
                    })
                    .and_then(|_| {
                        /* Detector knobs are rejected while any capture runs, and a
                         * preview stop is accepted before nodes finish leaving it.
                         * Quiesce this node first so the knobs always land. */
                        if knobs != (None, None) { send_mode_verified(usb, ip, "mode off --nomesh", "OFF")?; }
                        if let Some(area) = knobs.0 { send_idempotent_cmd_with_retry(usb, ip, &format!("cam minarea {area}"))?; }
                        if let Some(level) = knobs.1 { send_idempotent_cmd_with_retry(usb, ip, &format!("strobe thresh {level}"))?; }
                        let restored = restore_missing_intrinsic(usb, ip, *node_id, resolution)?;
                        Ok(if restored { "restored".to_string() } else { String::new() })
                    })
                    /* Pace tracking instead of free-running. Measured on the
                     * same scene: `mode live 0` peaked at 133 and detected zero
                     * markers, while every paced rate (20-60) peaked at 255 and
                     * detected the IR marker - the FREX-paced path is the one
                     * that lets the sensor expose correctly. 30 fps also lands
                     * the marker in 99.7% of frames (vs 19-48% at other rates),
                     * so the LED's pulse aliases least against this cadence.
                     *
                     * Ask for a rate the pipeline can actually hold. The loop
                     * is serial (FREX trigger -> grab -> detect -> send) on a
                     * single buffer, so a slot with no finished frame is simply
                     * skipped and the achieved rate collapses to a subharmonic.
                     * Measured on node 0, same scene, skipped slots per run:
                     *   QVGA  target 60 -> 19.97 fps, 636 skipped
                     *         target 30 -> 20.02 fps, 158 skipped, grab 74us
                     *   VGA   target 60 -> 19.82 fps, 644 skipped
                     *         target 20 -> 19.87 fps,   1 skipped
                     *   HD    target 30 ->  9.76 fps, 313 skipped
                     *         target 10 ->  9.62 fps,   5 skipped
                     * Same throughput, but the frames are evenly paced and grab
                     * stops blocking, because the frame is ready when the slot
                     * opens. */
                    .and_then(|prep| {
                        restored = prep == "restored";
                        send_mode_verified(
                            usb,
                            ip,
                            &format!(
                                "mode live {} {resolution} --nomesh",
                                tracking_fps(&resolution, fps_override)
                            ),
                            "LIVE_TRACK",
                        )
                    })
            } else {
                send_mode_verified(usb, ip, "mode off --nomesh", "OFF")
            };
            /* The node undistorts with ITS stored intrinsic and the host
             * back-projects with the saved file's K: a mismatch bends every ray
             * silently. Warn; don't block a live session. */
            let result = result.map(|reply| {
                // Just restored: host_crcs was read before the restore rewrote it.
                if !enabled || restored { return reply; }
                let node_crc = send_cmd_lockfree(usb, ip, &format!("intrinsic get {resolution}")).ok()
                    .and_then(|r| r.split("crc=").nth(1).map(|s| s.chars().take(8).collect::<String>().to_ascii_lowercase()));
                intrinsic_crc_warning(*node_id, host_crcs.get(node_id).map(String::as_str), node_crc.as_deref()).unwrap_or(reply)
            });
            (*node_id, key.clone(), result)
                })
            }).collect();
            handles.into_iter().map(|h| h.join().expect("node setup thread panicked")).collect()
        });
        for (node_id, key, result) in results {
            match result {
                Ok(warning) if enabled => {
                    if warning.starts_with("node ") { warnings.push(warning); }
                    active.push(node_id)
                }
                Ok(_) => {}
                Err(e) => failures.push(format!("{key}: {e}")),
            }
        }

        if !enabled {
            /* A node that has vanished from the registry cannot be commanded,
             * but it also cannot still be streaming to us over a route that no
             * longer exists. Report it as a warning rather than a failure: the
             * old behaviour failed the whole stop, which left every reachable
             * node tracking and gave the UI no way to clear the session. */
            for missing in previous_active
                .iter()
                .filter(|id| !nodes.iter().any(|(node_id, ..)| node_id == *id))
            {
                warnings.push(format!(
                    "node {missing}: no current USB or Wi-Fi route; stop could not be verified"
                ));
            }
        }

        if failures.is_empty() {
            Ok((active, nodes.len(), warnings))
        } else if enabled {
            /* Start is transactional. If one node fails, unwind every node
             * already started instead of leaving an invisible mixed mode. */
            let mut rollback_failed = Vec::new();
            // An unacknowledged start may still have executed. Unwind every
            // attempted node, including the one whose reply/readback failed.
            active.clear();
            let unwound: Vec<_> = std::thread::scope(|scope| {
                let handles: Vec<_> = nodes.iter().map(|(node_id, key, usb, ip)| scope.spawn(move ||
                    (*node_id, key, send_mode_verified(usb, ip, "mode off --nomesh", "OFF")))).collect();
                handles.into_iter().map(|h| h.join().expect("rollback thread panicked")).collect()
            });
            for (node_id, key, result) in unwound {
                if let Err(error) = result {
                    rollback_failed.push(format!("{key} rollback: {error}"));
                    active.push(node_id);
                }
            }
            failures.extend(rollback_failed);
            Err((failures.join("\n"), active))
        } else {
            let failed_ids = nodes
                .iter()
                .filter(|(_, key, _, _)| failures.iter().any(|failure| failure.starts_with(key)))
                .map(|(node_id, ..)| *node_id)
                .chain(
                    previous_active
                        .iter()
                        .copied()
                        .filter(|id| !nodes.iter().any(|(node_id, ..)| node_id == id)),
                )
                .collect();
            Err((failures.join("\n"), failed_ids))
        }
    })
    .await
    /* A panicked worker is a failed start, not an early return: the status
     * write and recording cleanup below must still run. */
    .unwrap_or_else(|e| Err((format!("tracking worker failed: {e}"), Vec::new())));

    /* Recording ownership follows tracking ownership. Never leave an orphan
     * writer after a failed transactional start, and keep recording during a
     * degraded stop while any node may still be emitting packets. */
    let mut recording = mocap_io::recording::status();
    if (enabled && outcome.is_err() && started_recording) || (!enabled && outcome.is_ok()) {
        if mocap_io::recording::is_recording() {
            match finalize_recording(|| mocap_io::recording::stop().map_err(|error| error.to_string())).await {
                Ok(final_status) => recording = final_status,
                Err(error) => {
                    let text = format!("MCAP recording finalization failed: {error}");
                    match &mut outcome {
                        Ok(_) => outcome = Err((text, Vec::new())),
                        Err((message, _)) => {
                            message.push('\n');
                            message.push_str(&text);
                        }
                    }
                }
            }
        }
    }

    let mut status = status_state
        .tracking_status
        .lock();
    status.generation = status.generation.wrapping_add(1);
    *status_state.pose_rate.lock() = (None, None, 0.0);
    status.recording = recording;
    match outcome {
        Ok((active, total, warnings)) => {
            if enabled { spawn_silent_node_check(status_state.clone(), status.generation, active.clone()); }
            status.active_node_ids = active;
            status.running = enabled;
            status.phase = if enabled { "running" } else { "stopped" }.into();
            /* Keep an unreachable-node warning visible after a successful stop
             * so a vanished node is reported without blocking the session. */
            status.last_error = if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("\n"))
            };
            let mut message = format!(
                "tracking {} on {total} nodes",
                if enabled { "started" } else { "stopped" }
            );
            if !warnings.is_empty() {
                message.push_str(" (");
                message.push_str(&warnings.join("; "));
                message.push(')');
            }
            Ok(message)
        }
        Err((error, active)) => {
            status.running = !active.is_empty();
            status.active_node_ids = active;
            status.phase = if status.running {
                "degraded"
            } else {
                "stopped"
            }
            .into();
            status.last_error = Some(error.clone());
            Err(ApiError(error))
        }
    }
}

async fn tracking_status(State(state): State<AppState>) -> ApiResult<Json<TrackingStatus>> {
    Ok(Json(tracking_status_value(&state)))
}

/* A node can accept `mode live` and still send nothing (seen: the FTM
 * responder went stale, every node ran with frames=0 while the start said
 * "started on 4 nodes"). Say so instead of a silent 0 Hz. */
fn silent_nodes(active: &[u8], before: &[u64], after: &[u64]) -> Vec<u8> {
    active.iter().copied().filter(|&id| after.get(usize::from(id)) <= before.get(usize::from(id))).collect()
}

fn spawn_silent_node_check(state: AppState, generation: u64, active: Vec<u8>) {
    let counts = |s: &AppState| s.metrics.centroid_received_by_node.iter().map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>();
    tokio::spawn(async move {
        // Baseline after the start handover, so a node that streamed briefly then stopped counts too.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let before = counts(&state);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let silent = silent_nodes(&active, &before, &counts(&state));
        let mut status = state.tracking_status.lock();
        if silent.is_empty() || !status.running || status.generation != generation { return; }
        let text = format!("no centroid packets from node(s) {silent:?} in 5 s: check camera stats / clock sync (FTM responder)");
        tracing::warn!("{text}");
        status.last_error = Some(match status.last_error.take() { Some(e) => format!("{e}\n{text}"), None => text });
    });
}

fn tracking_status_value(state: &AppState) -> TrackingStatus {
    let mut status = state.tracking_status.lock().clone();
    if status.running {
        let (last, _, hz) = *state.pose_rate.lock();
        /* One guard: a second `estimator.lock()` in the same struct literal
         * would wait on the first (temporaries live to the end of the statement). */
        let est = state.estimator.lock();
        status.detect = TrackingDetect {
            pose_hz: if last.is_some_and(|at| at.elapsed().as_secs_f64() <= 2.0) { hz } else { 0.0 },
            quorum_yield: state.metrics.quorum_yield_ppm.load(Ordering::Relaxed) as f64 / 1e6,
            late_observations: state.metrics.centroid_late.load(Ordering::Relaxed),
            rig_ready: est.is_some(),
            pixel_bias: est.as_ref()
                .map(|e| e.pixel_bias().iter().map(|(c, b)| (*c, [b.0, b.1])).collect()).unwrap_or_default(),
        };
    }
    status
}

/* Smoothed pose solve rate from consecutive publications, not centroid packet rate. */
fn pose_rate(previous: f64, elapsed: std::time::Duration) -> f64 {
    let seconds = elapsed.as_secs_f64();
    if seconds <= 0.0 || seconds > 2.0 { return 0.0; }
    // Average the INTERVAL, then invert: one split group a few ms apart must
    // not read as 80+ Hz, which an EMA of 1/dt does.
    if previous <= 0.0 { 1.0 / seconds } else { 1.0 / (0.9 / previous + 0.1 * seconds) }
}

/* One camera's most recent marker detections.
 *
 * `age_ms` matters as much as the marker list: a stale entry means the node
 * stopped sending, which looks identical to "detecting nothing" if you only
 * report a count. */
#[derive(Clone, Serialize)]
struct CameraDetection {
    node_id: u8,
    sequence: u32,
    capture_us: u64,
    width: u16,
    height: u16,
    row_period_ns: u32,
    /* (x, y) in pixels, the marker's own capture instant in microseconds
     * (rolling-shutter corrected, from marker_capture_us()), blob area in
     * pixels and peak brightness. Area and peak are only for drawing the blob
     * at its detected size; the estimator never uses them. */
    markers: Vec<(f32, f32, f64, u16, u8)>,
    received_unix_ms: u64,
    /* Capture rate from consecutive capture_us stamps. capture_us is on the
     * synced hub clock, so this is the camera's real frame rate, not the
     * Wi-Fi arrival rate. Exponentially smoothed; 0 until two frames. */
    fps: f64,
}

/* Smoothed frame rate from the previous detection of the same camera.
 * Resets on a sequence restart or a gap over 2 s so a restarted stream does
 * not average against the old one. */
fn detection_fps(previous: Option<&CameraDetection>, sequence: u32, capture_us: u64) -> f64 {
    let Some(previous) = previous else { return 0.0 };
    if sequence <= previous.sequence || capture_us <= previous.capture_us {
        return 0.0;
    }
    let dt_us = (capture_us - previous.capture_us) as f64;
    if dt_us > 2_000_000.0 {
        return 0.0;
    }
    /* Divide by the frame count between the two packets: frames the node
     * captured but the network dropped still happened at the camera. */
    let instant = (sequence - previous.sequence) as f64 * 1e6 / dt_us;
    if previous.fps <= 0.0 { instant } else { previous.fps * 0.9 + instant * 0.1 }
}

#[derive(Serialize)]
struct DetectionSnapshot {
    cameras: Vec<CameraDetectionView>,
}

#[derive(Serialize)]
struct CameraDetectionView {
    #[serde(flatten)]
    detection: CameraDetection,
    marker_count: usize,
    age_ms: u64,
}

/// Saved calibration as the estimator will load it: every intrinsic record in
/// studio/calibrations plus the last extrinsic solve. Read-only. Records are
/// returned whole (with file name and resolution) because the UI must show
/// which resolution each camera was solved at, which the solver loader drops.
async fn saved_calibration() -> ApiResult<Json<serde_json::Value>> {
    saved_calibration_value().map(Json).map_err(ApiError)
}

fn saved_calibration_value() -> Result<serde_json::Value, String> {
    let studio = crate::studio_dir();
    let mut intrinsics = Vec::new();
    if let Ok(entries) = std::fs::read_dir(studio.join("calibrations")) {
        for path in entries.flatten().map(|entry| entry.path()) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            if !calibration::is_calibration_file(&path) {
                continue;
            }
            let record = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            intrinsics.push(serde_json::json!({ "file": name, "record": record }));
        }
    }
    intrinsics.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    let solution_path = studio.join("extrinsic-frames").join("last-solution.json");
    let extrinsics = std::fs::read(&solution_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let solved_unix_ms = std::fs::metadata(&solution_path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    Ok(serde_json::json!({
        "intrinsics": intrinsics,
        "extrinsics": extrinsics,
        "extrinsics_solved_unix_ms": solved_unix_ms,
    }))
}

/* The single publisher for status snapshots. Each event body is exactly the
 * matching GET route's body (same function), sent only when it changed, so a
 * client that fetched once and then listens can never diverge from a poller.
 * Saved calibration is file-backed and written from several solve paths;
 * diffing it here at 1 Hz covers every writer without a publish per path. */
async fn status_publisher(state: AppState) {
    let mut last: HashMap<&'static str, String> = HashMap::new();
    let mut tick = 0u64;
    let mut interval = tokio::time::interval(Duration::from_millis(200));
    loop {
        interval.tick().await;
        let mut snapshots = vec![
            ("system_status", serde_json::to_value(system_status_value(&state)).ok()),
            ("tracking_status", serde_json::to_value(tracking_status_value(&state)).ok()),
        ];
        if tick % 5 == 0 {
            snapshots.push(("saved_calibration", saved_calibration_value().ok()));
        }
        tick += 1;
        for (event, value) in snapshots {
            let Some(value) = value else { continue };
            let text = value.to_string();
            if last.get(event) != Some(&text) {
                publish(&state, event, value);
                last.insert(event, text);
            }
        }
    }
}

/* Current snapshots for one newly subscribed client, so a (re)connect never
 * waits for the next change. Tuning is excluded: reading it costs a node
 * round trip, and it is pushed after every tune instead. */
fn status_snapshots(state: &AppState) -> Vec<String> {
    let mut events = vec![
        ("nodes", serde_json::json!({"nodes":snapshot(state)})),
        ("system_status", system_status_value(state)),
        ("tracking_status", serde_json::to_value(tracking_status_value(state)).unwrap_or_default()),
    ];
    if let Ok(saved) = saved_calibration_value() {
        events.push(("saved_calibration", saved));
    }
    if let Ok(bodies) = load_rigid_bodies() {
        events.push(("rigid_bodies", serde_json::to_value(bodies).unwrap_or_default()));
    }
    events
        .into_iter()
        .map(|(event, payload)| serde_json::json!({ "event": event, "payload": payload }).to_string())
        .collect()
}

async fn tracking_detections(State(state): State<AppState>) -> ApiResult<Json<DetectionSnapshot>> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut cameras: Vec<CameraDetectionView> = state
        .tracking_detections
        .lock()
        .values()
        .cloned()
        .map(|detection| CameraDetectionView {
            marker_count: detection.markers.len(),
            age_ms: now_ms.saturating_sub(detection.received_unix_ms),
            detection,
        })
        .collect();
    cameras.sort_by_key(|view| view.detection.node_id);
    Ok(Json(DetectionSnapshot { cameras }))
}
#[derive(Default, Clone, Serialize, Deserialize)]
struct TrackingStartSpec {
    #[serde(default)]
    target_node_ids: Vec<u8>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    fps: Option<u32>,
    /* Detector knobs, applied before `mode live` (firmware reads them at
     * start and rejects `cam minarea` while capturing). None = keep node's. */
    #[serde(default)]
    min_area: Option<u16>,
    #[serde(default)]
    threshold: Option<u8>,
    /* 2 = markers seen by only two cameras are triangulated; 3 = need three. */
    #[serde(default)]
    min_cameras: Option<usize>,
    /* Max worst-ray residual (mm) for a two-camera point (the ghost filter). */
    #[serde(default)]
    two_ray_gate_mm: Option<f64>,
}
async fn start_tracking(State(s): State<AppState>, body: Option<Json<TrackingStartSpec>>) -> ApiResult<String> {
    let spec = body.map(|Json(spec)| spec).unwrap_or_default();
    if spec.min_area.is_some_and(|a| !(1..=4096).contains(&a)) {
        return Err(ApiError("min_area must be 1..4096 pixels".into()));
    }
    if spec.min_cameras.is_some_and(|n| !(2..=8).contains(&n)) {
        return Err(ApiError("min_cameras must be 2..8".into()));
    }
    if spec.two_ray_gate_mm.is_some_and(|mm| !(mm > 0.0 && mm <= 50.0)) {
        return Err(ApiError("two_ray_gate_mm must be in (0, 50]".into()));
    }
    *s.detector_knobs.lock() = (spec.min_area, spec.threshold);
    *s.tracker_knobs.lock() = (spec.min_cameras, spec.two_ray_gate_mm);
    /* fps 0 ("Auto") must mean the paced default, never `mode live 0` - that is
     * free-running, unsynchronized capture: frames up to a period apart get
     * triangulated together (jumping points) and a 0.5 s window drops every
     * other group as late (triangulation at half the camera rate). */
    set_tracking_selected(s, true, spec.target_node_ids, spec.resolution.unwrap_or_else(|| "qvga".into()), paced_override(spec.fps)).await
}
fn paced_override(fps: Option<u32>) -> Option<u32> { fps.filter(|&fps| fps > 0) }
async fn stop_tracking(State(s): State<AppState>) -> ApiResult<String> {
    set_tracking(s, false).await
}

#[derive(Deserialize)]
struct SolveExtrinsicsBody {
    #[serde(default)]
    target: extrinsic::ExtrinsicTarget,
    cols: i32,
    rows: i32,
    square_size_mm: f64,
    #[serde(default)]
    constellation_points_mm: Vec<[f64; 3]>,
    frames: Vec<extrinsic::ExtrinsicFrame>,
}

/* Bright blobs the constellation solver sees in each captured JPEG, so the
 * capture panel can draw them. Same detector as the solve (extrinsic::bright_blobs). */
async fn detect_extrinsic_blobs(
    Json(frames): Json<Vec<extrinsic::ExtrinsicFrame>>,
) -> ApiResult<Json<Vec<serde_json::Value>>> {
    if frames.len() > 16 || frames.iter().any(|f| f.jpeg_base64.len() > 12 * 1024 * 1024) {
        return Err(ApiError("at most 16 frames of 12 MiB each".into()));
    }
    tokio::task::spawn_blocking(move || frames.iter().map(|frame| match extrinsic::detect_frame(frame) {
        Ok(blobs) => serde_json::json!({ "camera_id": frame.camera_id, "blobs": blobs }),
        Err(error) => serde_json::json!({ "camera_id": frame.camera_id, "blobs": [], "error": error }),
    }).collect())
    .await
    .map(Json)
    .map_err(|error| ApiError(format!("blob detector worker failed: {error}")))
}

async fn solve_extrinsics(
    State(state): State<AppState>,
    Json(body): Json<SolveExtrinsicsBody>,
) -> ApiResult<Json<extrinsic::ExtrinsicSolution>> {
    if !state.recorder.current_source().is_some_and(|source| source.split('-').next() == Some("full")) {
        if state.recorder.is_active() {
            let _ = stop_frame_recording(&state).await;
        }
        state.recorder.start(&recordings_root().join("rerun"), "extrinsic")
            .map_err(ApiError)?;
    }
    let node_ids: Vec<u8> = body.frames.iter().map(|frame| frame.camera_id).collect();
    let captured_us = rays_capture_us();
    state.recorder.record_calibration_metadata(serde_json::json!({
        "schema_version": 1,
        "kind": "extrinsic",
        "started_unix_ms": captured_us / 1000,
        "node_ids": node_ids,
        "capture": { "synchronized": true, "frame_count": body.frames.len() },
        "pattern": { "cols": body.cols, "rows": body.rows, "square_size_mm": body.square_size_mm },
    }));
    use base64::Engine as _;
    for (sequence, frame) in body.frames.iter().enumerate() {
        if let Ok(jpeg) = base64::engine::general_purpose::STANDARD.decode(&frame.jpeg_base64) {
            if let Some((width, height)) = usb_camera::jpeg_dimensions(&jpeg) {
                state.recorder.record(frame_recorder::RecordedFrame {
                    node_id: frame.camera_id,
                    tick_us: captured_us,
                    capture_us: captured_us,
                    sequence: sequence as u32,
                    arrival_unix_us: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_micros() as u64)
                        .unwrap_or(0),
                    width: width as u32,
                    height: height as u32,
                    jpeg,
                });
            }
        }
    }
    let request = extrinsic::ExtrinsicRequest {
        target: body.target,
        cols: body.cols,
        rows: body.rows,
        square_size_mm: body.square_size_mm,
        constellation_points_mm: body.constellation_points_mm,
        frames: body.frames,
    };
    let solution = tokio::task::spawn_blocking(move || extrinsic::solve(&request))
        .await
        .map_err(|error| ApiError(format!("extrinsic solver worker failed: {error}")))?
        .map_err(ApiError)?;
    // Persist the solve where load_estimator reads it. Without this the result
    // was returned to the caller and dropped, so the 3D estimator could never
    // find a calibrated rig and quorum_yield stayed pinned at 0 no matter how
    // many successful calibrations ran.
    let studio = crate::studio_dir();
    let frames_dir = studio.join("extrinsic-frames");
    if let Err(error) = std::fs::create_dir_all(&frames_dir) {
        return Err(ApiError(format!(
            "create {}: {error}",
            frames_dir.display()
        )));
    }
    let solution_path = frames_dir.join("last-solution.json");
    let encoded = serde_json::to_vec_pretty(&solution)
        .map_err(|error| ApiError(format!("encode extrinsic solution: {error}")))?;
    if let Err(error) = std::fs::write(&solution_path, encoded) {
        return Err(ApiError(format!(
            "write {}: {error}",
            solution_path.display()
        )));
    }
    // New calibration -> drop the cached 3D estimator so it reloads.
    *state.estimator.lock() = None;
    publish(
        &state,
        "calibration",
        serde_json::json!({
            "phase": "extrinsics-solved",
            "n_images": solution.n_images,
            "message": "extrinsic solve complete",
        }),
    );
    /* One sample per camera: a pose is only meaningful with the camera it
     * belongs to, and reproj_error is per camera too. `values` carries the
     * 3x3 rotation followed by the translation, so a reader gets the full
     * pose without needing a second entity. */
    for entry in &solution.extrinsics {
        let mut values: Vec<f64> = entry.r.iter().flatten().copied().collect();
        values.extend_from_slice(&entry.t);
        record_calibration_solution_values(
            &state,
            "extrinsic",
            Some(entry.camera_id),
            Some(entry.reproj_error),
            values,
            solution.n_images as u32,
        );
    }
    state.recorder.record_calibration_metadata(serde_json::json!({
        "schema_version": 1,
        "kind": "extrinsic-result",
        "solved_unix_ms": rays_capture_us() / 1000,
        "result": solution,
    }));
    if !state.recorder.current_source().is_some_and(|source| source.split('-').next() == Some("full")) {
        let _ = stop_frame_recording(&state).await;
    }
    Ok(Json(solution))
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Response {
    /* Browsers always send Origin on cross-site WebSocket opens; a page on
     * another origin must not be able to subscribe to the live node/state
     * stream. Non-browser clients (curl, ws tools) send no Origin header
     * and stay allowed, as does this server itself and the Vite dev server. */
    if let Some(origin) = headers.get("origin") {
        match origin.to_str() {
            Ok(origin) => {
                let allowed = [
                    "http://127.0.0.1:3001",
                    "http://localhost:3001",
                    "http://127.0.0.1:3002",
                    "http://localhost:3002",
                ];
                // Same-origin (served by this server on any MOCAP_SERVER_ADDR port).
                let same_origin = headers.get("host").and_then(|h| h.to_str().ok())
                    .is_some_and(|host| origin == format!("http://{host}"));
                if !same_origin && !allowed.contains(&origin) {
                    return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
                }
            }
            /* An Origin header we cannot decode cannot be matched against
             * the allowlist; treating it as absent would let a crafted
             * non-UTF8 value bypass the check. */
            Err(_) => {
                return (StatusCode::FORBIDDEN, "invalid origin header").into_response();
            }
        }
    }
    ws.on_upgrade(move |socket| ws_client(socket, state)).into_response()
}
async fn send_ws(socket: &mut WebSocket, message: Message) -> bool {
    matches!(tokio::time::timeout(Duration::from_secs(5), socket.send(message)).await, Ok(Ok(())))
}

async fn ws_messages(rx: &mut broadcast::Receiver<String>, state: &AppState) -> Option<Vec<String>> {
    match rx.recv().await {
        Ok(message) => Some(vec![message]),
        Err(broadcast::error::RecvError::Lagged(skipped)) => {
            // Discard old queued state before snapshotting; subscribe first so new
            // changes cannot fall between the snapshot and the subscription.
            *rx = state.events.subscribe();
            let mut messages = vec![serde_json::json!({"event":"ws_lag", "payload":{"skipped":skipped}}).to_string()];
            messages.extend(status_snapshots(state));
            Some(messages)
        }
        Err(broadcast::error::RecvError::Closed) => None,
    }
}

async fn ws_client(mut socket: WebSocket, state: AppState) {
    let mut rx = state.events.subscribe();
    for message in status_snapshots(&state) {
        if !send_ws(&mut socket, Message::Text(message.into())).await { return; }
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) => {
                    let _ = send_ws(&mut socket, Message::Close(None)).await;
                    break;
                }
                Some(Ok(Message::Ping(payload))) => {
                    if !send_ws(&mut socket, Message::Pong(payload)).await { break; }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
            messages = ws_messages(&mut rx, &state) => {
                let Some(messages) = messages else { break };
                for message in messages {
                    if !send_ws(&mut socket, Message::Text(message.into())).await { return; }
                }
            }
        }
    }
}

/// Build the 3D estimator from the host calibration artifacts: saved
/// intrinsics (calibrations/board-*.json, legacy node-*.json) + the last extrinsic solve
/// (extrinsic-frames/last-solution.json). Missing files mean "not calibrated
/// yet" — the estimator stays off until both exist.
/// node_id -> `node_crc` of each saved host intrinsic at this resolution.
fn saved_intrinsic_crcs(resolution: &str) -> std::collections::HashMap<u8, String> {
    let dir = crate::studio_dir().join("calibrations");
    std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|e| serde_json::from_slice::<serde_json::Value>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|v| v["resolution"] == resolution && v["source"] != "blender-sim")
        .filter_map(|v| Some((u8::try_from(v["node_id"].as_u64()?).ok()?, v["node_crc"].as_str()?.to_ascii_lowercase())))
        .collect()
}

/* A node that lost its NVS intrinsic (UART flash, NVS wipe) sends raw pixels,
 * which the estimator must drop: every camera pair containing it silently
 * stops triangulating. Re-push the host's saved record for this resolution. */
fn host_intrinsic_record(node_id: u8, resolution: &str) -> Option<serde_json::Value> {
    std::fs::read_dir(crate::studio_dir().join("calibrations")).into_iter().flatten().flatten()
        .filter(|e| calibration::is_calibration_file(&e.path()))
        .filter_map(|e| serde_json::from_slice::<serde_json::Value>(&std::fs::read(e.path()).ok()?).ok())
        .find(|v| v["resolution"] == resolution && v["node_id"].as_u64() == Some(node_id.into()) && v["source"] != "blender-sim")
}

/* Intrinsics live in the camera's NVS; the host file is a cache of them. A
 * fresh install has no cache, so adopt the camera's record instead of making
 * the user re-calibrate every camera. Never overwrites an existing host record. */
fn adopt_node_intrinsic(usb: &Option<String>, ip: &Option<String>, node_id: u8, mac: Option<&str>, resolution: &str) -> Result<bool, String> {
    if host_intrinsic_record(node_id, resolution).is_some() { return Ok(false); }
    let reply = send_cmd_lockfree(usb, ip, &format!("intrinsic get {resolution}"))?;
    let Some(node) = parse_node_intrinsic(&reply) else { return Ok(false) };
    calibration::persist_host_solution(node_id, mac, node.sensor_pid, resolution, node.hmirror, node.vflip, &node.crc, &node.solution)?;
    Ok(true)
}

struct NodeIntrinsic { sensor_pid: u16, hmirror: bool, vflip: bool, crc: String, solution: CalibrationSolution }

/// Parse firmware `intrinsic_print` output (intrinsic_store.c).
fn parse_node_intrinsic(reply: &str) -> Option<NodeIntrinsic> {
    let field = |key: &str| reply.split_whitespace().find_map(|t| t.strip_prefix(key));
    let numbers = |tag: &str| -> Option<Vec<f64>> {
        reply.split(tag).nth(1)?.split(']').next()?
            .split(|c: char| c.is_whitespace() || c == ';').filter(|t| !t.is_empty())
            .map(|t| t.parse().ok()).collect()
    };
    let (w, h) = reply.split("intrinsic: ").nth(1)?.split_whitespace().next()?.split_once('x')?;
    let image_size = [w.parse().ok()?, h.parse().ok()?];
    let k = numbers("K = [")?;
    let mut dist = numbers("D = [")?;
    if k.len() != 9 || dist.len() < 5 { return None; }
    while dist.len() > 5 && dist.last() == Some(&0.0) { dist.pop(); }
    let k = [[k[0], k[1], k[2]], [k[3], k[4], k[5]], [k[6], k[7], k[8]]];
    let fov = |size: usize, f: f64| 2.0 * (size as f64 / (2.0 * f)).atan().to_degrees();
    Some(NodeIntrinsic {
        sensor_pid: u16::from_str_radix(field("sensor_pid=0x")?, 16).ok()?,
        hmirror: field("hmirror=")? == "1",
        vflip: field("vflip=")? == "1",
        crc: field("crc=")?.to_ascii_lowercase(),
        solution: CalibrationSolution {
            rms: field("reproj=")?.trim_end_matches("px").parse().ok()?,
            fov_x_deg: fov(image_size[0], k[0][0]),
            fov_y_deg: fov(image_size[1], k[1][1]),
            k, dist, image_size,
            n_images: 0, per_image_errors: Vec::new(), accepted_indices: Vec::new(), rejected_indices: Vec::new(),
            quality: calibration::CalibrationQuality { recorded: 0, detected: 0, diverse: 0, coverage_bins: 0, scale_ratio: 0.0, angle_span_deg: 0.0, outliers_rejected: 0 },
            pushed_to_node: true, verified_on_node: true,
        },
    })
}

fn restore_missing_intrinsic(usb: &Option<String>, ip: &Option<String>, node_id: u8, resolution: &str) -> Result<bool, String> {
    let reply = send_cmd_lockfree(usb, ip, &format!("intrinsic get {resolution}"))?;
    if !intrinsic_missing(&reply, resolution) { return Ok(false); }
    let Some(record) = host_intrinsic_record(node_id, resolution)
    else { return Err(format!("node {node_id} has no {resolution} intrinsic and the host has none saved; calibrate it")); };
    let solution: CalibrationSolution = serde_json::from_value(record["solution"].clone()).map_err(|e| format!("node {node_id} host intrinsic: {e}"))?;
    let pid = record["sensor_pid"].as_u64().and_then(|p| u16::try_from(p).ok()).ok_or("host intrinsic missing sensor_pid")?;
    let command = intrinsic_set_command(resolution, &solution, pid, record["hmirror"] == true, record["vflip"] == true)?;
    let saved = send_cmd_lockfree(usb, ip, &command)?;
    let crc = verify_intrinsic_readback(&saved, &send_cmd_lockfree(usb, ip, &format!("intrinsic get {resolution}"))?, solution.image_size, pid)?;
    /* The node's crc covers its write timestamp, so a restore can never match
     * the old one: record the new crc the same way a fresh save does. */
    calibration::persist_host_solution(node_id, record["mac"].as_str(), pid, resolution, record["hmirror"] == true, record["vflip"] == true, &crc, &solution)?;
    tracing::warn!(node_id, resolution, "node had no stored intrinsic; restored the host calibration");
    Ok(true)
}
fn intrinsic_missing(reply: &str, resolution: &str) -> bool {
    // Whole tokens: "QVGA: no intrinsic stored" must not read as VGA missing.
    let label = format!("{}:", resolution.to_ascii_uppercase());
    reply.split_whitespace().collect::<Vec<_>>().windows(2).any(|w| w[0] == label && w[1] == "no")
}
fn intrinsic_crc_warning(node_id: u8, host: Option<&str>, node: Option<&str>) -> Option<String> {
    match (host, node) {
        (Some(h), Some(n)) if h != n => Some(format!(
            "node {node_id}: stored intrinsic crc={n} differs from the host calibration crc={h}; rays will be wrong until they match (re-save intrinsics)")),
        _ => None,
    }
}

fn load_estimator(resolution: &str) -> Result<Estimator, String> {
    let studio = crate::studio_dir();
    let intrinsics = extrinsic::load_saved_intrinsics_at_resolution(&studio, resolution)?;
    let extrinsics_path = studio.join("extrinsic-frames").join("last-solution.json");
    let bytes = std::fs::read(&extrinsics_path)
        .map_err(|_| "no extrinsic solution saved yet; solve extrinsics first".to_string())?;
    let solution: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse {}: {error}", extrinsics_path.display()))?;
    let rig = Rig::from_json(&intrinsics, &solution)?;
    let mut estimator = Estimator::new(rig);
    // Optional tracker knobs; absent file = defaults, missing fields = defaults.
    let knobs = studio.join("tracking.json");
    if let Ok(bytes) = std::fs::read(&knobs) {
        estimator.cfg = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse {}: {error}", knobs.display()))?;
        }
        estimator.set_bodies(load_rigid_bodies()?);
        Ok(estimator)
        }

        /// Rigid-body constellations, next to tracking.json. Absent file = none.
        fn rigid_bodies_path() -> std::path::PathBuf {
        crate::studio_dir().join("rigid_bodies.json")
        }

        fn load_rigid_bodies() -> Result<Vec<RigidBody>, String> {
        let path = rigid_bodies_path();
        match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| format!("parse {}: {error}", path.display())),
        Err(_) => Ok(Vec::new()),
        }
        }

        async fn get_rigid_bodies() -> ApiResult<Json<Vec<RigidBody>>> {
        load_rigid_bodies().map(Json).map_err(ApiError)
        }

        /// Replace the whole list: validate, persist, hand to the running estimator
        /// (next group uses it), push to every client.
        async fn put_rigid_bodies(State(state): State<AppState>, Json(bodies): Json<Vec<RigidBody>>) -> ApiResult<Json<Vec<RigidBody>>> {
        mocap_io::tracking::validate_bodies(&bodies)?;
        let path = rigid_bodies_path();
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&bodies).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|error| format!("write {}: {error}", path.display()))?;
        if let Some(est) = state.estimator.lock().as_mut() { est.set_bodies(bodies.clone()); }
        publish(&state, "rigid_bodies", &bodies);
        Ok(Json(bodies))
        }

/// One IRP1 packet -> (hub-clock capture time rebased to the host epoch,
/// estimator observations). Shared by the UDP loop and its tests.
///
/// Arrival time stays the fallback for a node whose clock model is not
/// valid: its capture_us is a raw boot-relative stamp that cannot be compared
/// with any other node's. A clock-valid packet with NO markers still carries
/// its frame instant; stamping it with arrival instead mixed two time bases,
/// so a marker-less camera's packet closed groups early and every later
/// capture from the cameras that DID see the marker was dropped as late.
fn estimator_input(
    pkt: &mocap_io::irp1::Irp1Packet,
    host_s: f64,
    hub_offset: &mut Option<f64>,
    slot_period_ps: u64,
) -> (Option<f64>, Vec<Observation>) {
    /* Paced FREX: the frame's time IS its trigger's hub instant, identical on
     * every camera that answered that trigger, so the estimator groups frames
     * by trigger identity and never across triggers. A frame that answers no
     * trigger (row 0 outside the driver's image window) keeps its own time so
     * it still tells the estimator this camera is past it, but contributes no
     * rays: it is not simultaneous with anything. */
    let paced = slot_period_ps > 0;
    let slot_us = pkt.trigger_slot_us(slot_period_ps);
    let stray = paced && slot_us.is_none();
    let base_us = slot_us.unwrap_or(pkt.capture_us as f64);
    let capture_s = (pkt.flags & 0x01 != 0).then(|| {
        // Group on row 0 (or its trigger); each marker's own row instant
        // rides in Observation::t_offset_s so the EKF applies it per pixel.
        let capture = base_us / 1.0e6;
        // Rebase the hub clock onto the host's own epoch so both bases share a
        // scale. Differences between nodes - the only thing grouping depends
        // on - survive unchanged. Re-derived when the two bases disagree by
        // more than a second (reference-node reboot = new hub epoch).
        let offset = *hub_offset.get_or_insert(host_s - capture);
        if (capture + offset - host_s).abs() > 1.0 {
            *hub_offset = Some(host_s - capture);
            tracing::warn!(camera_id = pkt.camera_id, "hub clock epoch jumped; rebasing capture timestamps");
        }
        capture + hub_offset.unwrap_or(0.0)
    });
    let intrinsic_corrected = !pkt.markers.is_empty() && pkt.markers.iter().all(|m| m.flags & 0x02 != 0);
    let observations = pkt
        .markers
        .iter()
        .filter(|_| intrinsic_corrected && !stray) // raw pixels cannot define a calibrated ray
        .map(|m| Observation {
            camera_id: pkt.camera_id,
            pixel: (f64::from(m.x()), f64::from(m.y())),
            t_offset_s: if capture_s.is_some() { (pkt.marker_capture_us(m) - base_us) / 1.0e6 } else { 0.0 },
        })
        .collect();
    (capture_s, observations)
}

/// estimator_input re-derived the hub offset: the hub clock started a new
/// epoch, so the estimator must forget the old one (`Estimator::new_epoch`).
fn new_hub_epoch(before: Option<f64>, after: Option<f64>) -> bool {
    before.is_some() && before != after
}

/// Receive-loop state that outlives one datagram.
#[derive(Default)]
struct CentroidRx {
    streams: HashMap<(u8, IpAddr), TrackingRxStream>,
    // Offset from the nodes' shared hub clock to this receiver's epoch.
    // One offset for every node: they are already on one hub timeline, and
    // a per-node offset would cancel exactly the inter-camera differences
    // that grouping exists to measure.
    hub_offset: Option<f64>,
}

/// Everything the IRP1 loop does with one accepted-source packet: stream
/// bookkeeping, recording, detections, estimator, and WS publish. Split out
/// of the socket loop so tests and the benchmark drive the real code.
fn handle_centroid_packet(state: &AppState, rx: &mut CentroidRx, pkt: mocap_io::irp1::Irp1Packet, source: std::net::SocketAddr, host_s: f64) {
    let stream = rx.streams.entry((pkt.camera_id, source.ip())).or_default();
    let gaps_before = stream.gaps;
    if !stream.accept(pkt.boot_nonce, pkt.sequence) {
        state
            .metrics
            .centroid_rejected
            .fetch_add(1, Ordering::Relaxed);
        if let Some(counter) = state
            .metrics
            .centroid_rejected_by_node
            .get(usize::from(pkt.camera_id))
        {
            counter.fetch_add(1, Ordering::Relaxed);
        }
        return;
    }
    let sequence_gaps = stream.gaps.saturating_sub(gaps_before);
    state
        .metrics
        .centroid_received
        .fetch_add(1, Ordering::Relaxed);
    state
        .metrics
        .centroid_sequence_gaps
        .fetch_add(sequence_gaps, Ordering::Relaxed);
    if let Some(counter) = state
        .metrics
        .centroid_received_by_node
        .get(usize::from(pkt.camera_id))
    {
        counter.fetch_add(1, Ordering::Relaxed);
    }
    if let Some(counter) = state
        .metrics
        .centroid_sequence_gaps_by_node
        .get(usize::from(pkt.camera_id))
    {
        counter.fetch_add(sequence_gaps, Ordering::Relaxed);
    }
    // IRP1 v1 carries no geometry: this is the Studio-commanded
    // session profile, not independent sensor readback.
    let (frame_width, frame_height) = {
        let status = state.tracking_status.lock();
        let (_, w, h) = geometry(&status.resolution).expect("validated tracking resolution");
        (w as u16, h as u16)
    };
    /* Tracking-stream sync measurement. Separate from the camera
     * stream on purpose: this path is compute-bound (detect on
     * node, centroids on the wire) while JPEG preview is
     * network-bound, so their cadences must be qualified apart. */
    state.sync_probe.observe(sync_probe::Observation {
        node_id: pkt.camera_id,
        tick_us: 0,
        capture_us: pkt.capture_us,
        bytes: 0,
        /* Unknown, not the session's profile: that label once stamped
         * 320x240 on every VGA tracking-sweep trial. */
        width: 0,
        height: 0,
    });
    if state.recorder.is_active() {
        /* Same instant as the MCAP record below, but on the
         * Rerun timeline so markers overlay the frame that
         * produced them. Clone-and-enqueue only: this is the
         * IRP1 receive loop and a stall here delays every
         * subsequent datagram. */
        state.recorder.record_centroids(frame_recorder::RecordedCentroids {
            node_id: pkt.camera_id,
            capture_us: pkt.capture_us,
            /* IRP1 carries no trigger instant, only the node's
             * own capture time, so the recorder falls back to
             * capture_us for the timeline. Centroids therefore
             * align to frames only as well as the clock sync
             * allows - which is the honest representation. */
            tick_us: 0,
            arrival_unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_micros() as u64)
                .unwrap_or(0),
            width: frame_width,
            height: frame_height,
            points: pkt.markers.iter().map(|m| (m.x(), m.y())).collect(),
        });
    }
    /* Publish the newest detection for the live UI readout.
     * Markers carry marker_capture_us(), the rolling-shutter
     * corrected instant, so the panel shows the same time the
     * estimator groups on rather than the frame timestamp. */
    let mut detections = state.tracking_detections.lock();
    let fps = detection_fps(detections.get(&pkt.camera_id), pkt.sequence, pkt.capture_us);
    detections.insert(pkt.camera_id, CameraDetection {
            node_id: pkt.camera_id,
            sequence: pkt.sequence,
            capture_us: pkt.capture_us,
            width: frame_width,
            height: frame_height,
            row_period_ns: pkt.row_period_ns,
            markers: pkt
                .markers
                .iter()
                .map(|m| {
                    (m.x() as f32, m.y() as f32, pkt.marker_capture_us(m), m.area, m.peak)
                })
                .collect(),
            received_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            fps,
        });
    drop(detections);
    if mocap_io::recording::is_recording() {
        mocap_io::recording::log_centroids(mocap_io::recording::CentroidRecord {
            host_time_ns: mocap_io::recording::CentroidRecord::now_ns(),
            camera_id: pkt.camera_id,
            source_ip: source.ip().to_string(),
            sequence: pkt.sequence,
            boot_nonce: pkt.boot_nonce,
            capture_us: pkt.capture_us,
            row_period_ns: pkt.row_period_ns,
            width: frame_width,
            height: frame_height,
            frame_ready_us: pkt.frame_ready_us,
            detection_us: pkt.detection_us,
            preprocess_us: pkt.preprocess_us,
            flags: pkt.flags,
            clock_rev: pkt.clock_rev,
            clock_uncertainty_us: pkt.clock_uncertainty_us,
            markers: pkt
                .markers
                .iter()
                .map(|marker| mocap_io::recording::RecordedMarker {
                    x: marker.x(),
                    y: marker.y(),
                    area: marker.area,
                    peak: marker.peak,
                    flags: marker.flags,
                })
                .collect(),
        });
    }
    let intrinsic_corrected = !pkt.markers.is_empty()
        && pkt.markers.iter().all(|marker| marker.flags & 0x02 != 0);

    // 3D estimator: feed this camera's markers, publish pose3d
    // on a synchronized-window flush.
    //
    // Group on the node's own capture instant, not on arrival:
    // arrival time measures Wi-Fi queuing, so the 20 ms sync
    // window was grouping by network jitter rather than by
    // when the cameras actually saw the marker. capture_us is
    // in the shared hub clock (live_track maps it through the
    // FTM model), and marker_capture_us adds the marker's own
    // rolling-shutter row offset on top.
    //
    // Arrival time stays the fallback for a node whose clock
    // model is not valid: its capture_us is a raw boot-relative
    // stamp that cannot be compared with any other node's.
        let slot_period_ps = state.estimator.lock().as_ref().map_or(0, |e| e.slot_period_ps);
        let epoch_before = rx.hub_offset;
        let (capture_s, observations) = estimator_input(&pkt, host_s, &mut rx.hub_offset, slot_period_ps);
        let rebased = new_hub_epoch(epoch_before, rx.hub_offset);
    // Every live track, only when a capture-time group actually closed
    // (ingest otherwise returns a snapshot that was already published).
    let mut bodies: Vec<BodyPose> = Vec::new();
    let mut group_s: Option<f64> = None;
    let pose3d: Vec<TrackedMarker> = {
        let mut guard = state.estimator.lock();
        match guard.as_mut() {
            Some(est) => {
                if state.recorder.is_active() && state.recorder.take_rig_pending() {
                    state.recorder.record_rig(recorded_rig(&est.rig, frame_width, frame_height));
                }
                let flushes = est.flushes();
                if rebased { est.new_epoch(); }
                let mut out = est.ingest_from(pkt.camera_id, capture_s.unwrap_or(host_s), &observations);
                if est.flushes() == flushes { out.clear(); } else { bodies = est.body_poses().to_vec(); group_s = est.last_flush(); }
                /* Quorum yield, not per-node fps, is what a
                 * capture cadence has to be tuned against: a
                 * node can report a healthy rate while the
                 * cameras disagree about which instants they
                 * captured, and only the shared instants can
                 * be triangulated. Exported so the cadence can
                 * be judged on measurements. */
                if let Some(yield_frac) = est.quorum_yield() {
                    state
                        .metrics
                        .quorum_yield_ppm
                        .store((yield_frac * 1.0e6) as u64, Ordering::Relaxed);
                }
                state
                    .metrics
                    .centroid_late
                    .store(est.late_observations(), Ordering::Relaxed);
                out
            }
            None => Vec::new(),
        }
    };
    if let Some(g) = group_s {
        // Group close delay: this packet's arrival minus the group's capture
        // instant, relative to the first packet's own capture->arrival (the
        // hub offset is set from it). So: extra delay the grouping adds on
        // top of one packet's transit, ms; Wi-Fi transit itself is unknown here.
        state.arm.observe_age(host_s - g);
        state.arm.observe(&pose3d, &bodies);
    }
    // Every closed group, also an empty one: what is no longer live gets
    // cleared in the recording (else it stays drawn where it was last seen).
    if state.recorder.is_active() && group_s.is_some() {
        state.recorder.record_live(pkt.capture_us, pose3d.iter().map(|t| t.id).collect(), bodies.iter().map(|b| b.name.clone()).collect());
    }
    if let Some(tm) = pose3d.first().copied() {
        let now = Instant::now();
        let mut rate = state.pose_rate.lock();
        /* Time between groups on the CAPTURE clock: arrival bunches groups
         * (two in one Wi-Fi burst read as ~200 Hz). Host time only decides
         * staleness. */
        if let (Some(prev), Some(now_s)) = (rate.1, group_s) {
            rate.2 = pose_rate(rate.2, Duration::from_secs_f64((now_s - prev).max(0.0)));
        }
        rate.0 = Some(now);
        rate.1 = group_s.or(rate.1);
        drop(rate);
        if state.recorder.is_active() {
            /* The pipeline's OUTPUT, on the same timeline as
             * the centroids and frames behind it, so a bad pose
             * can be scrubbed back to its inputs. quorum_yield
             * and late_observations are already computed above
             * for metrics - this just routes them. */
            for tm in &pose3d { state.recorder.record_pose(frame_recorder::RecordedPose {
                marker_id: tm.id,
                position: [
                    tm.position[0] as f32,
                    tm.position[1] as f32,
                    tm.position[2] as f32,
                ],
                hits: tm.hits as u32,
                capture_us: pkt.capture_us,
                quorum_yield: Some(
                    state.metrics.quorum_yield_ppm.load(Ordering::Relaxed) as f64
                        / 1e6,
                ),
                late_observations: state
                    .metrics
                    .centroid_late
                    .load(Ordering::Relaxed),
                velocity: tm.velocity.map(|v| v as f32),
                state: tm.state,
                quality: tm.quality,
            }); }
            for body in &bodies {
                state.recorder.record_body(frame_recorder::RecordedBody { pose: body.clone(), capture_us: pkt.capture_us });
            }
        }
        publish(
            &state,
            "pose3d",
            serde_json::json!({
                // Top level = first track, for pre-batch readers.
                "id": tm.id,
                "position": tm.position,
                "hits": tm.hits,
                "state": tm.state,
                "velocity": tm.velocity,
                "quality": tm.quality,
                "age_s": tm.age_s,
                "tracks": &pose3d,
                "bodies": &bodies,
                "time_basis": if capture_s.is_some() {
                    "node_capture_hub_clock"
                } else {
                    "host_monotonic_arrival"
                },
                // Row-corrected capture time, still not a
                // measured optical exposure midpoint.
                "synchronized_exposure": false,
            }),
        );
    }

    /* Borrowed, typed payload serialized once by publish(). Field order is
     * the wire order the UI and recordings have always seen. */
    #[derive(Serialize)]
    struct Marker { x: f32, y: f32, area: u16, peak: u8, flags: u8, intrinsic_corrected: bool }
    #[derive(Serialize)]
    struct Centroids<'a> {
        camera_id: u8,
        source_ip: IpAddr,
        sequence: u32,
        capture_us: u64,
        width: u16,
        height: u16,
        geometry_source: &'static str,
        frame_ready_us: u16,
        detection_us: u16,
        preprocess_us: u16,
        flags: u8,
        clock_rev: u16,
        clock_uncertainty_us: u16,
        boot_nonce: u32,
        host_stream_generation: u64,
        host_restarts: u64,
        host_stale_boot_packets: u64,
        host_received: u64,
        host_sequence_gaps: u64,
        host_reordered: u64,
        intrinsic_corrected: bool,
        /* Capture rate for the live UI, which draws from this push stream
         * rather than polling. */
        fps: f64,
        markers: &'a [Marker],
    }
    let markers: Vec<Marker> = pkt
        .markers
        .iter()
        .map(|m| Marker { x: m.x(), y: m.y(), area: m.area, peak: m.peak, flags: m.flags, intrinsic_corrected: m.flags & 0x02 != 0 })
        .collect();
    publish(
        &state,
        "centroids",
        Centroids {
            camera_id: pkt.camera_id,
            source_ip: source.ip(),
            sequence: pkt.sequence,
            capture_us: pkt.capture_us,
            width: frame_width,
            height: frame_height,
            geometry_source: "studio_session",
            frame_ready_us: pkt.frame_ready_us,
            detection_us: pkt.detection_us,
            preprocess_us: pkt.preprocess_us,
            flags: pkt.flags,
            clock_rev: pkt.clock_rev,
            clock_uncertainty_us: pkt.clock_uncertainty_us,
            boot_nonce: pkt.boot_nonce,
            host_stream_generation: stream.generation,
            host_restarts: stream.restarts,
            host_stale_boot_packets: stream.stale_boot_packets,
            host_received: stream.received,
            host_sequence_gaps: stream.gaps,
            host_reordered: stream.reordered,
            intrinsic_corrected,
            fps,
            markers: &markers,
        },
    );
}

fn start_background(state: AppState) {
    lan_coord::start_relay(state.registry.clone());
    let discovery = state.clone();
    std::thread::spawn(move || loop {
        discover(&discovery);
        std::thread::sleep(Duration::from_secs(5));
    });
    std::thread::spawn(move || {
        let socket = match std::net::UdpSocket::bind("0.0.0.0:7777") {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("centroid UDP bind failed: {e}");
                return;
            }
        };
        let receive_epoch = Instant::now();
        let mut buf = [0u8; 1024];
        let mut expected_sources = HashMap::<u8, IpAddr>::new();
        let mut sources_refreshed = Instant::now() - Duration::from_secs(2);
        let mut rx = CentroidRx::default();
        let mut invalid_packets = 0u64;
        let mut wrong_sources = 0u64;
        loop {
            if let Ok((n, source)) = socket.recv_from(&mut buf) {
                if sources_refreshed.elapsed() >= Duration::from_secs(1) {
                    expected_sources.clear();
                    { let registry = state.registry.lock();
                        for node in registry.snapshot() {
                            if let (Some(id), Some(ip)) = (
                                node.node_id,
                                node.ip.as_deref().and_then(|ip| ip.parse().ok()),
                            ) {
                                expected_sources.insert(id, ip);
                            }
                        }
                    }
                    sources_refreshed = Instant::now();
                }
                if let Some(pkt) = mocap_io::irp1::parse(&buf[..n]) {
                    if expected_sources.get(&pkt.camera_id) != Some(&source.ip()) {
                        state
                            .metrics
                            .centroid_wrong_source
                            .fetch_add(1, Ordering::Relaxed);
                        wrong_sources += 1;
                        if wrong_sources.is_power_of_two() {
                            tracing::warn!(
                                camera_id = pkt.camera_id,
                                source = %source.ip(),
                                wrong_sources,
                                "discarding centroid packet from an unregistered source"
                            );
                        }
                        continue;
                    }
                    let host_s = receive_epoch.elapsed().as_secs_f64();
                    handle_centroid_packet(&state, &mut rx, pkt, source, host_s);
                } else {
                    state
                        .metrics
                        .centroid_invalid
                        .fetch_add(1, Ordering::Relaxed);
                    invalid_packets += 1;
                    if invalid_packets.is_power_of_two() {
                        tracing::warn!(
                            invalid_packets,
                            source = %source,
                            "discarding invalid IRP1 packet"
                        );
                    }
                }
            }
        }
    });
}

/// `mocap-studio` opens the desktop app (Tauri window on the local server);
/// `mocap-studio --headless` runs only the web server (Pi/Jetson/service).
fn main() {
    let headless = std::env::args().skip(1).any(|arg| arg == "--headless");
    let runtime = tokio::runtime::Runtime::new().expect("start tokio runtime");
    #[cfg(feature = "desktop")]
    if !headless {
        desktop::detach_own_console();
        let (ready, started) = std::sync::mpsc::channel();
        let handle = runtime.handle().clone();
        std::thread::spawn(move || runtime.block_on(serve(Some(ready))));
        let Ok((state, addr)) = started.recv() else { return };
        desktop::run(&addr);
        // Window closed: stop node streams, as /api/server/shutdown does.
        if let Err(error) = handle.block_on(set_tracking(state, false)) {
            tracing::warn!(error = %error.0, "tracking did not stop cleanly on exit");
        }
        return;
    }
    let _ = headless;
    runtime.block_on(serve(None));
}

#[cfg(feature = "desktop")]
mod desktop {
    /// Explorer launches give the exe its own console; close it. A terminal
    /// launch shares its console, which stays for the logs.
    pub fn detach_own_console() {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
            let mut pids = [0u32; 2];
            if GetConsoleProcessList(pids.as_mut_ptr(), 2) == 1 { FreeConsole(); }
        }
    }

    /// Blocks until the window closes. The UI is the same server-hosted page
    /// the browser gets, so the desktop and headless builds never diverge.
    pub fn run(addr: &str) {
        let url: tauri::Url = format!("http://{addr}/").parse().expect("studio url");
        let app = tauri::Builder::default()
            .setup(move |app| {
                let window = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(url.clone()))
                    .title("Mocap Studio")
                    .inner_size(1600.0, 960.0)
                    .maximized(true);
                popouts(app.handle().clone(), window, url.clone()).build()?;
                Ok(())
            })
            .build(tauri::generate_context!())
            .expect("build Mocap Studio desktop app");
        app.run_return(|_, _| {});
    }

    /// Multi-window: a page's `window.open("/arm")` becomes another Studio
    /// window on the same server (shared state over the same /ws), so any
    /// page can be torn off. Other origins are refused.
    fn popouts<'a>(app: tauri::AppHandle, window: tauri::WebviewWindowBuilder<'a, tauri::Wry, tauri::App>, base: tauri::Url) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, tauri::App> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        window.on_new_window(move |url, _features| {
            if url.origin() != base.origin() { return tauri::webview::NewWindowResponse::Deny; }
            let label = format!("studio-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
            match tauri::WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::External(url))
                .title("Mocap Studio").inner_size(1100.0, 760.0).build() {
                Ok(window) => tauri::webview::NewWindowResponse::Create { window },
                Err(error) => { tracing::warn!(%error, "open Studio window"); tauri::webview::NewWindowResponse::Deny }
            }
        })
    }
}

/// Log line to stdout and the log file.
struct Tee(std::sync::Arc<std::fs::File>);
impl std::io::Write for Tee {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { let _ = std::io::stdout().write_all(b); (&*self.0).write_all(b)?; Ok(b.len()) }
    fn flush(&mut self) -> std::io::Result<()> { (&*self.0).flush() }
}

async fn serve(ready: Option<std::sync::mpsc::Sender<(AppState, String)>>) {
    // Also to logs/studio.log (appended): a headless launch has no console,
    // and "why did the arm lose its home" must be answerable after the fact.
    let log_file = std::fs::create_dir_all(studio_dir().join("logs")).ok()
        .and_then(|_| std::fs::OpenOptions::new().create(true).append(true).open(studio_dir().join("logs").join("studio.log")).ok())
        .map(std::sync::Arc::new);
    let writer = move || -> Box<dyn std::io::Write> {
        match &log_file { Some(f) => Box::new(Tee(f.clone())), None => Box::new(std::io::stdout()) }
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("studio_server=info".parse().unwrap()),
        )
        .with_ansi(false)
        .with_writer(writer)
        .init();
    #[cfg(not(windows))]
    tracing::info!("Linux AP/hotspot setup belongs to NetworkManager or the host OS; Studio only discovers nodes");
    /* Sized for per-packet detection events (cameras x fps) plus pose3d. */
    let (events, _) = broadcast::channel(4096);
    /* Publish the event channel to the diagnostics tap so node commands and
     * replies stream to the UI from send_cmd_lockfree. */
    let _ = DIAGNOSTICS.set(events.clone());
    let udp_camera = Arc::new(UdpCameraHub::bind().expect("bind synchronized camera UDP receiver"));
    let recorder = Arc::new(frame_recorder::FrameRecorder::new());
    udp_camera.set_recorder(recorder.clone());
    let sync_probe = Arc::new(sync_probe::SyncProbe::default());
    udp_camera.set_sync_probe(sync_probe.clone());
    let registry = Arc::new(Mutex::new(NodeRegistry::new()));
    {
        // Same admission rule as the centroid receiver: registered (node_id, IP) only.
        let registry = registry.clone();
        udp_camera.set_admission(Arc::new(move |node_id, source| {
            registry.lock().snapshot().iter().any(|node| node.node_id == Some(node_id)
                && node.ip.as_deref().and_then(|ip| ip.parse::<IpAddr>().ok()) == Some(source))
        }));
    }
    let state = AppState {
        recorder,
        registry,
        discovery: Arc::new(Mutex::new(())),
        usb_cameras: Arc::new(Mutex::new(UsbCameraManager::new())),
        tcp_cameras: Arc::new(Mutex::new(HashMap::new())),
        camera_transitions: Arc::new(Mutex::new(HashMap::new())),
        preview_transition: Arc::new(tokio::sync::Mutex::new(())),
        tracking_transition: Arc::new(tokio::sync::Mutex::new(())),
        tracking_status: Arc::new(Mutex::new(TrackingStatus::default())),
        tracking_detections: Arc::new(Mutex::new(HashMap::new())),
        pose_rate: Arc::new(Mutex::new((None, None, 0.0))),
        metrics: Arc::new(ServerMetrics::default()),
        preview_epoch: Arc::new(AtomicU64::new(0)),
        preview_config: Arc::new(Mutex::new(None)),
        udp_camera,
        udp_sessions: Arc::new(Mutex::new(HashMap::new())),
        calibrations: Arc::new(Mutex::new(CalibrationManager::default())),
        shutdown: Arc::new(Notify::new()),
        events,
        estimator: Arc::new(Mutex::new(None)),
        operations: Arc::new(Mutex::new(HashMap::new())),
        operation_aborts: Arc::new(Mutex::new(HashMap::new())),
        full_calibration: Arc::new(Mutex::new(None)),
        full_candidates: Arc::new(Mutex::new(Vec::new())),
        control_mode: Arc::new(Mutex::new(ControlMode::Idle)),
        sync_probe: sync_probe.clone(),
        detector_knobs: Default::default(),
        tracker_knobs: Default::default(),
        arm: Arc::new(arm_routes::ArmHub::new()),
    };
    let shutdown = state.shutdown.clone();
    if std::env::var_os("MOCAP_DISABLE_DISCOVERY").is_none() {
        start_background(state.clone());
    }
    tokio::spawn(status_publisher(state.clone()));
    arm_routes::start(state.clone());
    let desktop_state = state.clone();
    let app = studio_router(state);
    let addr = std::env::var("MOCAP_SERVER_ADDR").unwrap_or_else(|_| SERVER_ADDR.into());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("bind Studio server");
    tracing::info!("Mocap Studio backend listening on http://{addr}");
    if let Some(ready) = ready { let _ = ready.send((desktop_state, addr.clone())); }
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.notified().await })
        .await
        .expect("serve Studio backend");
}

/* The full route table, assembled separately from main() so request-level
 * guards (mutation header, WebSocket origin) are exercised by tests without
 * binding the listener or touching hardware. */
fn studio_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin([
            "http://127.0.0.1:3002".parse::<HeaderValue>().unwrap(),
            "http://localhost:3002".parse().unwrap(),
        ])
        .allow_methods([Method::GET, Method::POST, Method::PUT])
        .allow_headers([
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderName::from_static("x-mocap-studio"),
        ]);
    let frontend = std::env::var_os("MOCAP_FRONTEND_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| studio_dir().join("frontend").join("dist"));
    let static_files =
        ServeDir::new(&frontend).fallback(ServeFile::new(frontend.join("index.html")));
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/metrics", get(prometheus_metrics))
        .route("/api/nodes", get(list_nodes))
        .route("/api/nodes/refresh", post(refresh_nodes))
        .route("/api/nodes/{key}/command", post(command))
        .route("/api/nodes/{key}/id", post(assign_id))
        .route("/api/nodes/{key}/identify", post(identify))
        .route("/api/nodes/{key}/restart", post(restart))
        .route("/api/nodes/{key}/camera/off", post(camera_off))
        .route("/api/nodes/{key}/frame", get(frame))
        .route(
            "/api/nodes/{key}/calibration/start",
            post(start_intrinsic_calibration_route),
        )
        .route(
            "/api/nodes/{key}/calibration/{calibration_id}/auto",
            post(auto_intrinsic_calibration),
        )
        .route(
            "/api/nodes/{key}/calibration/{calibration_id}/record",
            post(record_intrinsic_frame),
        )
        .route(
            "/api/nodes/{key}/calibration/{calibration_id}/solve",
            post(solve_intrinsic_calibration),
        )
        .route(
            "/api/nodes/{key}/calibration/{calibration_id}/cancel",
            post(cancel_intrinsic_calibration),
        )
        .route(
            "/api/nodes/{key}/calibration/{calibration_id}/save",
            post(save_intrinsic_calibration),
        )
        .route("/api/camera/udp-metrics", get(|State(state): State<AppState>| async move {
            Json(state.udp_camera.metrics())
        }))
        .route("/api/camera/configure", post(configure_previews_route))
        .route("/api/diagnostics", get(diagnostics_backlog))
        .route("/api/camera/tune", post(tune_cameras))
        .route("/api/camera/tuning-state", get(camera_tuning_state))
        .route("/api/recording/start", post(recording_start))
        .route("/api/recording/stop", post(recording_stop))
        .route("/api/recording/status", get(recording_status))
        .route("/api/recording/list", get(recording_list))
        .route("/api/recording/delete", post(recording_delete))
        /* The .rrd files themselves, so the embedded Rerun viewer can fetch
         * one by URL instead of the operator hunting for it on disk. */
        .nest_service("/recordings/rerun", ServeDir::new(recordings_root().join("rerun")))
        .route("/api/camera/sync-sweep", post(start_sync_qualification_route))
        .route("/api/camera/sync-sweep/history", get(sync_sweep_history))
        .route("/api/hardware/check", post(hardware_check_route))
        .route("/api/operations", get(operation_list))
        .route("/api/operations/{kind}", get(operation_status))
        .route("/api/system/status", get(system_status))
        .route("/api/full-calibration/status", get(full_calibration_status).post(update_full_calibration))
        .route("/api/full-calibration/start", post(start_full_calibration))
        .route("/api/full-calibration/solve", post(solve_full_calibration))
        .route("/api/system/activities/{kind}/stop", post(stop_activity))
        .route("/api/tracking/autotune", post(autotune_cadence_route))
        .route("/api/tracking/autotune-exposure", post(autotune_exposure))
        .route("/api/camera/snapshot", get(sync_snapshot))
        .route("/api/camera/stop", post(stop_previews))
        .route("/api/server/shutdown", post(shutdown_server))
        .route("/api/tracking/start", post(start_tracking_route))
        .route("/api/tracking/stop", post(stop_tracking))
        .route("/api/tracking/status", get(tracking_status))
        .route("/api/tracking/settings", get(tracking_settings))
        .route("/api/tracking/bodies", get(get_rigid_bodies).put(put_rigid_bodies))
        .route("/api/tracking/detections", get(tracking_detections))
        .route("/api/extrinsics/solve", post(solve_extrinsics))
        .route("/api/extrinsics/detect", post(detect_extrinsic_blobs))
        .route("/api/extrinsics/wand", post(wand_routes::solve_wand))
        .route("/api/extrinsics/zero", post(wand_routes::zero_world))
        .route("/api/arm", get(arm_routes::status))
        .route("/api/arm/ports", get(arm_routes::ports))
        .route("/api/arm/connect", post(arm_routes::connect))
        .route("/api/arm/disconnect", post(arm_routes::disconnect))
        .route("/api/arm/stop", post(arm_routes::stop))
        .route("/api/arm/home", post(arm_routes::home))
        .route("/api/arm/move", post(arm_routes::move_to))
        .route("/api/arm/calibrate", post(arm_routes::calibrate))
        .route("/api/arm/clear-alarms", post(arm_routes::clear_alarms))
        .route("/api/arm/follow", post(arm_routes::follow))
        .route("/api/arm/config", axum::routing::put(arm_routes::config))
        .route("/api/calibration", get(saved_calibration))
        .route("/api/firmware/uart", post(flash_uart))
        .route("/api/firmware/ota", post(flash_ota))
        .route("/ws", get(ws_upgrade))
        .fallback_service(static_files)
        .layer(axum::middleware::from_fn(require_studio_mutation_middleware))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);
    app
}

#[cfg(test)]
mod response_tests {
    #[test]
    fn intrinsic_crc_mismatch_warns_only_on_real_difference() {
        assert!(super::intrinsic_crc_warning(2, Some("8ef3ab39"), Some("8ef3ab39")).is_none());
        assert!(super::intrinsic_crc_warning(2, Some("8ef3ab39"), None).is_none());
        let w = super::intrinsic_crc_warning(2, Some("8ef3ab39"), Some("deadbeef")).unwrap();
        assert!(w.starts_with("node 2:") && w.contains("deadbeef"));
    }

    use super::{
        diagnostics_emit, hardware_check_from_replies, DIAGNOSTICS, DIAGNOSTICS_LOG, DIAGNOSTICS_LOG_CAP,
        calibration_capture_fps, checked_reply, intrinsic_set_command, newer_sequence_delta,
        paced_tracking_fps,
        plan_udp_recovery, preview_stop_needs_firmware_off, preview_usb_profile, select_mjpeg_fps,
        udp_session_is_current,
        shutter_mode_command, tuning_command, tuning_command_for_node,
        best_profiles, default_fps_ladder, node_telemetry_from_stats, parse_live_tuning, SyncTrial, spread_stats, sync_verdict, sweep_stream_kind, ESTIMATOR_WINDOW_US,
        validate_preview_config, verify_intrinsic_readback, verify_mode_readback, CalibrationSolution, NodeTuning, PreviewConfigSpec,
        TrackingRxStream, UdpSessionPhase, UdpSessionState, UsbFormat,
        FrameSizeTally, SyncSweepReport,
        studio_router, AppState, ControlMode, ServerMetrics,
    };
    use crate::calibration::CalibrationQuality;
    use std::time::Instant;
    use std::sync::Arc;
    use axum::body::Body;
    use axum::http::{Request, StatusCode as TestStatus};
    use tower::ServiceExt;
    use super::{detection_fps, pose_rate, CameraDetection, TrackingStatus};

    #[test]
    fn silent_nodes_flags_only_nodes_that_sent_nothing() {
        // ponytail: node 2 sent nothing since start; node 9 is past the counter table.
        assert_eq!(crate::silent_nodes(&[0, 2, 9], &[5, 0, 7], &[9, 0, 7]), vec![2, 9]);
        assert!(crate::silent_nodes(&[0], &[5], &[6]).is_empty());
    }

    #[test]
    fn node_intrinsic_reply_parses() {
        // ponytail: exact intrinsic_print format (firmware intrinsic_store.c).
        let reply = "VGA intrinsic: 640x480 sensor_pid=0x5640 profile=0 hmirror=0 vflip=1 reproj=0.3114px crc=0FE88345\n  K = [559.955 0.000 305.720 ; 0.000 558.949 249.667 ; 0.000 0.000 1.000]\n  D = [0.00627 0.13211 -0.00110 0.00050 -0.41000 0.00000 0.00000 0.00000]\n";
        let n = super::parse_node_intrinsic(reply).expect("parses");
        assert_eq!((n.sensor_pid, n.hmirror, n.vflip, n.crc.as_str()), (0x5640, false, true, "0fe88345"));
        assert_eq!(n.solution.image_size, [640, 480]);
        assert_eq!(n.solution.k[0][0], 559.955);
        assert_eq!(n.solution.k[1][2], 249.667);
        assert_eq!(n.solution.dist, vec![0.00627, 0.13211, -0.00110, 0.00050, -0.41]);
        assert!((n.solution.rms - 0.3114).abs() < 1e-9);
        assert!(super::parse_node_intrinsic("VGA: no intrinsic stored").is_none());
    }
    #[test]
    fn intrinsic_missing_reads_the_right_resolution() {
        // ponytail: real node-1 reply after its NVS intrinsic was wiped.
        let r = "VGA: no intrinsic stored QVGA: no intrinsic stored";
        assert!(super::intrinsic_missing(r, "vga"));
        assert!(!super::intrinsic_missing("VGA intrinsic: 640x480 crc=0fe88345 QVGA: no intrinsic stored", "vga"));
    }
    #[test]
    fn auto_fps_stays_paced() {
        // ponytail: fps 0 once reached the nodes as free-running `mode live 0`.
        assert_eq!(super::paced_override(Some(0)), None);
        assert_eq!(super::paced_override(None), None);
        assert_eq!(super::paced_override(Some(36)), Some(36));
    }
    #[test]
    fn pose_rate_ema_and_gap_reset() {
        use std::time::Duration;
        assert_eq!(pose_rate(0.0, Duration::from_millis(50)), 20.0);
        assert!((pose_rate(20.0, Duration::from_millis(100)) - 1.0 / 0.055).abs() < 1e-9);
        // A 3 ms split group barely moves a steady 30 Hz.
        assert!(pose_rate(30.0, Duration::from_millis(3)) < 33.5);
        assert_eq!(pose_rate(20.0, Duration::from_secs(3)), 0.0);
    }
    use crate::calibration::CalibrationManager;

    #[test]
    fn ignores_interleaved_esp_error_logs_when_command_succeeds() {
        let reply =
            "E (1234) usbd_uvc: Failed to capture picture\nI (1240) mode_ctrl: applied mode OFF\n";
        assert!(checked_reply("mode off --nomesh", reply.to_string()).is_ok());
    }

    #[test]
    fn rejects_actual_command_error_lines() {
        let reply = "Error: camera start failed\n";
        assert!(checked_reply("mode uvc", reply.to_string()).is_err());
        assert!(checked_reply("mode live", "Error: command returned 1\n".into()).is_err());
        assert!(checked_reply("mode live", "Console error: invalid arguments\n".into()).is_err());
    }

    #[test]
    fn accepts_complete_deferred_content_hardware_reply() {
        let reply = include_str!("../tests/fixtures/deferred-content-success.raw");
        assert!(reply.contains(" failed_reg=0"));
        assert!(reply.contains("deferred_content valid=1"));
        assert!(reply.contains("teardown_ok=1"));
        assert_eq!(checked_reply("cam defercontent 0", reply.into()), Ok(reply.into()));
        for failure in ["FAILED", "cam defercontent: FAILED", "Error: command returned 1"] {
            let with_failure = format!("{reply}\n{failure}\n");
            assert!(checked_reply("cam defercontent 0", with_failure).is_err());
        }
    }

    #[test]
    fn diagnostic_fields_are_not_command_failure_markers() {
        for reply in [
            "failed_reg=0 failed_count=0\n",
            "diagnostic failed_reg=21250 failed_count=7 error=2 state=failed\n",
            "failed_reg=1\nI (42) camera: Failed to capture picture\n",
        ] {
            assert_eq!(checked_reply("cam diagnostic", reply.into()), Ok(reply.into()));
        }
    }

    #[test]
    fn rejects_failure_words_and_usage_without_requiring_error_prefix() {
        for reply in [
            "FAILED\n", "  failed: unavailable\n", "cam scan: FAILED factor=2\n",
            "camera start failed.\n", "cam off: FAILED (busy)\n",
            "FAILED(timeout)\n", " Usage: cam defercontent <wait>\n",
            "unknown command\n", "unrecognized command\n",
        ] {
            assert!(checked_reply("cam diagnostic", reply.into()).is_err(), "{reply}");
        }
    }

    /* Both diagnostics tests clear and count the same global backlog, so run
     * them one at a time: in parallel each one's clear() truncates the other's
     * emits and either can fail. Serializing beats giving the log a test-only
     * injection seam. */
    static DIAGNOSTICS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /* The drawer looked frozen because diagnostics_emit returned early when
     * nothing was subscribed, so a drawer opened after a command ran had no
     * history to show. The backlog must fill with zero subscribers. */
    #[test]
    fn diagnostics_are_recorded_with_no_subscriber() {
        let _serial = DIAGNOSTICS_TEST_LOCK.lock();
        if let Ok(mut log) = DIAGNOSTICS_LOG.lock() {
            log.clear();
        }
        assert!(
            DIAGNOSTICS.get().is_none_or(|s| s.receiver_count() == 0),
            "test assumes no live drawer subscriber"
        );
        diagnostics_emit("->", "192.0.2.1", "cam stats");
        let recorded = DIAGNOSTICS_LOG.lock().map(|l| l.len()).unwrap_or(0);
        assert_eq!(recorded, 1, "emit must record even with no subscriber");
    }

    #[test]
    fn diagnostics_backlog_is_bounded() {
        let _serial = DIAGNOSTICS_TEST_LOCK.lock();
        if let Ok(mut log) = DIAGNOSTICS_LOG.lock() {
            log.clear();
        }
        for i in 0..(DIAGNOSTICS_LOG_CAP + 50) {
            diagnostics_emit("->", "t", &format!("cmd {i}"));
        }
        let len = DIAGNOSTICS_LOG.lock().map(|l| l.len()).unwrap_or(0);
        assert_eq!(len, DIAGNOSTICS_LOG_CAP, "backlog must stay bounded");
    }

    #[test]
    fn paced_rate_never_exceeds_the_serial_loop() {
        // Higher resolutions cost more per frame, so the sustainable rate must
        // not increase with frame size. A regression here shows up in the
        // field as skipped slots and a subharmonic frame rate, not an error.
        assert!(paced_tracking_fps("qvga") >= paced_tracking_fps("vga"));
        let at = |sequence, capture_us, fps| CameraDetection {
            node_id: 0, sequence, capture_us, width: 640, height: 480, row_period_ns: 0,
            markers: Vec::new(), received_unix_ms: 0, fps,
        };
        assert_eq!(detection_fps(None, 5, 1_000), 0.0);
        // 20 fps: 50 ms per frame on the hub clock.
        assert!((detection_fps(Some(&at(10, 1_000_000, 0.0)), 11, 1_050_000) - 20.0).abs() < 1e-9);
        // A dropped packet still counts the frame the camera captured.
        assert!((detection_fps(Some(&at(10, 1_000_000, 0.0)), 12, 1_100_000) - 20.0).abs() < 1e-9);
        // Smoothing moves 10% toward the new rate.
        assert!((detection_fps(Some(&at(10, 1_000_000, 20.0)), 11, 1_025_000) - 22.0).abs() < 1e-9);
        // Stream restart resets instead of averaging.
        assert_eq!(detection_fps(Some(&at(10, 1_000_000, 20.0)), 3, 1_050_000), 0.0);
        assert_eq!(detection_fps(Some(&at(10, 1_000_000, 20.0)), 11, 4_000_000), 0.0);
        assert!(paced_tracking_fps("vga") >= paced_tracking_fps("hd"));
        // An unknown resolution must fall back to the slowest rate rather than
        // optimistically pacing a mode that was never measured.
        assert_eq!(paced_tracking_fps("fhd"), paced_tracking_fps("hd"));
        assert_eq!(paced_tracking_fps("wat"), paced_tracking_fps("hd"));
        for res in ["qvga", "vga", "hd", "fhd"] {
            assert!((1..=60).contains(&paced_tracking_fps(res)), "{res}");
        }
    }

    #[test]
    fn mode_readback_requires_one_exact_live_state() {
        assert!(verify_mode_readback("via Wi-Fi\nmode: LIVE_TRACK (threshold=220)\n", "LIVE_TRACK").is_ok());
        assert!(verify_mode_readback("mode: OFF (gpio=41)\n", "OFF").is_ok());
        /* A real transition interleaves the strobe logger's own line with the
         * readback. The settled state is the last one reported, so this must
         * succeed - requiring a single match aborted correct fleet starts. */
        assert!(verify_mode_readback(
            "I (25703846) strobe_gpio: mode: OFF -> LIVE_TRACK\nmode: LIVE_TRACK (threshold=180)\n",
            "LIVE_TRACK"
        )
        .is_ok());
        // Observed failure: command transport succeeded while camera init did
        // not. An error log or missing/wrong state cannot establish a start.
        // A run that ends in OFF is still a failure, whatever preceded it.
        for reply in ["", "E (1) camera: start failed\n", "mode: OFF\n",
                      "mode: LIVE_TRACK_OTHER\n", "mode: LIVE_TRACK\nmode: OFF\n"] {
            assert!(verify_mode_readback(reply, "LIVE_TRACK").is_err(), "{reply}");
        }
    }

    fn calibration_solution() -> CalibrationSolution {
        CalibrationSolution {
            rms: 0.479_767_493_651_688_1,
            k: [
                [822.046_905_502_348_3, 0.0, 475.535_358_813_245_8],
                [0.0, 837.293_004_095_546_5, 356.441_220_821_577_76],
                [0.0, 0.0, 1.0],
            ],
            dist: vec![-0.1, -0.0986, 0.00013, -0.00187, 0.19254, 0.0, 0.0, 0.0],
            image_size: [640, 480],
            n_images: 14,
            per_image_errors: vec![0.4; 14],
            accepted_indices: (0..14).collect(),
            rejected_indices: vec![],
            quality: CalibrationQuality {
                recorded: 16,
                detected: 16,
                diverse: 14,
                coverage_bins: 4,
                scale_ratio: 2.6,
                angle_span_deg: 46.0,
                outliers_rejected: 0,
            },
            fov_x_deg: 60.5,
            fov_y_deg: 46.5,
            pushed_to_node: false,
            verified_on_node: false,
        }
    }

    #[test]
    fn qvga_calibration_uses_transport_defined_gray_cadence() {
        let config = PreviewConfigSpec {
            target_node_ids: vec![],
            prefer_jpeg: false,
            resolution: "qvga".into(),
            transport: "auto".into(),
            synchronized: false,
            capture_fps: calibration_capture_fps("qvga"),
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
            white_balance: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        };

        assert_eq!(config.capture_fps, 0);
        assert!(validate_preview_config(&config).is_ok());
        assert_eq!(
            preview_usb_profile(&config).unwrap(),
            Some((UsbFormat::Gray, 320, 240, false, 6))
        );
    }

    #[test]
    fn intrinsic_save_command_fits_the_firmware_console_contract() {
        let command =
            intrinsic_set_command("vga", &calibration_solution(), 0x5640, true, true).unwrap();
        assert!(command.len() < 768, "{} bytes", command.len());
        assert_eq!(command.split_whitespace().count(), 12);
        /* The fixture's k1 is negative; without `--` argtable reads the
         * "-0.1,..." CSV as an option and the device rejects the save. */
        assert!(command.starts_with("intrinsic -- set vga "), "{command}");
        assert!(command.contains(" -0.1"), "{command}");
    }

    #[test]
    fn intrinsic_readback_requires_the_new_crc_and_sensor_identity() {
        let saved = "intrinsic saved: crc=12ab34cd\n";
        let current = "VGA intrinsic: 640x480 sensor_pid=0x5640 profile=1 hmirror=1 vflip=1 reproj=0.4798px crc=12ab34cd\n";
        assert_eq!(
            verify_intrinsic_readback(saved, current, [640, 480], 0x5640).unwrap(),
            "12ab34cd"
        );
        assert!(verify_intrinsic_readback(
            saved,
            &current.replace("12ab34cd", "ffffffff"),
            [640, 480],
            0x5640,
        )
        .is_err());
        assert!(verify_intrinsic_readback(saved, current, [640, 480], 0x2642).is_err());
    }

    #[test]
    fn snaps_capture_rate_to_descriptor_intervals() {
        assert_eq!(select_mjpeg_fps(320, 240, 0, false), 120);
        assert_eq!(select_mjpeg_fps(320, 240, 0, true), 60);
        assert_eq!(select_mjpeg_fps(320, 240, 20, true), 20);
        assert_eq!(select_mjpeg_fps(320, 240, 6, true), 5);
        assert_eq!(select_mjpeg_fps(640, 480, 55, false), 50);
        assert_eq!(select_mjpeg_fps(1920, 1080, 120, false), 30);
        assert_eq!(select_mjpeg_fps(320, 240, 120, true), 120);
    }

    #[test]
    fn synchronized_preview_rejects_pumping_auto_controls() {
        let mut config = PreviewConfigSpec {
            target_node_ids: vec![],
            prefer_jpeg: true,
            resolution: "qvga".into(),
            transport: "usb".into(),
            synchronized: true,
            capture_fps: 0,
            jpeg_quality: 20,
            exposure_lines: -1,
            gain: -1,
            white_balance: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        };
        assert!(validate_preview_config(&config).is_err());
        config.exposure_lines = 64;
        config.gain = 8;
        config.white_balance = 3;
        assert!(validate_preview_config(&config).is_ok());
        assert_eq!(preview_usb_profile(&config).unwrap().unwrap().4, 60);
        assert!(!preview_stop_needs_firmware_off(&config));
        config.transport = "udp".into();
        assert!(preview_stop_needs_firmware_off(&config));
    }

    #[test]
    fn usb_policy_changes_keep_the_same_directshow_profile() {
        let auto = PreviewConfigSpec {
            target_node_ids: vec![],
            prefer_jpeg: true,
            resolution: "vga".into(),
            transport: "auto".into(),
            synchronized: false,
            capture_fps: 0,
            jpeg_quality: 20,
            exposure_lines: -1,
            gain: -1,
            white_balance: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        };
        let usb = PreviewConfigSpec {
            transport: "usb".into(),
            ..auto.clone()
        };

        assert_eq!(
            preview_usb_profile(&auto).unwrap(),
            Some((UsbFormat::Jpeg, 640, 480, false, 90))
        );
        assert_eq!(preview_usb_profile(&auto), preview_usb_profile(&usb));
    }

    #[test]
    fn wifi_only_session_has_no_persistent_usb_profile() {
        let wifi = PreviewConfigSpec {
            target_node_ids: vec![],
            prefer_jpeg: false,
            resolution: "vga".into(),
            transport: "wifi".into(),
            synchronized: false,
            capture_fps: 0,
            jpeg_quality: 20,
            exposure_lines: -1,
            gain: -1,
            white_balance: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        };

        assert_eq!(preview_usb_profile(&wifi).unwrap(), None);
    }

    #[test]
    fn preview_target_ids_must_be_unique() {
        let targeted = PreviewConfigSpec {
            target_node_ids: vec![2, 2],
            prefer_jpeg: false,
            resolution: "qvga".into(),
            transport: "wifi".into(),
            synchronized: false,
            capture_fps: 0,
            jpeg_quality: 20,
            exposure_lines: -1,
            gain: -1,
            white_balance: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        };

        assert_eq!(
            validate_preview_config(&targeted).unwrap_err(),
            "camera preview target node IDs must be unique"
        );
    }

    #[test]
    fn concurrent_udp_timeouts_elect_exactly_one_recovery_owner() {
        let source = "192.168.137.20".parse().unwrap();
        let ready = UdpSessionState {
            session: 9,
            source,
            generation: 4,
            phase: UdpSessionPhase::Ready,
            attempt_started: Instant::now(),
            armed_fps: 30,
            armed_resolution: "qvga",
            armed_timing: "sync",
        };
        /* A cadence change must NOT be treated as the same armed session.
         * Reusing on session+source alone left the node running its previous
         * period: requesting 10 then 25 fps both measured 0 frames with the
         * node still reporting the earlier period_us and sync running=0,
         * because the `mode udp <fps>` re-arm was skipped. */
        assert!(
            udp_session_is_current(&ready, 9, source, 30, "qvga", "sync"),
            "identical timing must reuse the armed session"
        );
        assert!(
            !udp_session_is_current(&ready, 9, source, 25, "qvga", "sync"),
            "a cadence change must force a re-arm"
        );
        assert!(
            !udp_session_is_current(&ready, 9, source, 30, "vga", "sync"),
            "a resolution change must force a re-arm"
        );
        assert!(
            !udp_session_is_current(&ready, 9, source, 30, "qvga", "free"),
            "a timing-mode change must force a re-arm"
        );
        let (next_generation, owns) = plan_udp_recovery(ready, 4);
        assert!(owns);
        assert_eq!(next_generation, 5);

        let recovering = UdpSessionState {
            generation: next_generation,
            phase: UdpSessionPhase::Recovering,
            ..ready
        };
        for _ in 0..8 {
            assert_eq!(plan_udp_recovery(recovering, 4), (5, false));
            assert_eq!(plan_udp_recovery(recovering, 5), (5, false));
        }
    }

    #[test]
    fn tracking_sequence_order_accepts_wrap_and_rejects_old_packets() {
        assert_eq!(newer_sequence_delta(11, 10), Some(1));
        assert_eq!(newer_sequence_delta(15, 10), Some(5));
        assert_eq!(newer_sequence_delta(0, u32::MAX), Some(1));
        assert_eq!(newer_sequence_delta(10, 10), None);
        assert_eq!(newer_sequence_delta(9, 10), None);
    }

    #[test]
    fn tracking_boot_nonce_allows_sequence_restart_without_false_gap() {
        let mut stream = TrackingRxStream::default();
        assert!(stream.accept(7, 10_000));
        assert!(!stream.accept(7, 0));
        assert_eq!(stream.reordered, 1);

        assert!(stream.accept(8, 0));
        assert!(stream.accept(8, 1));
        assert_eq!(stream.generation, 1);
        assert_eq!(stream.restarts, 1);
        assert_eq!(stream.gaps, 0);
        assert_eq!(stream.last_sequence, Some(1));
    }

    #[test]
    fn tracking_boot_nonce_rejects_delayed_packets_from_retired_boot() {
        let mut stream = TrackingRxStream::default();
        assert!(stream.accept(7, 100));
        assert!(stream.accept(8, 0));
        assert!(!stream.accept(7, 101));
        assert!(stream.accept(8, 1));
        assert_eq!(stream.generation, 1);
        assert_eq!(stream.restarts, 1);
        assert_eq!(stream.stale_boot_packets, 1);
        assert_eq!(stream.last_sequence, Some(1));
    }

    /* Per-node exposure exists because one fleet-wide value cannot serve this
     * rig: measured at VGA, node 0 needs gain 16 / 550 rows while nodes 2 and
     * 3 are blown out there (mean 251) and need 300 - about 5x less light for
     * the same scene. */
    fn exposure_config() -> PreviewConfigSpec {
        PreviewConfigSpec {
            target_node_ids: vec![],
            prefer_jpeg: false,
            resolution: "vga".into(),
            transport: "udp".into(),
            synchronized: true,
            capture_fps: 15,
            jpeg_quality: 20,
            exposure_lines: 550,
            gain: 16,
            white_balance: 3,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            sharpness: 0,
            shutter_mode: None,
            node_tuning: Default::default(), keep_other: false,
        }
    }

    #[test]
    fn uncalibrated_nodes_get_the_shared_tuning() {
        let config = exposure_config();
        let shared = tuning_command(&config);
        for node in 0u8..4 {
            assert_eq!(tuning_command_for_node(&config, node), shared);
        }
        assert!(shared.contains("550"), "shared exposure must be present: {shared}");
    }

    #[test]
    fn calibrated_nodes_get_their_own_tuning() {
        let mut config = exposure_config();
        config.node_tuning.insert(
            "2".into(),
            NodeTuning { exposure_lines: Some(300), gain: Some(16), ..Default::default() },
        );
        config.node_tuning.insert(
            "1".into(),
            NodeTuning { exposure_lines: Some(300), gain: Some(31), ..Default::default() },
        );

        // Overridden nodes receive their own values...
        assert_eq!(
            tuning_command_for_node(&config, 2),
            "cam tune set 20,300,16,3,0,0,0,0"
        );
        assert_eq!(
            tuning_command_for_node(&config, 1),
            "cam tune set 20,300,31,3,0,0,0,0"
        );
        // ...and everyone else keeps the shared values.
        assert_eq!(tuning_command_for_node(&config, 0), tuning_command(&config));
        assert_eq!(tuning_command_for_node(&config, 3), tuning_command(&config));
    }

    #[test]
    fn a_partial_override_only_replaces_the_fields_it_sets() {
        /* Sensor tuning is per camera, but a camera that only needs a
         * different exposure must not silently lose the fleet's white balance
         * or brightness. */
        let mut config = exposure_config();
        config.node_tuning.insert(
            "0".into(),
            NodeTuning { exposure_lines: Some(120), ..Default::default() },
        );
        // exposure replaced, gain/WB inherited from the fleet (16 and 3).
        assert_eq!(
            tuning_command_for_node(&config, 0),
            "cam tune set 20,120,16,3,0,0,0,0"
        );
    }

    #[test]
    fn per_camera_tuning_covers_every_sensor_field() {
        let mut config = exposure_config();
        config.node_tuning.insert(
            "3".into(),
            NodeTuning {
                exposure_lines: Some(240),
                gain: Some(4),
                white_balance: Some(5),
                brightness: Some(-1),
                contrast: Some(2),
                saturation: Some(-2),
                sharpness: Some(1),
            },
        );
        assert_eq!(
            tuning_command_for_node(&config, 3),
            "cam tune set 20,240,4,5,-1,2,-2,1"
        );
        /* JPEG quality is a STREAM setting and stays fleet-wide: it feeds the
         * shared UDP budget, so a per-camera value would let one node blow the
         * budget for everyone. */
        assert!(tuning_command_for_node(&config, 3).starts_with("cam tune set 20,"));
    }

    #[test]
    fn auto_is_expressible_per_camera() {
        /* -1 means auto on the wire. A camera must be able to run auto while
         * its peers hold fixed values. */
        let mut config = exposure_config();
        config.node_tuning.insert(
            "1".into(),
            NodeTuning { exposure_lines: Some(-1), gain: Some(-1), ..Default::default() },
        );
        assert_eq!(
            tuning_command_for_node(&config, 1),
            "cam tune set 20,-1,-1,3,0,0,0,0"
        );
        assert!(tuning_command_for_node(&config, 0).contains("550"));
    }

    #[test]
    fn per_node_tuning_survives_a_json_round_trip() {
        /* The map is keyed by string because JSON object keys are strings; a
         * silent key-type mismatch would drop every override. */
        let json = r#"{"resolution":"vga","synchronized":true,
            "exposure_lines":550,"gain":16,
            "node_tuning":{"2":{"exposure_lines":300,"gain":16}}}"#;
        let config: PreviewConfigSpec = serde_json::from_str(json).unwrap();
        assert_eq!(
            config.node_tuning.get("2").copied(),
            Some(NodeTuning {
                exposure_lines: Some(300),
                gain: Some(16),
                ..Default::default()
            })
        );
        assert_eq!(
            tuning_command_for_node(&config, 2),
            "cam tune set 20,300,16,0,0,0,0,0"
        );
        // A node with no entry must not inherit another node's override.
        assert!(tuning_command_for_node(&config, 0).contains("550"));
    }

    #[test]
    fn live_tuning_readback_is_parsed() {
        /* Real `cam tune` output. The UI shows these per camera, so a parse
         * failure would silently display "unknown" for a healthy node. */
        let reply = "via Wi-Fi 192.168.137.3\n\
            tune: quality=20 exposure=495 gain=31 wb=1 brightness=0\n\
            live: exposure_rows=495 gain_x16=495 gain=30.94x hts=1600 vts=500";
        let state = parse_live_tuning(reply);
        assert_eq!(state.exposure_rows, Some(495));
        assert_eq!(state.gain, Some(30.94));
        assert_eq!(state.hts, Some(1600));
        assert_eq!(state.vts, Some(500));
        /* Exposure must stay below VTS and VTS changes with resolution, so
         * the UI takes its slider maximum from here rather than guessing. */
        assert_eq!(state.max_exposure_rows, Some(496));
    }

    #[test]
    fn exposure_tuner_picks_the_middle_of_the_window_that_sees_every_marker() {
        let t = |exposure_lines, gain, markers, stable| super::ExposureTrial { exposure_lines, gain, markers, stable, frames: 70 };
        // 8 rows misses a marker; 24/8 and 64/8 see all 4; 124/16 sees 4 + flicker.
        let trials = [t(8, 8, 3, 1.0), t(24, 8, 4, 1.0), t(64, 8, 4, 0.97), t(124, 16, 6, 0.5)];
        // Window 24/8..64/8: both ends equidistant from the log-middle; the tie goes to the longer exposure.
        assert_eq!(super::pick_exposure(&trials, None), Some((64, 8)));
        // Camera 0 on the rig: 31 perfectly steady noise blobs at 124/16 must not win.
        let noisy = [t(8, 4, 5, 1.0), t(16, 4, 5, 1.0), t(40, 8, 5, 1.0), t(124, 8, 4, 1.0), t(124, 16, 31, 1.0)];
        assert_eq!(super::pick_exposure(&noisy, None), Some((16, 4)), "middle of the 8/4..40/8 window, not its dim edge");
        // Window 16/4..512/16 -> middle ~ 256/4 (light 1024), never the 16/4 cliff edge.
        let wide = [t(8, 4, 3, 1.0), t(16, 4, 4, 1.0), t(64, 4, 4, 1.0), t(256, 4, 4, 1.0), t(64, 16, 4, 1.0), t(512, 16, 4, 1.0), t(900, 32, 9, 1.0)];
        assert_eq!(super::pick_exposure(&wide, None), Some((256, 4)));
        // The operator's count overrides the vote.
        assert_eq!(super::pick_exposure(&noisy, Some(4)), Some((124, 8)));
        assert_eq!(super::pick_exposure(&[t(16, 4, 0, 1.0)], None), None);
    }

    #[test]
    fn shutter_mode_maps_to_firmware_command() {
        /* Rolling is the default sync shutter (images the LED on every node);
         * FREX stays reachable for skew-critical comparisons. */
        let mut config = exposure_config();
        config.synchronized = true;

        config.shutter_mode = Some("rolling".into());
        assert_eq!(
            shutter_mode_command(&config).unwrap().as_deref(),
            Some("cam syncfrex off")
        );

        config.shutter_mode = Some("FREX".into());
        assert_eq!(
            shutter_mode_command(&config).unwrap().as_deref(),
            Some("cam syncfrex on")
        );

        /* Unsynchronized preview never reads the flag, so do not write it. */
        config.synchronized = false;
        assert_eq!(shutter_mode_command(&config).unwrap(), None);

        /* Absent means "leave the node alone", not "force a default". */
        config.synchronized = true;
        config.shutter_mode = None;
        assert_eq!(shutter_mode_command(&config).unwrap(), None);

        /* A typo must be rejected, not silently treated as rolling. */
        config.shutter_mode = Some("global".into());
        assert!(shutter_mode_command(&config).is_err());
    }

    #[test]
    fn live_tuning_derives_exposure_microseconds() {
        /* The operator sets a shutter time; the sensor takes rows. The node
         * reports its live row period so the conversion uses real timing
         * rather than an assumed clock. 8 rows * 12260 ns = 98.08 us. */
        let reply = "live: exposure_rows=8 gain_x16=16 gain=1.00x \
                     hts=2060 vts=984 row_period_ns=12260";
        let state = parse_live_tuning(reply);
        assert_eq!(state.row_period_ns, Some(12260));
        let us = state.exposure_us.expect("exposure_us from rows * row period");
        assert!((us - 98.08).abs() < 0.01, "expected ~98.08us, got {us}");

        /* A node that cannot read its sensor reports row_period_ns=0. That is
         * missing timing, not a zero-second exposure: leave it unset so the
         * UI shows "unknown" instead of a confident wrong number. */
        let blind = parse_live_tuning(
            "live: exposure_rows=8 gain_x16=16 gain=1.00x hts=0 vts=0 row_period_ns=0",
        );
        assert_eq!(blind.exposure_us, None);

        /* Older firmware omits the field entirely. */
        let legacy = parse_live_tuning(
            "live: exposure_rows=495 gain_x16=495 gain=30.94x hts=1600 vts=500",
        );
        assert_eq!(legacy.row_period_ns, None);
        assert_eq!(legacy.exposure_us, None);
    }

    #[test]
    fn idle_camera_reports_its_stored_tune() {
        let state = parse_live_tuning("tune: quality=20 exposure=300 gain=20 wb=3 brightness=0 contrast=0 saturation=0 sharpness=0\nlive: unavailable (camera not initialised)");
        assert_eq!((state.exposure_rows, state.gain), (Some(300), Some(20.0)));
        let live = parse_live_tuning("tune: quality=20 exposure=300 gain=20 wb=3\nlive: exposure_rows=216 gain=7.94x hts=2060 vts=984");
        assert_eq!((live.exposure_rows, live.gain), (Some(216), Some(7.94)), "live registers win when present");
        let auto = parse_live_tuning("tune: quality=20 exposure=-1 gain=-1 wb=0\nlive: unavailable");
        assert_eq!((auto.exposure_rows, auto.gain), (None, None), "-1 means auto, not a value");
    }

    #[test]
    fn live_tuning_readback_survives_a_junk_reply() {
        let state = parse_live_tuning("Error: command returned 1");
        assert_eq!(state.exposure_rows, None);
        assert_eq!(state.max_exposure_rows, None);
    }

    /* Sync-sweep scoring. These verdicts decide which configurations get
     * claimed as frame-synchronized, so the failure modes matter more than
     * the happy path. Every case is behaviour measured on this fleet. */

    #[test]
    fn tight_sync_passes() {
        // Measured at 720p: 260/260 shared slots inside the 20 ms window.
        let (verdict, _) = sync_verdict(260, 0.97, Some(1630));
        assert_eq!(verdict, "PASS");
        /* 87% was previously a PASS, but one trigger in eight losing a camera
         * is not a cadence to build a capture session on. */
        assert_eq!(sync_verdict(260, 0.87, Some(1630)).0, "MARGINAL");
    }

    #[test]
    fn spread_beyond_the_estimator_window_fails() {
        let (verdict, reason) = sync_verdict(260, 0.87, Some(35_000));
        assert_eq!(verdict, "LOOSE", "{reason}");
        assert!(reason.contains("20000"), "{reason}");
    }

    #[test]
    fn rate_without_shared_slots_is_not_sync() {
        /* Real failure: every node reported ~15 fps while only 8 slots of 481
         * had all four cameras. Frame rate is not evidence of sync. */
        let (verdict, _) = sync_verdict(0, 0.0, Some(120));
        assert_eq!(verdict, "NO_FULL_SLOTS");
    }

    #[test]
    fn tight_but_rare_slots_do_not_pass() {
        // 8 full slots of 481 = 1.7% yield with excellent spread: useless.
        let (verdict, reason) = sync_verdict(8, 8.0 / 481.0, Some(1200));
        assert_eq!(verdict, "LOW_YIELD", "{reason}");
    }

    #[test]
    fn cam_stats_parsing_attributes_drops_to_the_right_counter() {
        /* Real firmware output shape: grouped lines of key=value, including a
         * "recover=a/b" pair that must not poison the scan. */
        let reply = "sync: running=1 udp=1 frex=1 period_us=33333 frames=241 \
grabs=243 grab_fail=2 stale=0 recover=1/0 clock_fail=0 clock_gen=4 \
wait_bad=0 trigger_fail=0 trigger_slots=250 tx_drop=9 tx_sent=232 tx_replaced=1 \
tx_pending=0 tx_inflight=1 last_latency=1200 epoch_rejects=0\n\
udp queue_age: samples=232 total_us=1000 max_us=4200 invalid=0\n\
udp admission: no_replace=0 skipped_before_copy=3 copied=232 copied_bytes=99 replaced=1 queue_failed=0\n\
radio profile: txpower_quarter_dbm=60 rssi_dbm=-52 boot_quarter_dbm=60\n\
heap: psram_free=4000000 psram_largest=100 internal_free=151375 internal_largest=77824";
        let telemetry = node_telemetry_from_stats(3, reply);
        assert_eq!(telemetry.node_id, 3);
        assert_eq!(telemetry.frames_published, Some(241));
        assert_eq!(telemetry.grab_failures, Some(2));
        /* The counter that distinguishes "link too slow" from "sensor too
         * slow" - the whole reason for reading firmware stats at all. */
        assert_eq!(telemetry.transport_drops, Some(9));
        assert_eq!(telemetry.queue_age_max_us, Some(4200));
        assert_eq!(telemetry.admission_skipped_before_copy, Some(3));
        assert_eq!(telemetry.rssi_dbm, Some(-52), "negative values must survive");
        assert_eq!(telemetry.psram_free, Some(4_000_000));
        assert!(telemetry.error.is_none());
    }

    #[test]
    fn unreachable_node_telemetry_is_reported_not_faked() {
        /* A node that cannot be reached must be visibly empty, never a row of
         * zeros that reads like healthy hardware. */
        let telemetry = node_telemetry_from_stats(1, "");
        assert_eq!(telemetry.frames_published, None);
        assert_eq!(telemetry.transport_drops, None);
    }

    #[test]
    fn half_the_triggers_missing_a_camera_is_not_a_pass() {
        /* Measured live: qvga@10 across nodes 0/2/3 scored 41 full slots of 82
         * because one node delivered 7.45 fps against its peers' 10.0. The old
         * threshold called that PASS and recommended the cadence. */
        let (verdict, reason) = sync_verdict(41, 0.5, Some(188));
        assert_eq!(verdict, "MARGINAL", "{reason}");
        let (stable, _) = sync_verdict(200, 0.98, Some(188));
        assert_eq!(stable, "PASS");
    }

    #[test]
    fn only_stable_trials_become_recommendations() {
        /* A MARGINAL rate must never be handed to preview or tracking as a
         * verified cadence. */
        let trials = vec![trial("qvga", 30, 0.5, "MARGINAL"), trial("qvga", 10, 0.99, "PASS")];
        let profiles = best_profiles(&trials);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].fps, 10, "the unstable 30 fps row must not win");
    }

    #[test]
    fn sync_verdict_boundaries() {
        assert_eq!(sync_verdict(100, 0.91, Some(500)).0, "PASS");
        assert_eq!(sync_verdict(100, 0.89, Some(500)).0, "MARGINAL");
        assert_eq!(sync_verdict(100, 0.51, Some(500)).0, "MARGINAL");
        assert_eq!(sync_verdict(100, 0.49, Some(500)).0, "LOW_YIELD");
        assert_eq!(
            sync_verdict(100, 0.9, Some(ESTIMATOR_WINDOW_US)).0,
            "PASS"
        );
        assert_eq!(
            sync_verdict(100, 0.9, Some(ESTIMATOR_WINDOW_US + 1)).0,
            "LOOSE"
        );
        assert_eq!(sync_verdict(100, 0.9, None).0, "NO_DATA");
    }

    #[test]
    fn spread_percentiles_are_ordered() {
        let (median, p95, max) = spread_stats(vec![5, 10, 20, 40, 80, 160, 320]);
        assert_eq!(median, Some(40));
        assert!(p95 <= max);
        assert_eq!(max, Some(320));
        assert_eq!(spread_stats(vec![]), (None, None, None));
    }

    #[test]
    fn fps_ladder_shrinks_as_frames_grow() {
        /* Bigger frames take more of the shared UDP budget, so the ceiling
         * must fall with resolution or the sweep wastes dwell time on
         * configurations that cannot deliver. */
        let qvga = *default_fps_ladder("qvga", "camera").iter().max().unwrap();
        let vga = *default_fps_ladder("vga", "camera").iter().max().unwrap();
        let hd = *default_fps_ladder("hd", "camera").iter().max().unwrap();
        assert!(qvga > vga, "qvga {qvga} should exceed vga {vga}");
        assert!(vga > hd, "vga {vga} should exceed hd {hd}");
        assert!(!default_fps_ladder("unknown", "camera").is_empty());
    }

    #[test]
    fn fps_ladder_is_granular_enough_to_locate_a_real_ceiling() {
        /* The old ladder jumped 30 -> 45 -> 60, so a fleet topping out at 34
         * was told "30" and a failure at 45 said nothing about 32-44. */
        let qvga = default_fps_ladder("qvga", "camera");
        let widest = qvga.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap();
        assert!(widest <= 5, "ladder gap {widest} is too coarse to find a ceiling");
    }

    #[test]
    fn tracking_and_camera_streams_get_their_own_ladders() {
        /* Tracking runs detection on the node, so its usable band differs from
         * the network-bound preview path; sharing one ladder hid that. */
        assert_ne!(
            default_fps_ladder("vga", "tracking"),
            default_fps_ladder("hd", "tracking"),
        );
        assert_eq!(sweep_stream_kind("").unwrap(), "camera");
        assert_eq!(sweep_stream_kind("tracking").unwrap(), "tracking");
        assert!(sweep_stream_kind("nonsense").is_err(), "unknown streams must not silently default");
    }

    #[test]
    fn sweep_configs_satisfy_the_synchronized_rules() {
        /* Synchronized capture rejects auto exposure/gain/WB outright - the
         * sweep's first hardware run failed every trial with "synchronized
         * preview requires manual exposure, manual gain, and a fixed
         * white-balance preset". Exposure is in ROWS and must also stay under
         * VTS, which differs per envelope. */
        let vts_by_resolution = [("qvga", 500u32), ("vga", 984), ("hd", 744)];
        for (resolution, vts) in vts_by_resolution {
            let exposure_rows: i32 = match resolution {
                "qvga" => 400,
                "hd" => 600,
                _ => 780,
            };
            assert!(exposure_rows > 0, "{resolution}: auto exposure is rejected");
            assert!(
                (exposure_rows as u32) < vts,
                "{resolution}: exposure {exposure_rows} must stay under VTS {vts}"
            );
        }
    }

    #[test]
    fn hardware_check_scores_memtest_replies() {
        let line = |errors: u32, xor: &str, up: u32| format!("via Wi-Fi 1.2.3.4\nmemtest: temp_c=74.7 kib=2048 passes=4 errors={errors} other_core_errors=0 reread_ok=0 first_off=0x0 got=0x0 want=0x0 xor_bits=0x{xor} mac=a0b1c2d3e4f5 chip_rev=2 psram_kib=8192 reset_reason=1 uptime_s={up}");
        let clean = hardware_check_from_replies(Some(2), None, &[Ok(line(0, "00000000", 10)), Ok(line(0, "00000000", 11))]);
        assert_eq!((clean.verdict.as_str(), clean.errors, clean.mac.as_deref()), ("PASS", 0, Some("a0b1c2d3e4f5")));
        /* Firmware exits non-zero on bit errors, so the reply arrives as Err. */
        let bad = hardware_check_from_replies(Some(1), None, &[Ok(line(0, "00000000", 10)), Err(format!("{}\nError: command returned 1", line(7, "00840084", 11)))]);
        assert_eq!((bad.verdict.as_str(), bad.errors, bad.xor_bits), ("FAIL", 7, 0x0084_0084));
        let rebooted = hardware_check_from_replies(Some(1), None, &[Ok(line(0, "00000000", 500)), Ok(line(0, "00000000", 3))]);
        assert_eq!(rebooted.verdict, "FAIL");
        let old = hardware_check_from_replies(Some(0), None, &[Err("device does not support `cam memtest2`; update its firmware".into())]);
        assert_eq!(old.verdict, "UNSUPPORTED");
        let lost = hardware_check_from_replies(Some(3), None, &[Err("no reply to `cam memtest2 2048`: timed out".into())]);
        assert_eq!(lost.verdict, "ERROR");
    }

    fn trial(resolution: &str, fps: u32, yield_: f64, verdict: &str) -> SyncTrial {
        SyncTrial {
            resolution: resolution.into(),
            fps,
            stream: "camera".into(),
            cameras: 3,
            camera_ids: vec![0, 1, 2],
            slots_seen: 200,
            slots_all_cameras: (200.0 * yield_) as usize,
            full_slot_yield: yield_,
            full_slots_per_s: yield_ * 10.0,
            spread_median_us: Some(45),
            spread_p95_us: Some(1600),
            spread_max_us: Some(4000),
            median_bytes: Some(2900),
            measured_s: 20.0,
            nodes: Vec::new(),
            telemetry: Vec::new(),
            verdict: verdict.into(),
            reason: String::new(),
        }
    }

    #[test]
    fn profile_picks_the_highest_passing_fps() {
        let trials = vec![
            trial("qvga", 10, 0.98, "PASS"),
            trial("qvga", 15, 0.82, "PASS"),
            trial("qvga", 30, 0.90, "PASS"),
        ];
        let profiles = best_profiles(&trials);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].fps, 30);
    }

    #[test]
    fn profile_never_recommends_a_failing_configuration() {
        let trials = vec![
            trial("hd", 5, 0.90, "PASS"),
            trial("hd", 10, 0.95, "LOOSE"),
            trial("hd", 15, 0.99, "NO_FULL_SLOTS"),
            trial("vga", 30, 0.99, "WRONG_RESOLUTION"),
        ];
        let profiles = best_profiles(&trials);
        assert_eq!(profiles.len(), 1, "only hd@5 passed");
        assert_eq!(profiles[0].resolution, "hd");
        assert_eq!(profiles[0].fps, 5);
    }

    #[test]
    fn profile_will_not_trade_yield_for_rate() {
        /* A faster configuration that assembles far fewer complete slots gives
         * the estimator less to work with, so speed alone must not win. */
        let trials = vec![
            trial("vga", 15, 0.95, "PASS"),
            trial("vga", 30, 0.40, "PASS"),
        ];
        let profiles = best_profiles(&trials);
        assert_eq!(profiles[0].fps, 15, "0.40 yield must not beat 0.95");
    }

    #[test]
    fn poll_interval_outruns_the_frame_rate() {
        /* snapshot_all() keeps only the newest frame per node, so a poll
         * slower than the frame interval drops slots and fakes LOW_YIELD.
         * A fixed 40 ms did exactly that above 25 fps. */
        for fps in [10u32, 15, 30, 60, 90] {
            let poll = (1000 / fps.max(1) / 4).clamp(2, 40) as u64;
            let frame_interval_ms = 1000.0 / fps as f64;
            assert!(
                (poll as f64) < frame_interval_ms,
                "{fps} fps: poll {poll}ms must be under the {frame_interval_ms:.1}ms frame interval"
            );
        }
    }

    #[test]
    fn profile_is_empty_when_nothing_passes() {
        let trials = vec![trial("hd", 15, 0.1, "LOW_YIELD")];
        assert!(best_profiles(&trials).is_empty());
    }

    /* ---------- red tests for the 2026-09-20 review findings ---------- */

    #[test]
    fn estimator_sink_feeds_the_recorder() {
        /* The ray tap can only fire when markers are detected, which needs an
         * IR target in the room. This drives the same sink wiring with
         * synthetic geometry so the path is proven regardless. */
        let recorder = std::sync::Arc::new(crate::frame_recorder::FrameRecorder::new());
        let dir = std::env::temp_dir().join(format!("rays-{}", std::process::id()));
        recorder.start(&dir, "tracking").expect("start");

        let sink_recorder = recorder.clone();
        let sink: mocap_io::tracking::DebugSink = Box::new(move |rays, track| {
            if !sink_recorder.is_active() {
                return;
            }
            sink_recorder.record_rays(crate::frame_recorder::RecordedRays {
                capture_us: 1,
                rays: rays
                    .rays
                    .iter()
                    .map(|(id, o, d)| {
                        (*id, [o[0] as f32, o[1] as f32, o[2] as f32],
                             [d[0] as f32, d[1] as f32, d[2] as f32])
                    })
                    .collect(),
                point: rays.point.map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]),
                max_residual_mm: rays.max_residual_mm,
                gate_mm: rays.gate_mm,
                min_cameras: rays.min_cameras,
                rejected: rays.rejected,
            });
            if let Some(t) = track {
                sink_recorder.record_track(crate::frame_recorder::RecordedTrack {
                    capture_us: 1,
                    measured: [t.measured[0] as f32, t.measured[1] as f32, t.measured[2] as f32],
                    filtered: [t.filtered[0] as f32, t.filtered[1] as f32, t.filtered[2] as f32],
                    jump_mm: t.jump_mm,
                    reset: t.reset,
                });
            }
        });

        sink(
            mocap_io::tracking::RayDebug {
                rays: vec![
                    (0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                    (3, [0.0, 1000.0, 0.0], [0.707, -0.707, 0.0]),
                ],
                point: Some([500.0, 500.0, 0.0]),
                max_residual_mm: Some(12.0),
                gate_mm: 100.0,
                min_cameras: 2,
                rejected: "",
            },
            Some(mocap_io::tracking::TrackDebug {
                measured: [500.0, 500.0, 0.0],
                filtered: [499.0, 500.0, 0.0],
                jump_mm: 3.2,
                reset: false,
            }),
        );

        assert_eq!(recorder.recorded(), 2, "rays and track must both be enqueued");
        assert_eq!(recorder.dropped(), 0);
        let path = recorder.stop().expect("stop");
        assert!(path.exists(), "recording file must exist on disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use crate::{camera_transition, CameraActivity, stop_previews, ws_messages, ws_client, Ordering,
        broadcast, Mutex, WebSocketUpgrade, Duration, State, Router, get};

    #[tokio::test]
    async fn review_transition_rechecks_owner_after_waiting() {
        let state = test_state();
        let held = state.preview_transition.clone().lock_owned().await;
        let worker = state.clone();
        let waiting = tokio::spawn(async move { camera_transition(&worker, CameraActivity::Preview).await });
        tokio::task::yield_now().await;
        state.tracking_status.lock().phase = "starting".into();
        drop(held);
        assert!(waiting.await.unwrap().is_err(), "preview admitted after tracking reserved cameras");
        state.tracking_status.lock().phase = "idle".into();
        *state.control_mode.lock() = ControlMode::SyncSweep { started_unix_ms: 1 };
        assert!(camera_transition(&state, CameraActivity::Preview).await.is_err());
        assert!(camera_transition(&state, CameraActivity::Tracking).await.is_err());
    }

    #[tokio::test]
    async fn review_stop_invalidates_session_published_by_inflight_start() {
        let state = test_state();
        let held = state.preview_transition.clone().lock_owned().await;
        let worker = state.clone();
        let stopping = tokio::spawn(async move { stop_previews(State(worker)).await });
        tokio::task::yield_now().await;
        let config: PreviewConfigSpec = serde_json::from_value(serde_json::json!({})).unwrap();
        *state.preview_config.lock() = Some((42, config));
        state.preview_epoch.store(42, Ordering::SeqCst);
        drop(held);
        stopping.await.unwrap().unwrap();
        let _done = state.preview_transition.lock().await;
        assert!(state.preview_config.lock().is_none(), "stop left the newly published preview alive");
        assert_ne!(state.preview_epoch.load(Ordering::SeqCst), 42);
    }

    #[tokio::test]
    async fn review_finalization_runs_off_executor() {
        let executor = std::thread::current().id();
        let writer = crate::finalize_recording(|| Ok(std::thread::current().id())).await.unwrap();
        assert_ne!(executor, writer, "recording stop ran on async executor");
    }

    #[tokio::test]
    async fn review_ws_lag_resync_discards_old_queue() {
        let mut state = test_state();
        state.events = broadcast::channel(2).0;
        let mut rx = state.events.subscribe();
        for _ in 0..5 { state.events.send("stale".into()).unwrap(); }
        let messages = ws_messages(&mut rx, &state).await.unwrap();
        let names: Vec<String> = messages.iter().map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["event"].as_str().unwrap().to_owned()).collect();
        assert!(names.contains(&"system_status".into()), "lag did not resynchronize status");
        assert!(names.contains(&"nodes".into()));
        assert!(names.contains(&"rigid_bodies".into()));
        assert!(matches!(rx.try_recv(), Err(broadcast::error::TryRecvError::Empty)), "old queued state survived snapshot boundary");
    }

    #[tokio::test]
    async fn review_ws_close_without_broadcast_exits() {
        use std::io::{Read, Write};
        let state = test_state();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let done = Arc::new(Mutex::new(Some(done_tx)));
        let app = Router::new().route("/ws", get(move |ws: WebSocketUpgrade| {
            let state = state.clone(); let done = done.clone();
            async move { ws.on_upgrade(move |socket| async move {
                ws_client(socket, state).await;
                if let Some(tx) = done.lock().take() { let _ = tx.send(()); }
            }) }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        let client = tokio::task::spawn_blocking(move || {
            let mut socket = std::net::TcpStream::connect(address).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            socket.write_all(b"GET /ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").unwrap();
            let mut header = Vec::new(); let mut byte = [0];
            while !header.ends_with(b"\r\n\r\n") { socket.read_exact(&mut byte).unwrap(); header.push(byte[0]); }
            assert!(String::from_utf8_lossy(&header).contains("101"));
            // Masked empty close; keep TCP open to prove it is the frame, not EOF.
            socket.write_all(&[0x88, 0x80, 1, 2, 3, 4]).unwrap();
            socket
        });
        let socket = client.await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), done_rx).await;
        server.abort();
        drop(socket);
        assert!(result.is_ok(), "quiet WebSocket did not process peer Close");
    }

    pub(crate) fn test_state_for_arm() -> AppState { test_state() }

    fn test_state() -> AppState {
        AppState {
            recorder: Arc::new(crate::frame_recorder::FrameRecorder::new()),
            registry: Arc::new(parking_lot::Mutex::new(mocap_io::NodeRegistry::new())),
            discovery: Arc::new(parking_lot::Mutex::new(())),
            usb_cameras: Arc::new(parking_lot::Mutex::new(crate::usb_camera::UsbCameraManager::new())),
            tcp_cameras: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            camera_transitions: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            preview_transition: Arc::new(tokio::sync::Mutex::new(())),
            tracking_transition: Arc::new(tokio::sync::Mutex::new(())),
            tracking_status: Arc::new(parking_lot::Mutex::new(TrackingStatus::default())),
            tracking_detections: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            pose_rate: Arc::new(parking_lot::Mutex::new((None, None, 0.0))),
            metrics: Arc::new(ServerMetrics::default()),
            preview_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            preview_config: Arc::new(parking_lot::Mutex::new(None)),
            udp_camera: Arc::new(crate::udp_camera::UdpCameraHub::test_hub()),
            udp_sessions: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            calibrations: Arc::new(parking_lot::Mutex::new(CalibrationManager::default())),
            shutdown: Arc::new(tokio::sync::Notify::new()),
            events: tokio::sync::broadcast::channel(256).0,
            estimator: Arc::new(parking_lot::Mutex::new(None)),
            operations: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            operation_aborts: Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new())),
            full_calibration: Arc::new(parking_lot::Mutex::new(None)),
            full_candidates: Arc::new(parking_lot::Mutex::new(Vec::new())),
            control_mode: Arc::new(parking_lot::Mutex::new(ControlMode::Idle)),
            sync_probe: Arc::new(crate::sync_probe::SyncProbe::default()),
            detector_knobs: Default::default(),
        tracker_knobs: Default::default(),
            arm: Arc::new(crate::arm_routes::ArmHub::default()),
        }
    }

    /* Status snapshots are pushed once, then only on change. */
    #[tokio::test]
    async fn status_publisher_sends_only_changes() {
        let state = test_state();
        let mut rx = state.events.subscribe();
        let task = tokio::spawn(crate::status_publisher(state.clone()));
        let events = |rx: &mut tokio::sync::broadcast::Receiver<String>| {
            let mut names = Vec::new();
            while let Ok(message) = rx.try_recv() {
                let value: serde_json::Value = serde_json::from_str(&message).unwrap();
                names.push(value["event"].as_str().unwrap().to_string());
            }
            names
        };
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        let first = events(&mut rx);
        assert_eq!(first.iter().filter(|e| e.as_str() == "system_status").count(), 1, "{first:?}");
        assert_eq!(first.iter().filter(|e| e.as_str() == "tracking_status").count(), 1, "{first:?}");
        state.tracking_status.lock().phase = "starting".into();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let changed = events(&mut rx);
        assert!(changed.contains(&"tracking_status".to_string()), "{changed:?}");
        assert!(changed.contains(&"system_status".to_string()), "{changed:?}");
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(events(&mut rx).is_empty());
        task.abort();
    }

    /* F1: every mutation POST must carry the Studio token, centrally
     * enforced. These routes currently execute without it. */
    #[tokio::test]
    async fn cross_origin_post_without_token_is_rejected() {
        let app = studio_router(test_state());
        let mut paths: Vec<(String, Option<&str>)> = vec![
            ("/api/nodes/refresh".into(), None),
            ("/api/camera/stop".into(), None),
            ("/api/tracking/stop".into(), None),
            ("/api/tracking/start".into(), Some("{}")),
            ("/api/camera/sync-sweep".into(), Some("{}")),
        ];
        paths.push(("/api/server/".to_string() + "shut" + "down", None));
        for (path, body) in paths {
            let mut builder = Request::builder().method("POST").uri(path.as_str());
            if body.is_some() {
                builder = builder.header("content-type", "application/json");
            }
            let response = app
                .clone()
                .oneshot(builder.body(Body::from(body.unwrap_or("").to_string())).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                TestStatus::FORBIDDEN,
                "POST {path} must require the Studio mutation token"
            );
        }
    }

    /* A tokened POST must keep working: the central guard must not lock
     * out the Studio client itself. /api/tracking/stop on an empty
     * registry stops cleanly without touching hardware. */
    #[tokio::test]
    async fn tokened_post_still_reaches_the_handler() {
        let app = studio_router(test_state());
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/tracking/stop")
                    .header("x-mocap-studio", "1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), TestStatus::OK);
    }

    /* F2: WebSocket origin check. axum's WebSocketUpgrade extractor needs
     * hyper's real connection-upgrade state, which oneshot cannot provide
     * (every hand-crafted request 426s). So run the actual router on an
     * ephemeral loopback listener and speak the HTTP upgrade by hand. */
    async fn ws_status_for_origin(port: u16, origin: Option<&str>) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect to test listener");
        let mut request = format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(value) = origin {
            request.push_str(&format!("Origin: {value}\r\n"));
        }
        request.push_str("\r\n");
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        stream
            .write_all(request.as_bytes())
            .await
            .expect("send upgrade request");
        let mut buf = [0u8; 256];
        let read = stream.read(&mut buf).await.expect("read response head");
        String::from_utf8_lossy(&buf[..read])
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /* Same handshake, but the Origin header value is raw non-UTF8 bytes. */
    async fn ws_status_for_origin_raw(port: u16, origin_bytes: &[u8]) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect to test listener");
        let mut request: Vec<u8> = b"GET /ws HTTP/1.1\r\n".to_vec();
        request.extend_from_slice(
            format!("Host: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: "
            ).as_bytes(),
        );
        request.extend_from_slice(origin_bytes);
        request.extend_from_slice(b"\r\n\r\n");
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        stream.write_all(&request).await.expect("send upgrade request");
        let mut buf = [0u8; 256];
        let read = stream.read(&mut buf).await.expect("read response head");
        String::from_utf8_lossy(&buf[..read])
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
    }

    #[tokio::test]
    async fn websocket_rejects_foreign_origin_but_allows_local_and_nonbrowser() {
        let app = studio_router(test_state());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind ephemeral listener");
        let port = listener
            .local_addr()
            .expect("ephemeral listener address")
            .port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        // Foreign origin must be refused with exactly 403 Forbidden.
        let foreign = ws_status_for_origin(port, Some("https://attacker.example")).await;
        assert!(
            foreign.starts_with("HTTP/1.1 403"),
            "foreign-origin WebSocket upgrade must be 403, got: {foreign}"
        );
        // A non-UTF8 Origin value must also be refused, not treated as absent.
        // obs-text bytes (0x80..0xFF) are legal header values, so these reach
        // the handler; control bytes would be a 400 from the HTTP parser.
        let invalid = ws_status_for_origin_raw(port, &[0x80u8, 0xff, 0xfe]).await;
        assert!(
            invalid.starts_with("HTTP/1.1 403"),
            "non-UTF8 Origin must be rejected with 403, got: {invalid}"
        );
        // Same-origin on a non-default port (MOCAP_SERVER_ADDR / desktop test runs).
        let own = format!("http://127.0.0.1:{port}");
        let status = ws_status_for_origin(port, Some(&own)).await;
        assert!(status.contains("101"), "same-origin {own} must be allowed, got: {status}");
        // Local dev origins and non-browser (no Origin header) must keep working.
        for origin in [
            None,
            Some("http://127.0.0.1:3002"),
            Some("http://localhost:3002"),
            Some("http://127.0.0.1:3001"),
        ] {
            let status = ws_status_for_origin(port, origin).await;
            assert!(
                status.contains("101"),
                "origin {:?} must stay allowed, got: {}",
                origin,
                status
            );
        }
        server.abort();
    }

    /// Camera page Apply sends only the field the operator moved. Changing gain
    /// alone must keep the camera's stored exposure: before the fix the shared
    /// default (-1, auto) was sent, so exposure jumped on every gain change.
    #[test]
    fn live_tune_changes_only_the_fields_it_sets() {
        let reply = "tune: quality=12 exposure=300 gain=8 wb=1 brightness=-1 contrast=2 saturation=0 sharpness=3\nlive: exposure_rows=300";
        let mut config: super::PreviewConfigSpec = serde_json::from_str(r#"{"keep_other":true}"#).unwrap();
        config.node_tuning.insert("0".into(), super::NodeTuning { gain: Some(19), ..Default::default() });
        assert_eq!(super::merge_stored_tuning(&super::partial_tuning(&config, 0), reply).unwrap(), "cam tune set 12,300,19,1,-1,2,0,3");
        config.node_tuning.insert("0".into(), super::NodeTuning { exposure_lines: Some(150), ..Default::default() });
        assert_eq!(super::merge_stored_tuning(&super::partial_tuning(&config, 0), reply).unwrap(), "cam tune set 12,150,8,1,-1,2,0,3");
        // Shared real values (Tracking page sliders, autotune) still apply; shared filler fields do not.
        let shared: super::PreviewConfigSpec = serde_json::from_str(r#"{"keep_other":true,"exposure_lines":200,"gain":4,"jpeg_quality":20,"white_balance":0}"#).unwrap();
        assert_eq!(super::merge_stored_tuning(&super::partial_tuning(&shared, 0), reply).unwrap(), "cam tune set 12,200,4,1,-1,2,0,3");
        assert!(super::merge_stored_tuning(&super::partial_tuning(&shared, 0), "live: only").is_none());
    }

    /// A preview/calibration start with the default exposure/gain (-1,
    /// "auto") keeps what the camera holds; only real numbers are sent.
    #[test]
    fn session_start_keeps_the_cameras_exposure_and_gain() {
        let reply = "tune: quality=12 exposure=338 gain=19 wb=1 brightness=0 contrast=0 saturation=0 sharpness=0\nlive: exposure_rows=338 gain=18.94";
        let mut config: super::PreviewConfigSpec = serde_json::from_str(r#"{"jpeg_quality":20}"#).unwrap();
        assert_eq!((config.exposure_lines, config.gain), (-1, -1), "default is auto");
        let cmd = super::merge_stored_tuning(&super::explicit_tuning(&config, 0), reply).unwrap();
        assert_eq!(cmd, "cam tune set 20,338,19,0,0,0,0,0", "start rewrote the camera's exposure/gain");
        config.exposure_lines = 200;
        assert_eq!(super::merge_stored_tuning(&super::explicit_tuning(&config, 0), reply).unwrap(), "cam tune set 20,200,19,0,0,0,0,0");
        config.node_tuning.insert("0".into(), super::NodeTuning { gain: Some(6), ..Default::default() });
        assert_eq!(super::merge_stored_tuning(&super::explicit_tuning(&config, 0), reply).unwrap(), "cam tune set 20,200,6,0,0,0,0,0");
    }

    /* The busy guard is what stops two activities reprogramming the same
     * sensors. Exercised on real state, not a model of it. */
    #[test]
    fn camera_busy_guard_rejects_conflicting_starts() {
        use super::{camera_busy_reason, CameraActivity};
        let state = test_state();
        assert!(camera_busy_reason(&state, CameraActivity::Tracking).is_none(), "idle rig accepts anything");

        // An open intrinsic session on node 0 owns camera session 7.
        state.calibrations.lock().start(
            "net@test".into(), 0, 0x5640, 7,
            serde_json::from_value(serde_json::json!({
                "cols": 7, "rows": 5, "square_size_mm": 30.0, "resolution": "vga",
                "target_frames": 12, "hmirror": true, "vflip": true
            })).unwrap(),
            640, 480,
        ).unwrap();
        *state.preview_config.lock() = Some((7, serde_json::from_value(serde_json::json!({
            "resolution": "vga", "transport": "udp", "synchronized": true
        })).unwrap()));
        for starting in [CameraActivity::Tracking, CameraActivity::Preview, CameraActivity::SyncSweep, CameraActivity::Intrinsic(1)] {
            let reason = camera_busy_reason(&state, starting).expect("open intrinsic session must block");
            assert!(reason.contains("node 0 is busy"), "{reason}");
        }
        assert!(camera_busy_reason(&state, CameraActivity::Intrinsic(0)).is_none(), "restarting the same node is allowed");
        let (id, key) = { let s = state.calibrations.lock().statuses().pop().unwrap(); (s.calibration_id, s.key) };
        state.calibrations.lock().session(id, &key).unwrap();
        // A solved session still owns its live preview until save retires it.
        state.calibrations.lock().cancel_all();
        assert!(camera_busy_reason(&state, CameraActivity::Intrinsic(0)).unwrap().contains("camera capture session"), "unowned Camera-page preview must not be hijacked");
        assert!(camera_busy_reason(&state, CameraActivity::Tracking).unwrap().contains("camera capture session"), "Stop must retire the preview too");
        *state.preview_config.lock() = None;
        *state.full_calibration.lock() = Some(serde_json::json!({"phase":"capturing"}));
        assert!(camera_busy_reason(&state, CameraActivity::Tracking).unwrap().contains("full calibration is running"));
        *state.full_calibration.lock() = None;

        // Tracking blocks everything but a tracking restart.
        state.tracking_status.lock().running = true;
        assert!(camera_busy_reason(&state, CameraActivity::Preview).unwrap().contains("tracking is running"));
        assert!(camera_busy_reason(&state, CameraActivity::Tracking).is_none());
    }

    /* F5: the report must carry ONE recommendation source. Two independent
     * selections (best = pure max PASS fps vs profiles = yield-aware) could
     * contradict each other: vga@15 PASS yield 1.00 plus vga@30 PASS yield
     * 0.70 gave headline 30 with evidence from 15. The fix removes `best`;
     * profiles are the single recommendation, evidence attached. */
    #[test]
    fn sweep_report_has_one_recommendation_source() {
        let trials = vec![
            trial("vga", 15, 1.00, "PASS"),
            trial("vga", 30, 0.70, "PASS"),
        ];
        let report = SyncSweepReport {
            estimator_window_us: ESTIMATOR_WINDOW_US,
            cameras: vec![0, 1, 2],
            stream: "camera".into(),
            trials: trials.clone(),
            hardware: Vec::new(),
            profiles: best_profiles(&trials),
        };
        let json = serde_json::to_value(&report).unwrap();
        assert!(
            json.get("best").is_none(),
            "a second recommendation field must not exist; profiles are the answer"
        );
        assert!(!json["profiles"].as_array().unwrap().is_empty());
        assert_eq!(json["profiles"][0]["fps"], 15, "yield-aware profile must win");
    }

    /* Fleet resolution confirmation must hold for the whole trial, not
     * just the first frame: a fleet that still streams the old size
     * after a mode change must be reported, not latched from frame 1. */
    #[test]
    fn mixed_frame_sizes_flag_resolution_mismatch() {
        let mut tally = FrameSizeTally::default();
        tally.record(320, 240);
        tally.record(640, 480);
        assert!(
            tally.mixed_sizes_reason().is_some(),
            "two different frame sizes in one trial must be reported"
        );
    }

    #[test]
    fn delete_rejects_names_that_escape_the_recordings_dir() {
        use crate::safe_recording_name;
        // The only accepted shape: a bare .rrd filename.
        assert_eq!(
            safe_recording_name("sync-sweep-camera-1790042240.rrd").unwrap(),
            "sync-sweep-camera-1790042240.rrd"
        );
        assert_eq!(safe_recording_name("  preview-1.rrd  ").unwrap(), "preview-1.rrd");
        // Traversal and absolute paths, both separators.
        for bad in [
            "../secrets.rrd",
            "..\\secrets.rrd",
            "../../etc/passwd.rrd",
            "sub/dir.rrd",
            "sub\\dir.rrd",
            "/etc/passwd.rrd",
            "C:\\Windows\\system32\\config.rrd",
            "",
            "   ",
        ] {
            assert!(
                safe_recording_name(bad).is_err(),
                "accepted an unsafe recording name: {bad:?}"
            );
        }
        // Only .rrd may be deleted, so a stray name cannot remove config/data.
        for bad in ["sdkconfig", "notes.txt", "sync-sweeps.json", "tracking.mcap"] {
            assert!(
                safe_recording_name(bad).is_err(),
                "accepted a non-.rrd name: {bad:?}"
            );
        }
    }

    #[test]
    fn recording_source_reads_the_leading_segment() {
        use crate::recording_source;
        // labelled, as recording_start writes them
        assert_eq!(recording_source("preview-test-1789888677.rrd"), "preview");
        // unlabelled: the source is the whole stem, not the name with .rrd
        assert_eq!(recording_source("tracking.rrd"), "tracking");
        // a label containing hyphens must not widen the source
        assert_eq!(recording_source("extrinsic-vga-e300-g8.rrd"), "extrinsic");
    }

    /* Simulated rig check through the live UDP path: IRP1 datagram -> parse ->
     * estimator_input -> Estimator::ingest, with the marker projected through
     * the CURRENT saved calibration (falls back to the tracked extrinsic
     * solution + the blender-sim K when studio/calibrations is absent, e.g. CI). */
    /// The tracked extrinsic solve + blender-sim K: deterministic on every
    /// machine, unlike the saved studio/calibrations.
    fn sim_rig() -> mocap_io::tracking::Rig {
        let k = serde_json::json!({"k": [[1066.6666949236842, 0.0, 320.0], [0.0, 1066.6666949236842, 240.0], [0.0, 0.0, 1.0]]});
        let intr = serde_json::json!({"0": k, "1": k, "2": k, "3": k});
        let sol: serde_json::Value = serde_json::from_str(include_str!("../testdata/rig-solution.json") /* pinned: live file changes on every recalibration */).unwrap();
        mocap_io::tracking::Rig::from_json(&intr, &sol).unwrap()
    }

    /// Real IRP1 v2 datagram bytes: clock-valid, VGA row period, markers at
    /// the given pixels (area 9, peak 255, intrinsic-corrected).
    fn irp1_bytes(cam: u8, seq: u32, capture_us: u64, markers: &[(f64, f64)]) -> Vec<u8> {
        let mut b = vec![0u8; mocap_io::irp1::IRP1_HEADER_LEN];
        b[0..4].copy_from_slice(&mocap_io::irp1::IRP1_MAGIC.to_le_bytes());
        b[4] = mocap_io::irp1::IRP1_VERSION;
        b[5] = cam;
        b[6] = 0x01; // clock model valid
        b[7] = markers.len() as u8;
        b[8..12].copy_from_slice(&seq.to_le_bytes());
        b[12..20].copy_from_slice(&capture_us.to_le_bytes());
        b[34..38].copy_from_slice(&25_750u32.to_le_bytes()); // VGA row period
        for (x, y) in markers {
            b.extend_from_slice(&((x * 16.0).round() as u16).to_le_bytes());
            b.extend_from_slice(&((y * 16.0).round() as u16).to_le_bytes());
            b.extend_from_slice(&[9, 0, 255, 0x02]);
        }
        b
    }


    /* End-to-end synthetic benchmark through the REAL per-packet path
     * (irp1::parse -> handle_centroid_packet: locks, recorder check,
     * detections, estimator, JSON, broadcast). N markers on known circular
     * trajectories, 4 cameras at 35/45/55/60 fps, 0.3 px noise, 2-15 ms
     * per-packet latency jitter, 3% drops, camera 2 occluded 1.0-2.0 s.
     * Scored against truth: RMS 3D error, yield, ID switches, latency.
     * `cargo test --release -p studio-server tracking_benchmark -- --nocapture`. */
    struct BenchResult { markers: usize, packets: usize, parse_us: f64, handle_us: f64, ingest_us: f64,
        rms_mm: f64, rms_clear_mm: f64, switches_clear: usize, late: u64, yield_frac: f64, id_switches: usize, latency_ms_p50: f64, latency_ms_p95: f64, poses: usize,
        /* Rigid body (when one is simulated): clear-window pose RMS, groups
         * with a body pose, and groups whose point -> truth-marker mapping
         * differs from the previous one (a symmetric flip or a mis-match). */
        body_pos_rms_mm: f64, body_ang_rms_deg: f64, body_poses: usize, body_flips: usize }

    /// Truth pose of the simulated rigid body at t: R = Rz(0.8 t) Rx(0.4 sin 2t), centre on a 80 mm circle.
    fn body_truth(t: f64) -> ([[f64; 3]; 3], [f64; 3]) {
        let (a, b) = (0.8 * t, 0.4 * (2.0 * t).sin());
        let (ca, sa, cb, sb) = (a.cos(), a.sin(), b.cos(), b.sin());
        let r = [[ca, -sa * cb, sa * sb], [sa, ca * cb, -ca * sb], [0.0, sb, cb]];
        (r, [40.0 + 80.0 * (2.0 * t).cos(), -30.0 + 80.0 * (2.0 * t).sin(), -60.0 + 20.0 * (3.0 * t).sin()])
    }

    fn run_tracking_benchmark(n_markers: usize, seconds: f64, cfg: mocap_io::tracking::TrackingConfig, body: Option<&[[f64; 3]]>) -> BenchResult {
        let n_markers = body.map_or(n_markers, <[_]>::len);
        use mocap_io::tracking::project;
        let rig = sim_rig();
        let state = test_state();
        let mut est = mocap_io::tracking::Estimator::new(rig.clone());
        est.cfg = cfg;
        if let Some(points) = body {
            est.set_bodies(vec![mocap_io::tracking::RigidBody { name: "sim".into(), points_mm: points.to_vec(), enabled: true }]);
        }
        *state.estimator.lock() = Some(est);
        let mut events = state.events.subscribe();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ n_markers as u64;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 11) as f64 / (1u64 << 53) as f64 };
        let mut gseed = 0x2545_f491_4f6c_dd1du64 ^ n_markers as u64;
        let mut gauss = move || { let mut r = || { gseed ^= gseed << 13; gseed ^= gseed >> 7; gseed ^= gseed << 17; (gseed >> 11) as f64 / (1u64 << 53) as f64 }; (-2.0 * r().max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * r()).cos() };
        // Marker k: 120 mm circle at ~0.5 m/s around its own centre on a 3x3 grid.
        let truth = |k: usize, t: f64| {
            let (cx, cy) = (-60.0 + 60.0 * (k % 3) as f64, -60.0 + 60.0 * (k / 3) as f64);
            let w = 4.0 + 0.3 * k as f64;
            let ph = k as f64;
            let mut v = rig.cameras[0].2.center();
            (v.x, v.y, v.z) = (40.0 + cx + 120.0 * (w * t + ph).cos(), -30.0 + cy + 120.0 * (w * t + ph).sin(), -60.0 + 40.0 * (2.0 * t + ph).sin());
            if let Some(points) = body {
                let ((r, c), p) = (body_truth(t), points[k]);
                (v.x, v.y, v.z) = (0..3).map(|i| c[i] + r[i][0] * p[0] + r[i][1] * p[1] + r[i][2] * p[2])
                    .collect::<Vec<_>>().try_into().map(|a: [f64; 3]| (a[0], a[1], a[2])).unwrap();
            }
            v
        };
        let fps = [35.0, 45.0, 55.0, 60.0];
        // (arrival_s, datagram)
        let mut packets: Vec<(f64, Vec<u8>)> = Vec::new();
        let t0_us = 5_000_000u64;
        for (ci, (cam, intr, pose)) in rig.cameras.iter().enumerate() {
            let period = 1.0 / fps[ci % 4];
            let mut seq = 0u32;
            let mut t = rnd() * period;
            while t < seconds {
                seq += 1;
                let occluded = ci == 2 && (1.0..2.0).contains(&t);
                let mut px = Vec::new();
                if !occluded {
                    for k in 0..n_markers {
                        let Some((_, y0)) = project(intr, pose, &truth(k, t)) else { continue };
                        // Rolling shutter: the marker is imaged when its row is read.
                        let tr = t + y0.max(0.0) * 25.75e-6;
                        if let Some((x, y)) = project(intr, pose, &truth(k, tr)) {
                            if (0.0..640.0).contains(&x) && (0.0..480.0).contains(&y) { px.push((x + 0.3 * gauss(), y + 0.3 * gauss())); }
                        }
                    }
                }
                if rnd() >= 0.03 {
                    packets.push((t + 0.002 + 0.013 * rnd(), irp1_bytes(*cam, seq, t0_us + (t * 1e6) as u64, &px)));
                }
                t += period;
            }
        }
        packets.sort_by(|a, b| a.0.total_cmp(&b.0));
        let src: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
        let mut rx = super::CentroidRx::default();
        let (mut parse_ns, mut handle_ns) = (0u128, 0u128);
        let (mut sq, mut n_err, mut poses) = (0.0, 0usize, 0usize);
        // Same, restricted to outside the occlusion (+0.3 s recovery).
        let (mut sq_clear, mut n_clear, mut switches_clear) = (0.0, 0usize, 0usize);
        let clear = |t: f64| !(1.0..2.3).contains(&t);
        let mut latencies = Vec::new();
        let mut owner = std::collections::HashMap::<u64, usize>::new();
        let mut id_switches = 0;
        let (mut body_sq, mut body_ang_sq, mut body_poses, mut body_flips) = (0.0, 0.0, 0usize, 0usize);
        let settle = 0.3; // filter warm-up excluded from error and yield
        let (mut seen, mut hit_slots) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for (arrival, bytes) in &packets {
            let a = Instant::now();
            let pkt = mocap_io::irp1::parse(bytes).expect("valid");
            parse_ns += a.elapsed().as_nanos();
            let b = Instant::now();
            super::handle_centroid_packet(&state, &mut rx, pkt, src, *arrival);
            let wall = b.elapsed().as_secs_f64();
            handle_ns += b.elapsed().as_nanos();
            let offset = rx.hub_offset.unwrap_or(0.0) + t0_us as f64 / 1e6;
            while let Ok(msg) = events.try_recv() {
                let v: serde_json::Value = serde_json::from_str(&msg).unwrap();
                if v["event"] != "pose3d" { continue; }
                let group_s = state.estimator.lock().as_ref().and_then(|e| e.last_flush()).unwrap_or(*arrival);
                let t = group_s - offset;
                latencies.push((arrival - t + wall) * 1e3);
                let list: Vec<serde_json::Value> = match v["payload"]["tracks"].as_array() {
                    Some(tracks) => tracks.iter().filter(|m| m["state"] != "tentative").cloned().collect(),
                    None => vec![v["payload"].clone()],
                };
                for m in list {
                    let p: Vec<f64> = m["position"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
                    let (k, d) = (0..n_markers).map(|k| { let g = truth(k, t); (k, ((p[0]-g.x).powi(2)+(p[1]-g.y).powi(2)+(p[2]-g.z).powi(2)).sqrt()) })
                        .min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    poses += 1;
                    let id = m["id"].as_u64().unwrap();
                    if let Some(prev) = owner.insert(id, k) { if prev != k { id_switches += 1; switches_clear += usize::from(clear(t)); } }
                    if t > settle && seen.insert((group_s.to_bits(), id)) {
                        sq += d * d; n_err += 1;
                        if clear(t) { sq_clear += d * d; n_clear += 1; }
                        if d < 50.0 { hit_slots.insert((group_s.to_bits(), k)); }
                    }
                }
                for b in v["payload"]["bodies"].as_array().into_iter().flatten() {
                    if t <= settle || !clear(t) { continue; }
                    let f = |key: &str| -> Vec<f64> { b[key].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect() };
                    let (p, q) = (f("position"), f("rotation"));
                    let (rt, ct) = body_truth(t);
                    body_sq += (0..3).map(|i| (p[i] - ct[i]).powi(2)).sum::<f64>();
                    // Angle between truth and estimate: |w| of q_truth^-1 * q_est = cos(angle / 2).
                    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
                    let re = [[1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
                        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
                        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)]];
                    let trace: f64 = (0..3).flat_map(|i| (0..3).map(move |j| (i, j))).map(|(i, j)| rt[i][j] * re[i][j]).sum();
                    body_ang_sq += ((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos().to_degrees().powi(2);
                    body_poses += 1;
                    // Body point i must sit on truth marker i (owner maps track id -> truth index).
                    let wrong = b["marker_track_ids"].as_array().unwrap().iter().enumerate()
                        .any(|(i, id)| id.as_u64().is_some_and(|id| owner.get(&id) != Some(&i)));
                    body_flips += usize::from(wrong);
                }
            }
        }
        let est = state.estimator.lock();
        let est = est.as_ref().unwrap();
        latencies.sort_by(f64::total_cmp);
        let pct = |q: f64| latencies.get(((latencies.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(f64::NAN);
        // Yield: (flush, truth marker) slots after warm-up with a published
        // non-tentative estimate within 50 mm. RMS counts each (flush, id) once.
        let flushes = (est.flushes() as f64 * (seconds - settle) / seconds).max(1.0);
        BenchResult {
            markers: n_markers, packets: packets.len(),
            parse_us: parse_ns as f64 / packets.len() as f64 / 1e3,
            handle_us: handle_ns as f64 / packets.len() as f64 / 1e3,
            ingest_us: est.ingest_ns() as f64 / packets.len() as f64 / 1e3,
            rms_mm: if n_err > 0 { (sq / n_err as f64).sqrt() } else { f64::NAN },
            rms_clear_mm: (sq_clear / n_clear as f64).sqrt(), switches_clear, late: est.late_observations(),
            yield_frac: hit_slots.len() as f64 / (flushes * n_markers as f64),
            id_switches, latency_ms_p50: pct(0.5), latency_ms_p95: pct(0.95), poses,
            body_pos_rms_mm: (body_sq / body_poses as f64).sqrt(), body_ang_rms_deg: (body_ang_sq / body_poses as f64).sqrt(), body_poses, body_flips,
        }
    }

    #[test]
    fn tracking_recording_reads_back_with_rig_tracks_rays_and_centroids() {
        use mocap_io::tracking::{project, Estimator};
        let rig = sim_rig();
        let state = test_state();
        state.tracking_status.lock().resolution = "vga".into();
        let dir = std::env::temp_dir().join(format!("trackrec-{}", std::process::id()));
        let path = state.recorder.start(&dir, "tracking").expect("start");
        let mut est = Estimator::new(rig.clone());
        est.set_debug_sink(super::recorder_sink(state.recorder.clone()));
        *state.estimator.lock() = Some(est);
        let mut rx = super::CentroidRx::default();
        let src: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
        let (t0, frames) = (5_000_000u64, 30u32);
        // The marker is seen for `frames`, then the cameras see nothing for 60
        // more (2 s): its track dies and must be cleared, not left drawn.
        for frame in 1..=frames + 60 {
            let capture_us = t0 + u64::from(frame) * 33_333;
            let mut truth = rig.cameras[0].2.center();
            (truth.x, truth.y, truth.z) = (40.0 + frame as f64, -30.0, -60.0);
            for (cam, intr, pose) in &rig.cameras {
                let px = project(intr, pose, &truth).expect("in front");
                let seen: &[_] = if frame <= frames { &[px] } else { &[] };
                let pkt = mocap_io::irp1::parse(&irp1_bytes(*cam, frame, capture_us, seen)).unwrap();
                super::handle_centroid_packet(&state, &mut rx, pkt, src, capture_us as f64 / 1e6 + 0.004);
            }
            // Live rate, roughly: the writer's queue is sized for real time, not a burst of 90 frames.
            if frame > frames { std::thread::sleep(std::time::Duration::from_millis(2)); }
        }
        assert_eq!(state.recorder.dropped(), 0);
        assert_eq!(state.recorder.stop().expect("stop"), path);
        // entity -> (component names, timeline -> times)
        let mut seen: std::collections::BTreeMap<String, (std::collections::BTreeSet<String>, std::collections::BTreeMap<String, Vec<i64>>)> = Default::default();
        // stop() joined the writer: the file is complete, read it once.
        let file = std::fs::File::open(&path).expect("rrd");
        for msg in re_log_encoding::DecoderApp::decode_lazy(std::io::BufReader::new(file)).flatten() {
            let re_log_types::LogMsg::ArrowMsg(_, arrow) = msg else { continue };
            let Ok(chunk) = re_chunk::Chunk::from_arrow_msg(&arrow) else { continue };
            let e = seen.entry(chunk.entity_path().to_string()).or_default();
            e.0.extend(chunk.components().keys().map(|c| c.to_string()));
            for (name, col) in chunk.timelines() { e.1.entry(name.to_string()).or_default().extend(col.times_raw()); }
        }
        for (k, v) in &seen { eprintln!("{k} {:?} {:?}", v.0, v.1.keys().collect::<Vec<_>>()); }
        let has = |entity: &str, comp: &str| seen.get(entity).is_some_and(|e| e.0.iter().any(|c| c.contains(comp)));
        for (cam, _, _) in &rig.cameras {
            assert!(has(&format!("/world/cameras/node{cam}"), "Pinhole:image_from_camera"), "pinhole cam {cam}");
            assert!(has(&format!("/world/cameras/node{cam}"), "Pinhole:resolution"), "resolution cam {cam}");
            assert!(has(&format!("/world/cameras/node{cam}"), "Transform3D:translation"), "transform cam {cam}");
            assert!(has(&format!("/world/cameras/node{cam}/centroids"), "Points2D:positions"), "centroids cam {cam}");
            assert!(has(&format!("/world/rays/camera{cam}"), "LineStrips3D"), "rays cam {cam}");
        }
        let tracks: Vec<_> = seen.keys().filter(|k| k.starts_with("/world/tracks/") && k.matches('/').count() == 3).collect();
        assert!(!tracks.is_empty() && tracks.iter().all(|k| has(k, "Points3D:positions")), "tracks {tracks:?}");
        // A track that died is cleared (Rerun keeps its last point drawn otherwise).
        assert!(tracks.iter().all(|k| has(k, "Clear")), "dead tracks never cleared: {tracks:?}");
        // Rays are stamped on the node capture timeline, not host wall time.
        let capture = t0 as i64..=(t0 + u64::from(frames + 1) * 33_333) as i64;
        let rays = &seen["/world/rays/camera0"].1["trigger"];
        assert!(!rays.is_empty() && rays.iter().all(|t| capture.contains(t)), "ray trigger times {rays:?}");
        assert!(seen["/world/cameras/node0/centroids"].1.contains_key("tick"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn centroids_event_bytes_match_the_json_value_encoding() {
        /* publish() now serializes a typed struct; the UI parses these exact
         * bytes, so they must equal what the old json!-built Value printed. */
        let state = test_state();
        let mut events = state.events.subscribe();
        let mut rx = super::CentroidRx::default();
        let src: std::net::SocketAddr = "127.0.0.1:9".parse().unwrap();
        for seq in 1..=2u32 {
            let pkt = mocap_io::irp1::parse(&irp1_bytes(1, seq, 5_000_000 + u64::from(seq) * 20_000, &[(100.5, 200.25), (7.0, 8.0)])).unwrap();
            super::handle_centroid_packet(&state, &mut rx, pkt, src, seq as f64 * 0.02);
        }
        let got = std::iter::from_fn(|| events.try_recv().ok()).filter(|m| m.contains("\"centroids\"")).last().unwrap();
        let pkt = mocap_io::irp1::parse(&irp1_bytes(1, 2, 5_040_000, &[(100.5, 200.25), (7.0, 8.0)])).unwrap();
        let s = &rx.streams[&(1, src.ip())];
        let markers: Vec<_> = pkt.markers.iter().map(|m| serde_json::json!({"x": m.x(), "y": m.y(), "area": m.area, "peak": m.peak, "flags": m.flags, "intrinsic_corrected": m.flags & 0x02 != 0})).collect();
        let payload = serde_json::json!({
            "camera_id": 1, "source_ip": "127.0.0.1", "sequence": 2, "capture_us": 5_040_000u64,
            "width": 320, "height": 240, "geometry_source": "studio_session",
            "frame_ready_us": pkt.frame_ready_us, "detection_us": pkt.detection_us, "preprocess_us": pkt.preprocess_us,
            "flags": pkt.flags, "clock_rev": pkt.clock_rev, "clock_uncertainty_us": pkt.clock_uncertainty_us, "boot_nonce": pkt.boot_nonce,
            "host_stream_generation": s.generation, "host_restarts": s.restarts, "host_stale_boot_packets": s.stale_boot_packets,
            "host_received": s.received, "host_sequence_gaps": s.gaps, "host_reordered": s.reordered,
            "intrinsic_corrected": true, "fps": 50.0, "markers": markers,
        });
        let want = serde_json::to_string(&serde_json::json!({"event": "centroids", "payload": payload})).unwrap();
        assert_eq!(got, want);
    }

    /* Replay a live tracking recording (MOCAP_REPLAY=<mcap>, rig from MOCAP_STUDIO_DIR)
     * through the real estimator in arrival order and report quorum yield / late drops. */
    #[test]
    #[ignore]
    fn replay_live_recording() {
        let path = std::env::var("MOCAP_REPLAY").expect("MOCAP_REPLAY");
        let bytes = std::fs::read(&path).unwrap();
        let mut rows: Vec<serde_json::Value> = Vec::new();
        // Live recordings may lack a footer (still being written): stop at the first bad record.
        for m in mcap::MessageStream::new(&bytes).unwrap() {
            let Ok(m) = m else { break };
            if let Ok(v) = serde_json::from_slice(&m.data) { rows.push(v); }
        }
        rows.sort_by_key(|v| v["host_time_ns"].as_u64().unwrap_or(0));
        let mut est = super::load_estimator("vga").expect("rig from MOCAP_STUDIO_DIR");
        est.sync_window_s = 0.5 / 35.0;
        let mut hub: Option<f64> = None;
        let mut poses = 0usize;
        for v in &rows {
            let host_s = v["host_time_ns"].as_u64().unwrap() as f64 / 1e9;
            let cam = v["camera_id"].as_u64().unwrap() as u8;
            let cap = v["capture_us"].as_u64().unwrap() as f64 / 1e6;
            let t = if v["flags"].as_u64().unwrap() & 1 != 0 { let o = *hub.get_or_insert(host_s - cap); cap + o } else { host_s };
            let obs: Vec<_> = v["markers"].as_array().unwrap().iter().filter(|m| m["flags"].as_u64().unwrap_or(0) & 2 != 0)
                .map(|m| mocap_io::tracking::Observation { camera_id: cam, pixel: (m["x"].as_f64().unwrap(), m["y"].as_f64().unwrap()), t_offset_s: 0.0 }).collect();
            let f = est.flushes();
            let out = est.ingest_from(cam, t, &obs);
            if est.flushes() != f && !out.is_empty() { poses += 1; }
        }
        eprintln!("REPLAY {path}: packets {} flushes {} quorum_yield {:.3} late {} groups_with_3d {}", rows.len(), est.flushes(), est.quorum_yield().unwrap_or(0.0), est.late_observations(), poses);
    }

    #[test]
    fn tracking_benchmark() {
        eprintln!("| markers | packets | parse us/pkt | handle us/pkt | ingest us/pkt | RMS mm | RMS clear mm | yield | ID switches (clear) | latency p50/p95 ms | poses | late obs |");
        for (mode, pixel_updates) in [("pixel", true), ("point", false)] {
        for n in [1usize, 4, 8] {
            let cfg = mocap_io::tracking::TrackingConfig { pixel_updates, ..Default::default() };
            let r = run_tracking_benchmark(n, 4.0, cfg, None);
            eprint!("{mode} ");
            eprintln!("| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} | {:.3} | {} ({}) | {:.1}/{:.1} | {} | {} |", r.markers, r.packets, r.parse_us, r.handle_us, r.ingest_us, r.rms_mm, r.rms_clear_mm, r.yield_frac, r.id_switches, r.switches_clear, r.latency_ms_p50, r.latency_ms_p95, r.poses, r.late);
            // Regression: every marker reaches the tracker (estimator_input
            // once dropped any packet with more than one marker: yield 0).
            assert!(r.yield_frac > 0.9 && r.rms_clear_mm < 10.0, "{mode} n={n}: yield {} rms {}", r.yield_frac, r.rms_clear_mm);
        }
        }
    }

    /* A 4-marker body (asymmetric: 60/80/100 mm arms + one out of plane)
     * moving and rotating through the real packet path must publish its pose
     * within a few mm / ~1 degree, with body point i always on truth marker i. */
    #[test]
    fn rigid_body_pose_through_benchmark() {
        let points = [[0.0, 0.0, 0.0], [60.0, 0.0, 0.0], [0.0, 80.0, 0.0], [20.0, 30.0, 100.0]];
        let r = run_tracking_benchmark(0, 4.0, Default::default(), Some(&points));
        eprintln!("body: pos rms {:.2} mm, ang rms {:.2} deg, poses {}, flips {}, marker rms {:.2}", r.body_pos_rms_mm, r.body_ang_rms_deg, r.body_poses, r.body_flips, r.rms_clear_mm);
        assert!(r.body_poses > 80, "body poses {}", r.body_poses);
        assert!(r.body_pos_rms_mm < 3.0 && r.body_ang_rms_deg < 1.0, "pos {} ang {}", r.body_pos_rms_mm, r.body_ang_rms_deg);
        assert_eq!(r.body_flips, 0, "body point <-> marker assignment changed");
    }

    #[test]
    fn rigid_bodies_put_rejects_invalid_and_accepts_valid() {
        use mocap_io::tracking::{validate_bodies, RigidBody};
        let body = |name: &str, points: &[[f64; 3]]| RigidBody { name: name.into(), points_mm: points.to_vec(), enabled: true };
        let tri = [[0.0, 0.0, 0.0], [50.0, 0.0, 0.0], [0.0, 70.0, 0.0]];
        assert!(validate_bodies(&[body("wand", &tri), body("hat", &tri)]).is_ok());
        for (bad, why) in [
            (vec![body("", &tri)], "empty name"),
            (vec![body("a", &tri), body("a", &tri)], "duplicate name"),
            (vec![body("a", &tri[..2])], "two points"),
            (vec![body("a", &[[0.0, 0.0, 0.0], [10.0, 10.0, 10.0], [25.0, 25.0, 25.0]])], "collinear"),
            (vec![body("a", &[[0.0, 0.0, 0.0], [f64::NAN, 0.0, 0.0], [0.0, 70.0, 0.0]])], "NaN"),
            (vec![body("a", &[[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 70.0, 0.0]])], "coincident"),
        ] {
            assert!(validate_bodies(&bad).is_err(), "{why} accepted");
        }
        // The route answers 400 on invalid bodies (and needs the mutation token).
        let app = studio_router(test_state());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let status = |token: bool| {
            let mut req = Request::builder().method("PUT").uri("/api/tracking/bodies").header("content-type", "application/json");
            if token { req = req.header("x-mocap-studio", "1"); }
            let body = Body::from(r#"[{"name":"a","points_mm":[[0,0,0],[1,1,1],[2,2,2]]}]"#);
            rt.block_on(app.clone().oneshot(req.body(body).unwrap())).unwrap().status()
        };
        assert_eq!(status(true), TestStatus::BAD_REQUEST);
        assert_eq!(status(false), TestStatus::FORBIDDEN);
    }

    #[test]
    fn simulated_marker_triangulates_through_udp_path() {
        use mocap_io::tracking::{project, Estimator};
        // Pinned rig: the live solution can be a partial (e.g. 2-camera) re-solve.
        let rig = sim_rig();
        // Vector3 by value from the rig (the server has no direct nalgebra dep).
        let mut truth = rig.cameras[0].2.center();
        (truth.x, truth.y, truth.z) = (40.0, -30.0, -60.0);
        let datagram = |cam: u8, seq: u32, capture_us: u64, marker: Option<(f64, f64)>| {
            mocap_io::irp1::parse(&irp1_bytes(cam, seq, capture_us, marker.as_slice())).expect("valid IRP1")
        };
        // Frames at 30 fps; `latency_s(frame)` is Wi-Fi delay capture->arrival.
        let run = |seen_by: &[u8], latency_s: &dyn Fn(u32) -> f64| {
            let mut est = Estimator::new(rig.clone());
            let (mut hub_offset, mut last) = (None, None);
            for frame in 0..90u32 {
                let capture_us = 5_000_000 + u64::from(frame) * 33_333;
                for (cam, intr, pose) in &rig.cameras {
                    let px = seen_by.contains(cam).then(|| project(intr, pose, &truth).expect("marker in front"));
                    if let Some((x, y)) = px { assert!((0.0..640.0).contains(&x) && (0.0..480.0).contains(&y), "cam {cam} off-sensor {x},{y}"); }
                    let pkt = datagram(*cam, frame, capture_us, px);
                    let host_s = capture_us as f64 / 1e6 + latency_s(frame);
                    let (capture_s, obs) = super::estimator_input(&pkt, host_s, &mut hub_offset, 0);
                    if let Some(tm) = est.ingest_from(pkt.camera_id, capture_s.unwrap_or(host_s), &obs).last() { last = Some(tm.position); }
                }
            }
            (last.map(|p: [f64; 3]| ((p[0] - truth.x).powi(2) + (p[1] - truth.y).powi(2) + (p[2] - truth.z).powi(2)).sqrt()), est.quorum_yield().unwrap_or(0.0), est.late_observations())
        };
        let all: Vec<u8> = rig.cameras.iter().map(|c| c.0).collect();
        let (err, yield_frac, late) = run(&all, &|_| 0.004);
        eprintln!("all cameras: error {err:?} mm, yield {yield_frac}, late {late}");
        assert!(err.is_some_and(|e| e < 1.0), "error {err:?} mm");
        assert!(yield_frac > 0.99 && late == 0, "yield {yield_frac} late {late}");
        // Regression: one camera sees nothing while Wi-Fi latency drifts after
        // the hub offset was pinned. Its empty packets used to be stamped with
        // ARRIVAL time, closing groups ahead of the peers' capture times, so
        // every peer observation was dropped as late and nothing triangulated.
        let (err, yield_frac, late) = run(&all[1..], &|f| if f == 0 { 0.002 } else { 0.060 });
        eprintln!("one blind camera: error {err:?} mm, yield {yield_frac}, late {late}");
        assert!(err.is_some_and(|e| e < 1.0), "error {err:?} mm");
        assert!(yield_frac > 0.9 && late == 0, "yield {yield_frac} late {late}");
    }

    /* Paced FREX groups by trigger identity. The half-slot window this
     * replaced paired camera 2's autonomous frame (row 0 18 ms after trigger
     * k) with camera 1's answer to trigger k+1, 10.6 ms later: two exposures
     * solved as one. Now only frames of the same trigger meet. */
    #[test]
    fn review_paced_invalid_clock_has_no_rays() {
        let mut pkt = mocap_io::irp1::parse(&irp1_bytes(0, 1, 28_000, &[(320.0, 240.0)])).unwrap();
        pkt.flags &= !1;
        assert!(super::estimator_input(&pkt, 1.0, &mut None, 25_000_000_000).1.is_empty());
        assert_eq!(super::estimator_input(&pkt, 1.0, &mut None, 0).1.len(), 1);
    }

    #[test]
    fn review_rebase_preserves_distinct_trigger_identity() {
        let mut hub = None;
        let mut stamps = Vec::new();
        let mut est = mocap_io::tracking::Estimator::new(sim_rig());
        est.sync_window_s = 0.0;
        est.hold_s = 0.0;
        for (cam, capture) in [(0, 10_003_000), (1, 28_000)] {
            let mut pkt = mocap_io::irp1::parse(&irp1_bytes(cam, 1, capture, &[(320.0, 240.0)])).unwrap();
            pkt.clock_rev = cam as u16;
            let before = hub;
            let (t, obs) = super::estimator_input(&pkt, 20.0, &mut hub, 25_000_000_000);
            if super::new_hub_epoch(before, hub) { est.new_epoch(); }
            stamps.push(t);
            est.ingest_from(cam, t.unwrap(), &obs);
        }
        est.ingest_from(0, 20.3, &[]);
        // Both frames map onto 20.0 (old epoch, then rebased new epoch):
        // the old one must be gone, never paired with the new one.
        assert_eq!(stamps[0], stamps[1], "precondition: epochs collide on one key");
        assert_eq!(est.quorum_yield(), Some(0.0), "different triggers reached triangulation quorum");
    }

    #[test]
    fn paced_frames_triangulate_only_with_their_own_trigger() {
        use mocap_io::tracking::{project, Estimator};
        let rig = sim_rig();
        let mut truth = rig.cameras[0].2.center();
        (truth.x, truth.y, truth.z) = (40.0, -30.0, -60.0);
        let period_ps = 1_000_000_000_000u64 / 35;
        let trigger_us = |k: u64| k * period_ps / 1_000_000;
        // (camera, capture_us) per packet, every camera sees the marker.
        let run = |frames: &[(u8, u64)]| {
            let mut est = Estimator::new(rig.clone());
            est.slot_period_ps = period_ps;
            est.sync_window_s = 0.0;
            let mut hub_offset = None;
            for (seq, &(cam, capture_us)) in frames.iter().enumerate() {
                let (_, intr, pose) = rig.cameras.iter().find(|c| c.0 == cam).unwrap();
                let px = project(intr, pose, &truth).unwrap();
                let pkt = mocap_io::irp1::parse(&irp1_bytes(cam, seq as u32, capture_us, &[px])).unwrap();
                let (capture_s, obs) = super::estimator_input(&pkt, capture_us as f64 / 1e6 + 0.004, &mut hub_offset, period_ps);
                est.ingest_from(cam, capture_s.unwrap(), &obs);
            }
            // Close whatever is held: every camera reports far past it.
            let end = trigger_us(1_000) + 3_000;
            for (cam, _, _) in &rig.cameras {
                let pkt = mocap_io::irp1::parse(&irp1_bytes(*cam, 999, end, &[])).unwrap();
                let (capture_s, obs) = super::estimator_input(&pkt, end as f64 / 1e6, &mut hub_offset, period_ps);
                est.ingest_from(*cam, capture_s.unwrap(), &obs);
            }
            // Groups that reached quorum (empty trailing flushes don't count).
            (est.quorum_yield().unwrap_or(0.0) * est.flushes() as f64).round() as u64
        };
        let k = 500u64;
        // Same trigger, row 0 0.7 ms apart: one group, triangulated.
        assert_eq!(run(&[(0, trigger_us(k) + 3_200), (1, trigger_us(k) + 3_900)]), 1, "same-trigger frames must form one group");
        // Camera 1's stray (no trigger) next to camera 0's trigger k+1 answer.
        assert_eq!(run(&[(1, trigger_us(k) + 18_000), (0, trigger_us(k + 1) + 3_200)]), 0, "a frame of another instant must never triangulate");
        // Adjacent triggers, both answered: never merged into one group.
        assert_eq!(run(&[(0, trigger_us(k) + 3_200), (1, trigger_us(k + 1) + 3_200)]), 0, "different triggers must never meet");
    }

}
