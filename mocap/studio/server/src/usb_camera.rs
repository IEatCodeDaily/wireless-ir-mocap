use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEVICE_SCAN_CACHE_AGE: Duration = Duration::from_millis(500);
const STDERR_TAIL_LIMIT: usize = 32 * 1024;
static DEVICE_SCAN_CACHE: OnceLock<Mutex<Option<(Instant, String)>>> = OnceLock::new();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsbFormat {
    Gray,
    Jpeg,
}

pub struct UsbFrame {
    pub format: UsbFormat,
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
    pub source_sequence: u64,
    pub source_replaced: u64,
    pub arrival_unix_us: u64,
    pub tick_us: u64,
    pub capture_us: u64,
}

struct FrameState {
    latest: Option<Result<Vec<u8>, String>>,
    sequence: u64,
    replaced: u64,
    arrival_unix_us: u64,
}

struct FrameSlot {
    state: Mutex<FrameState>,
    ready: Condvar,
}

impl FrameSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(FrameState {
                latest: None,
                sequence: 0,
                replaced: 0,
                arrival_unix_us: 0,
            }),
            ready: Condvar::new(),
        }
    }

    fn publish(&self, frame: Result<Vec<u8>, String>) {
        if let Ok(mut state) = self.state.lock() {
            // Replace an unread frame instead of queueing stale camera data.
            if frame.is_ok() {
                if state.latest.as_ref().is_some_and(Result::is_ok) {
                    state.replaced = state.replaced.wrapping_add(1);
                }
                state.sequence = state.sequence.wrapping_add(1).max(1);
                state.arrival_unix_us = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_micros() as u64;
            }
            state.latest = Some(frame);
            self.ready.notify_one();
        }
    }
}

pub struct CameraPipe {
    child: Mutex<Child>,
    frames: Arc<FrameSlot>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    stderr_reader: Mutex<Option<JoinHandle<()>>>,
    format: UsbFormat,
    width: usize,
    height: usize,
    synchronized: bool,
    capture_fps: u32,
}

impl Drop for CameraPipe {
    fn drop(&mut self) {
        if let Ok(child) = self.child.get_mut() {
            terminate_child(child);
        }
        if let Ok(reader) = self.stderr_reader.get_mut() {
            join_reader(reader);
        }
    }
}

impl CameraPipe {
    fn stop(&self, reason: &str) {
        if let Ok(mut child) = self.child.lock() {
            terminate_child(&mut child);
        }
        if let Ok(mut reader) = self.stderr_reader.lock() {
            join_reader(&mut reader);
        }
        // Wake a request currently blocked in next_frame so a format or
        // resolution switch cannot leave the old DirectShow graph alive.
        self.frames.publish(Err(reason.to_string()));
    }

    fn matches(
        &self,
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) -> bool {
        self.format == format
            && self.width == width
            && self.height == height
            && self.synchronized == synchronized
            && self.capture_fps == capture_fps
    }

    fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
            .unwrap_or_default()
    }

    pub fn next_frame(&self) -> Result<UsbFrame, String> {
        let latest = self
            .frames
            .state
            .lock()
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        let (mut state, timeout) = self
            .frames
            .ready
            .wait_timeout_while(latest, Duration::from_secs(3), |state| {
                state.latest.is_none()
            })
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        if timeout.timed_out() && state.latest.is_none() {
            return Err("USB camera produced no frame within 3 seconds".to_string());
        }
        let data = state
            .latest
            .take()
            .ok_or_else(|| "USB camera produced no frame".to_string())??;
        let timing = (self.format == UsbFormat::Jpeg)
            .then(|| jpeg_timing_metadata(&data))
            .flatten();
        Ok(UsbFrame {
            format: self.format,
            width: self.width,
            height: self.height,
            data,
            source_sequence: timing
                .map(|metadata| u64::from(metadata.sequence))
                .filter(|sequence| *sequence != 0)
                .unwrap_or(state.sequence),
            source_replaced: state.replaced,
            arrival_unix_us: state.arrival_unix_us,
            tick_us: timing.map_or(0, |metadata| metadata.tick_us),
            capture_us: timing.map_or(0, |metadata| metadata.capture_us),
        })
    }

    fn wait_until_ready(&self, timeout: Duration) -> Result<(), String> {
        let latest = self
            .frames
            .state
            .lock()
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        let (state, result) = self
            .frames
            .ready
            .wait_timeout_while(latest, timeout, |state| state.latest.is_none())
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        if result.timed_out() && state.latest.is_none() {
            return Err("DirectShow opened no frames before the startup deadline".into());
        }
        match state.latest.as_ref() {
            Some(Ok(_)) => Ok(()),
            Some(Err(error)) => Err(error.clone()),
            None => Err("USB camera produced no startup frame".into()),
        }
    }
}

fn join_reader(reader: &mut Option<JoinHandle<()>>) {
    if let Some(reader) = reader.take() {
        let deadline = Instant::now() + Duration::from_millis(500);
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if reader.is_finished() {
            let _ = reader.join();
        }
        /* Dropping an unfinished JoinHandle detaches it. That is preferable to
         * hanging every camera behind a diagnostic pipe whose child ignored
         * termination; closing the Child handle still lets Windows reap it. */
    }
}

fn terminate_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => break,
        }
    }
    /* Kill is asynchronous on Windows. Re-issue it, but keep teardown strictly
     * bounded: a wedged DirectShow process must not freeze every camera. */
    let _ = child.kill();
    let final_deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < final_deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => return,
        }
    }
}

pub struct UsbCameraManager {
    cameras: HashMap<u8, Arc<CameraPipe>>,
    retry_after: HashMap<u8, Instant>,
    known_timing: HashMap<u8, (bool, u32)>,
    last_device_scan: Option<(Instant, String)>,
}

impl UsbCameraManager {
    pub fn new() -> Self {
        Self {
            cameras: HashMap::new(),
            retry_after: HashMap::new(),
            known_timing: HashMap::new(),
            last_device_scan: None,
        }
    }

    pub fn is_active(
        &self,
        node_id: u8,
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) -> bool {
        self.cameras
            .get(&node_id)
            .map(|camera| camera.matches(format, width, height, synchronized, capture_fps))
            .unwrap_or(false)
    }

    /// Preserve healthy DirectShow graphs across preview-session generations.
    /// Windows can leave the ESP32-S3 UVC endpoint wedged after a close/open;
    /// a session boundary is therefore not itself a reason to close a graph.
    /// Only nodes whose actual media profile changed are reaped.
    pub fn retain_compatible(
        &mut self,
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) {
        let incompatible: Vec<u8> = self
            .cameras
            .iter()
            .filter_map(|(node_id, camera)| {
                (!camera.matches(format, width, height, synchronized, capture_fps))
                    .then_some(*node_id)
            })
            .collect();
        for node_id in incompatible {
            self.stop_node(node_id);
            self.retry_after.remove(&node_id);
        }
    }

    /// Apply a profile change only to an explicitly selected canary set.
    /// Other nodes may be streaming for another workflow and must not be
    /// reaped merely because an isolated benchmark advances its session.
    pub fn retain_compatible_nodes(
        &mut self,
        node_ids: &[u8],
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) {
        let incompatible: Vec<u8> = self
            .cameras
            .iter()
            .filter_map(|(node_id, camera)| {
                (node_ids.contains(node_id)
                    && !camera.matches(format, width, height, synchronized, capture_fps))
                .then_some(*node_id)
            })
            .collect();
        for node_id in incompatible {
            self.stop_node(node_id);
            self.retry_after.remove(&node_id);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, camera) in self.cameras.drain() {
            camera.stop("camera preview was stopped");
        }
        self.retry_after.clear();
    }

    pub fn stop_node(&mut self, node_id: u8) {
        if let Some(camera) = self.cameras.remove(&node_id) {
            camera.stop("USB camera is being reconfigured");
        }
    }

    pub fn can_retry(&self, node_id: u8) -> bool {
        self.retry_after
            .get(&node_id)
            .map(|deadline| Instant::now() >= *deadline)
            .unwrap_or(true)
    }

    pub fn note_failure(&mut self, node_id: u8) {
        self.retry_after
            .insert(node_id, Instant::now() + Duration::from_secs(5));
    }

    pub fn note_success(&mut self, node_id: u8) {
        self.retry_after.remove(&node_id);
    }

    pub fn invalidate_if(&mut self, node_id: u8, pipe: &Arc<CameraPipe>) {
        let remove = self
            .cameras
            .get(&node_id)
            .map(|active| Arc::ptr_eq(active, pipe))
            .unwrap_or(false);
        if remove {
            self.cameras.remove(&node_id);
            self.note_failure(node_id);
        }
    }

    /// Check Windows camera names before changing firmware mode. This prevents a
    /// UART-only node from being switched into UVC mode on every preview pull.
    pub fn device_available(&mut self, node_id: u8, format: UsbFormat) -> bool {
        let now = Instant::now();
        let refresh = self
            .last_device_scan
            .as_ref()
            .map(|(at, _)| now.duration_since(*at) > Duration::from_secs(3))
            .unwrap_or(true);
        if refresh {
            let listing = cached_directshow_devices(DEVICE_SCAN_CACHE_AGE).unwrap_or_default();
            self.last_device_scan = Some((now, listing));
        }
        let listing = &self.last_device_scan.as_ref().unwrap().1;
        listing_has_node_format(listing, node_id, format)
    }

    pub fn timing_needs_update(&self, node_id: u8, synchronized: bool, capture_fps: u32) -> bool {
        match self.known_timing.get(&node_id) {
            /* In free-running mode the requested FPS is a DirectShow media
             * selection; all advertised intervals share one firmware mode.
             * Re-arm firmware only when FREX is enabled/disabled, or when its
             * trigger cadence changes while synchronization remains enabled. */
            Some((was_synchronized, was_fps)) => {
                *was_synchronized != synchronized || (synchronized && *was_fps != capture_fps)
            }
            None => synchronized,
        }
    }

    pub fn note_timing(&mut self, node_id: u8, synchronized: bool, capture_fps: u32) {
        self.known_timing
            .insert(node_id, (synchronized, capture_fps));
    }

    pub fn active_pipe(
        &self,
        node_id: u8,
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) -> Option<Arc<CameraPipe>> {
        self.is_active(node_id, format, width, height, synchronized, capture_fps)
            .then(|| self.cameras.get(&node_id).cloned())
            .flatten()
    }

    pub fn install_pipe(&mut self, node_id: u8, pipe: CameraPipe) -> Arc<CameraPipe> {
        let pipe = Arc::new(pipe);
        if let Some(previous) = self.cameras.insert(node_id, Arc::clone(&pipe)) {
            previous.stop("USB camera was replaced");
        }
        self.note_success(node_id);
        pipe
    }
}

/// Opening a DirectShow graph may take several seconds and must never happen
/// while the global manager mutex is held. Otherwise one unavailable camera
/// blocks healthy nodes from retrieving their already-buffered frames.
pub fn open_camera(
    node_id: u8,
    format: UsbFormat,
    width: usize,
    height: usize,
    synchronized: bool,
    capture_fps: u32,
) -> Result<CameraPipe, String> {
    let names = [
        format!("FTMCS Camera {node_id}"),
        format!("FTMCS Node {node_id}"),
    ];
    let mut last_error = "USB camera not found".to_string();
    for attempt in 0..2 {
        for name in &names {
            match spawn_camera(name, format, width, height, synchronized, capture_fps) {
                Ok(pipe) => return Ok(pipe),
                Err(error) => last_error = error,
            }
        }
        if attempt == 0 {
            thread::sleep(Duration::from_millis(250));
        }
    }
    Err(last_error)
}

/// UVC is intentionally absent outside camera mode. After firmware is armed,
/// poll DirectShow until Windows finishes enumerating the device. This does
/// not borrow the manager: otherwise one node's six-second Windows lifecycle
/// blocks every other camera tile behind the manager mutex.
pub fn wait_for_device(
    node_id: u8,
    format: UsbFormat,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    /* A descriptor/format switch briefly leaves the old PnP record visible.
     * Force fresh scans and require a stable target-format device instead of
     * accepting the cached pre-transition camera immediately. */
    for _ in 0..10 {
        if cancelled() {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let mut consecutive = 0;
    loop {
        if cancelled() {
            return false;
        }
        let listing = cached_directshow_devices(Duration::ZERO).unwrap_or_default();
        if listing_has_node_format(&listing, node_id, format) {
            consecutive += 1;
            if consecutive >= 3 {
                return true;
            }
        } else {
            consecutive = 0;
        }
        if Instant::now() >= deadline {
            return false;
        }
        for _ in 0..4 {
            if cancelled() {
                return false;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Wait until Windows has actually removed the previous UVC instance before
/// arming a replacement. Without this barrier a fresh `mode uvc` can be
/// mistaken for the stale DirectShow device that is still leaving PnP.
pub fn wait_for_device_absent(
    node_id: u8,
    format: UsbFormat,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    let mut consecutive = 0;
    loop {
        if cancelled() {
            return false;
        }
        let listing = cached_directshow_devices(Duration::ZERO).unwrap_or_default();
        if !listing_has_node_format(&listing, node_id, format) {
            consecutive += 1;
            if consecutive >= 2 {
                return true;
            }
        } else {
            consecutive = 0;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

/// Device enumeration is global. Serialize scans from all camera tiles and
/// cache the result briefly so three tiles never launch three scanners.
fn cached_directshow_devices(max_age: Duration) -> Result<String, String> {
    let cache = DEVICE_SCAN_CACHE.get_or_init(|| Mutex::new(None));
    let mut cached = cache
        .lock()
        .map_err(|_| "USB device scan cache is unavailable".to_string())?;
    if let Some((scanned_at, listing)) = cached.as_ref() {
        if scanned_at.elapsed() <= max_age {
            return Ok(listing.clone());
        }
    }
    let listing = list_camera_devices()?;
    *cached = Some((Instant::now(), listing.clone()));
    Ok(listing)
}

fn listing_has_node_format(listing: &str, node_id: u8, format: UsbFormat) -> bool {
    let normalized = listing.replace("\r\n", "\n");
    let name = format!("FTMCS Camera {node_id}");
    let legacy_name = format!("FTMCS Node {node_id}");
    normalized.split("\n\n").any(|device| {
        if !(device.contains(&name) || device.contains(&legacy_name)) {
            return false;
        }
        /* Descriptor revisions deliberately get fresh adjacent VID/PIDs so
         * Windows cannot reuse stale UVC capabilities. JPEG uses the odd PID
         * and grayscale the following even PID; do not hard-code one revision. */
        let pid = device.find("PID_").and_then(|offset| {
            device
                .get(offset + 4..offset + 8)
                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
        });
        matches!(
            (pid.map(|value| value & 1), format),
            (Some(1), UsbFormat::Jpeg) | (Some(0), UsbFormat::Gray)
        )
    })
}

/// PnP enumeration is dramatically faster and more reliable than asking
/// DirectShow/FFmpeg for a global device list. On systems with virtual cameras,
/// FFmpeg can take several seconds before printing anything; that previously
/// made every physically present FTMCS camera look unavailable.
#[cfg(windows)]
fn list_camera_devices() -> Result<String, String> {
    let mut command = Command::new("pnputil");
    command.args(["/enum-devices", "/connected", "/class", "Camera"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let output = command
        .output()
        .map_err(|e| format!("could not enumerate Windows camera devices: {e}"))?;
    let listing = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(format!(
            "Windows camera enumeration failed ({}): {}",
            output.status,
            listing.trim()
        ));
    }
    Ok(listing)
}

#[cfg(not(windows))]
fn list_camera_devices() -> Result<String, String> {
    let mut command = Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "info",
        "-list_devices",
        "true",
        "-f",
        "dshow",
        "-i",
        "dummy",
    ]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not run ffmpeg for USB discovery: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child
            .try_wait()
            .map_err(|e| format!("could not poll USB discovery: {e}"))?
            .is_some()
        {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("could not collect USB discovery output: {e}"))?;
    Ok(format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

fn spawn_camera(
    name: &str,
    format: UsbFormat,
    width: usize,
    height: usize,
    synchronized: bool,
    capture_fps: u32,
) -> Result<CameraPipe, String> {
    let video_size = format!("{width}x{height}");
    let mut command = Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-fflags",
        "+discardcorrupt",
        "-f",
        "dshow",
        "-rtbufsize",
        "32M",
        "-video_size",
        &video_size,
    ]);
    let capture_fps_arg = capture_fps.max(1).to_string();
    match format {
        UsbFormat::Gray => command.args(["-framerate", "6", "-pixel_format", "yuyv422"]),
        UsbFormat::Jpeg => {
            command.args(["-framerate", capture_fps_arg.as_str(), "-vcodec", "mjpeg"])
        }
    };
    command.args([
        "-i",
        &format!("video={name}"),
        "-an",
        "-fps_mode",
        "passthrough",
    ]);
    match format {
        UsbFormat::Gray => {
            command.args(["-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"]);
        }
        UsbFormat::Jpeg => {
            // The UVC source is already MJPEG. Copy its packets instead of
            // decoding and re-encoding every preview frame.
            command.args(["-c:v", "copy", "-f", "image2pipe", "pipe:1"]);
        }
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not open USB camera `{name}`: {e}"))?;
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut child);
            return Err("ffmpeg did not expose a camera pipe".to_string());
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut child);
            return Err("ffmpeg did not expose a diagnostic pipe".to_string());
        }
    };
    let stderr_tail = Arc::new(Mutex::new(Vec::new()));
    let stderr_capture = Arc::clone(&stderr_tail);
    let stderr_reader = thread::spawn(move || read_stderr(stderr, stderr_capture));
    let frames = Arc::new(FrameSlot::new());
    let producer = Arc::clone(&frames);
    thread::spawn(move || match format {
        UsbFormat::Gray => read_gray_frames(stdout, producer, width, height),
        UsbFormat::Jpeg => read_jpeg_frames(stdout, producer, width, height),
    });
    let pipe = CameraPipe {
        child: Mutex::new(child),
        frames,
        stderr_tail,
        stderr_reader: Mutex::new(Some(stderr_reader)),
        format,
        width,
        height,
        synchronized,
        capture_fps,
    };
    if let Err(error) = pipe.wait_until_ready(Duration::from_secs(3)) {
        pipe.stop("USB camera startup failed");
        let diagnostics = pipe.stderr_tail();
        return Err(if diagnostics.is_empty() {
            format!("could not stream `{name}`: {error}")
        } else {
            format!("could not stream `{name}`: {error}; ffmpeg: {diagnostics}")
        });
    }
    Ok(pipe)
}

fn read_stderr(stderr: impl Read, tail: Arc<Mutex<Vec<u8>>>) {
    let mut reader = BufReader::new(stderr);
    let mut chunk = [0u8; 2048];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => count,
        };
        if let Ok(mut bytes) = tail.lock() {
            append_stderr_tail(&mut bytes, &chunk[..count]);
        }
    }
}

fn append_stderr_tail(bytes: &mut Vec<u8>, chunk: &[u8]) {
    if chunk.len() >= STDERR_TAIL_LIMIT {
        bytes.clear();
        bytes.extend_from_slice(&chunk[chunk.len() - STDERR_TAIL_LIMIT..]);
        return;
    }
    let required = bytes.len() + chunk.len();
    if required > STDERR_TAIL_LIMIT {
        bytes.drain(..required - STDERR_TAIL_LIMIT);
    }
    bytes.extend_from_slice(chunk);
}

fn read_gray_frames(stdout: impl Read, frames: Arc<FrameSlot>, width: usize, height: usize) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut frame = vec![0u8; width * height];
        if let Err(error) = reader.read_exact(&mut frame) {
            frames.publish(Err(format!("USB grayscale stream ended: {error}")));
            return;
        }
        frames.publish(Ok(frame));
    }
}

pub(crate) fn jpeg_dimensions(frame: &[u8]) -> Option<(usize, usize)> {
    if frame.len() < 4 || !frame.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut offset = 2usize;
    while offset + 1 < frame.len() {
        if frame[offset] != 0xFF {
            return None;
        }
        while offset < frame.len() && frame[offset] == 0xFF {
            offset += 1;
        }
        let marker = *frame.get(offset)?;
        offset += 1;
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let length = usize::from(u16::from_be_bytes([
            *frame.get(offset)?,
            *frame.get(offset + 1)?,
        ]));
        if length < 2 || offset.checked_add(length)? > frame.len() {
            return None;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if length < 8 {
                return None;
            }
            let height = usize::from(u16::from_be_bytes([
                *frame.get(offset + 3)?,
                *frame.get(offset + 4)?,
            ]));
            let width = usize::from(u16::from_be_bytes([
                *frame.get(offset + 5)?,
                *frame.get(offset + 6)?,
            ]));
            return (width > 0 && height > 0).then_some((width, height));
        }
        offset += length;
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct JpegTimingMetadata {
    sequence: u32,
    tick_us: u64,
    capture_us: u64,
}

fn jpeg_timing_metadata(frame: &[u8]) -> Option<JpegTimingMetadata> {
    if frame.len() < 4 || !frame.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut offset = 2usize;
    while offset + 1 < frame.len() {
        if frame[offset] != 0xFF {
            return None;
        }
        while offset < frame.len() && frame[offset] == 0xFF {
            offset += 1;
        }
        let marker = *frame.get(offset)?;
        offset += 1;
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let length = usize::from(u16::from_be_bytes([
            *frame.get(offset)?,
            *frame.get(offset + 1)?,
        ]));
        if length < 2 || offset.checked_add(length)? > frame.len() {
            return None;
        }
        if marker == 0xEF && length == 30 {
            let payload = frame.get(offset + 2..offset + length)?;
            if payload.get(0..4) == Some(b"FTM1") && payload.get(4) == Some(&1) {
                return Some(JpegTimingMetadata {
                    sequence: u32::from_le_bytes(payload.get(8..12)?.try_into().ok()?),
                    tick_us: u64::from_le_bytes(payload.get(12..20)?.try_into().ok()?),
                    capture_us: u64::from_le_bytes(payload.get(20..28)?.try_into().ok()?),
                });
            }
        }
        offset += length;
    }
    None
}

fn read_jpeg_frames(
    stdout: impl Read,
    frames: Arc<FrameSlot>,
    expected_width: usize,
    expected_height: usize,
) {
    let mut reader = BufReader::new(stdout);
    let mut chunk = [0u8; 8192];
    let mut frame = Vec::with_capacity(128 * 1024);
    let mut started = false;
    /* A DirectShow graph can close after Windows has consumed only part of a
     * bulk UVC frame.  Firmware must cancel that transfer to make the next
     * graph usable, but it cannot retract bytes already delivered to the host;
     * FFmpeg may terminate that boundary fragment with an emulated EOI.  Never
     * expose the first completed JPEG from a newly opened graph. */
    let mut discard_boundary_frame = true;
    let mut previous = 0u8;
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => {
                frames.publish(Err("USB JPEG stream ended".to_string()));
                return;
            }
            Ok(count) => count,
            Err(error) => {
                frames.publish(Err(format!("USB JPEG stream ended: {error}")));
                return;
            }
        };
        for &byte in &chunk[..count] {
            if !started {
                if previous == 0xFF && byte == 0xD8 {
                    frame.clear();
                    frame.extend_from_slice(&[0xFF, 0xD8]);
                    started = true;
                }
            } else {
                /* Do not treat an embedded FF D8 as a new frame. JPEG marker
                 * payloads (including the OV5640 quantization tables) may
                 * legally contain those bytes; only EOI terminates the frame.
                 * A boundary fragment joined to the next image is discarded
                 * by the first-frame policy below. */
                frame.push(byte);
                if previous == 0xFF && byte == 0xD9 {
                    let completed = std::mem::take(&mut frame);
                    if discard_boundary_frame {
                        discard_boundary_frame = false;
                    } else if jpeg_dimensions(&completed) == Some((expected_width, expected_height))
                    {
                        frames.publish(Ok(completed));
                    } else {
                        /* DirectShow can briefly expose the previous profile at
                         * graph startup. Drop it rather than relabeling it with
                         * the requested dimensions. */
                    }
                    frame = Vec::with_capacity(128 * 1024);
                    started = false;
                } else if frame.len() > 2 * 1024 * 1024 {
                    frame.clear();
                    started = false;
                }
            }
            previous = byte;
        }
    }
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
}

#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::{
        append_stderr_tail, jpeg_dimensions, jpeg_timing_metadata, listing_has_node_format,
        FrameSlot, JpegTimingMetadata, UsbCameraManager, UsbFormat, STDERR_TAIL_LIMIT,
    };

    #[test]
    fn latest_usb_slot_counts_source_frames_and_replacements() {
        let slot = FrameSlot::new();
        slot.publish(Ok(vec![1]));
        slot.publish(Ok(vec![2]));
        let state = slot.state.lock().unwrap();
        assert_eq!(state.sequence, 2);
        assert_eq!(state.replaced, 1);
        assert_eq!(state.latest.as_ref().unwrap().as_ref().unwrap(), &[2]);
        assert!(state.arrival_unix_us > 0);
    }

    #[test]
    fn matches_node_and_wire_format_in_the_same_pnp_record() {
        let listing = "Instance ID: USB\\VID_303A&PID_8009&MI_00\\A\r\n\
Device Description: FTMCS Camera 0\r\n\r\n\
Instance ID: USB\\VID_303A&PID_800A&MI_00\\B\r\n\
Device Description: FTMCS Camera 1\r\n";

        assert!(listing_has_node_format(listing, 0, UsbFormat::Jpeg));
        assert!(!listing_has_node_format(listing, 0, UsbFormat::Gray));
        assert!(listing_has_node_format(listing, 1, UsbFormat::Gray));
        assert!(!listing_has_node_format(listing, 1, UsbFormat::Jpeg));
    }

    #[test]
    fn free_running_fps_changes_do_not_require_firmware_rearm() {
        let mut cameras = UsbCameraManager::new();
        cameras.note_timing(2, false, 120);

        assert!(!cameras.timing_needs_update(2, false, 30));
        assert!(cameras.timing_needs_update(2, true, 30));
    }

    #[test]
    fn synchronized_cadence_changes_require_firmware_rearm() {
        let mut cameras = UsbCameraManager::new();
        cameras.note_timing(2, true, 60);

        assert!(!cameras.timing_needs_update(2, true, 60));
        assert!(cameras.timing_needs_update(2, true, 30));
        assert!(cameras.timing_needs_update(2, false, 60));
    }

    #[test]
    fn stderr_capture_keeps_only_the_bounded_tail() {
        let mut tail = vec![b'a'; STDERR_TAIL_LIMIT - 2];
        append_stderr_tail(&mut tail, b"bcde");
        assert_eq!(tail.len(), STDERR_TAIL_LIMIT);
        assert_eq!(&tail[STDERR_TAIL_LIMIT - 4..], b"bcde");

        let oversized = vec![b'z'; STDERR_TAIL_LIMIT + 7];
        append_stderr_tail(&mut tail, &oversized);
        assert_eq!(tail, vec![b'z'; STDERR_TAIL_LIMIT]);
    }

    #[test]
    fn jpeg_dimensions_reads_sof_and_rejects_truncated_headers() {
        let jpeg = [
            0xFF, 0xD8, // SOI
            0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, // APP0
            0xFF, 0xDB, 0x00, 0x06, 0xFF, 0xD8, 0x00, 0x01, // DQT payload may contain FF D8
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x01, 0x01, 0x11,
            0x00, // SOF0: 640x480
            0xFF, 0xDA,
        ];
        assert_eq!(jpeg_dimensions(&jpeg), Some((640, 480)));
        assert_eq!(jpeg_dimensions(&jpeg[..12]), None);
        assert_eq!(jpeg_dimensions(&[0xFF, 0xD8, 0xFF, 0xDA]), None);
    }

    #[test]
    fn jpeg_app15_carries_authoritative_sync_timing() {
        let sequence = 42u32;
        let tick_us = 12_345_000u64;
        let capture_us = 12_345_019u64;
        let mut jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xEF, 0x00, 0x1E, b'F', b'T', b'M', b'1', 1, 1, 0, 0,
        ];
        jpeg.extend_from_slice(&sequence.to_le_bytes());
        jpeg.extend_from_slice(&tick_us.to_le_bytes());
        jpeg.extend_from_slice(&capture_us.to_le_bytes());
        jpeg.extend_from_slice(&[0xFF, 0xDA]);

        assert_eq!(
            jpeg_timing_metadata(&jpeg),
            Some(JpegTimingMetadata {
                sequence,
                tick_us,
                capture_us,
            })
        );
    }
}
