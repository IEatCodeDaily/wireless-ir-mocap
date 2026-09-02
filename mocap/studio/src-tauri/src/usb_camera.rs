use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const DEVICE_SCAN_CACHE_AGE: Duration = Duration::from_millis(500);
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
}

struct FrameSlot {
    latest: Mutex<Option<Result<Vec<u8>, String>>>,
    ready: Condvar,
}

impl FrameSlot {
    fn new() -> Self {
        Self {
            latest: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    fn publish(&self, frame: Result<Vec<u8>, String>) {
        if let Ok(mut latest) = self.latest.lock() {
            // Replace an unread frame instead of queueing stale camera data.
            *latest = Some(frame);
            self.ready.notify_one();
        }
    }
}

pub struct CameraPipe {
    child: Mutex<Child>,
    frames: Arc<FrameSlot>,
    format: UsbFormat,
    width: usize,
    height: usize,
    synchronized: bool,
    capture_fps: u32,
}

impl Drop for CameraPipe {
    fn drop(&mut self) {
        if let Ok(child) = self.child.get_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl CameraPipe {
    fn stop(&self, reason: &str) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Wake a request currently blocked in next_frame so a format or
        // resolution switch cannot leave the old DirectShow graph alive.
        self.frames.publish(Err(reason.to_string()));
    }

    pub fn next_frame(&self) -> Result<UsbFrame, String> {
        let latest = self
            .frames
            .latest
            .lock()
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        let (mut latest, timeout) = self
            .frames
            .ready
            .wait_timeout_while(latest, Duration::from_secs(3), |frame| frame.is_none())
            .map_err(|_| "USB camera frame buffer is unavailable".to_string())?;
        if timeout.timed_out() && latest.is_none() {
            return Err("USB camera produced no frame within 3 seconds".to_string());
        }
        let data = latest
            .take()
            .ok_or_else(|| "USB camera produced no frame".to_string())??;
        Ok(UsbFrame {
            format: self.format,
            width: self.width,
            height: self.height,
            data,
        })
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
            .map(|camera| {
                camera.format == format
                    && camera.width == width
                    && camera.height == height
                    && camera.synchronized == synchronized
                    && camera.capture_fps == capture_fps
            })
            .unwrap_or(false)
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

    pub fn any_device_available(&mut self, node_id: u8) -> bool {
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
        listing_has_node(&self.last_device_scan.as_ref().unwrap().1, node_id)
    }

    pub fn timing_needs_update(&self, node_id: u8, synchronized: bool, capture_fps: u32) -> bool {
        match self.known_timing.get(&node_id) {
            Some(current) => *current != (synchronized, capture_fps),
            None => synchronized,
        }
    }

    pub fn note_timing(&mut self, node_id: u8, synchronized: bool, capture_fps: u32) {
        self.known_timing
            .insert(node_id, (synchronized, capture_fps));
    }

    pub fn acquire(
        &mut self,
        node_id: u8,
        format: UsbFormat,
        width: usize,
        height: usize,
        synchronized: bool,
        capture_fps: u32,
    ) -> Result<Arc<CameraPipe>, String> {
        let replace = self
            .cameras
            .get(&node_id)
            .map(|camera| {
                camera.format != format
                    || camera.width != width
                    || camera.height != height
                    || camera.synchronized != synchronized
                    || camera.capture_fps != capture_fps
            })
            .unwrap_or(true);
        if replace {
            if let Some(previous) = self.cameras.remove(&node_id) {
                previous.stop("USB camera is being reconfigured");
            }
            let names = [
                format!("FTMCS Camera {node_id}"),
                format!("FTMCS Node {node_id}"),
            ];
            let mut last_error = "USB camera not found".to_string();
            for name in names {
                match spawn_camera(&name, format, width, height, synchronized, capture_fps) {
                    Ok(pipe) => {
                        self.cameras.insert(node_id, Arc::new(pipe));
                        self.note_success(node_id);
                        break;
                    }
                    Err(error) => last_error = error,
                }
            }
            if !self.cameras.contains_key(&node_id) {
                return Err(last_error);
            }
        }
        self.cameras
            .get(&node_id)
            .cloned()
            .ok_or_else(|| "USB camera unavailable".to_string())
    }
}

/// UVC is intentionally absent outside camera mode. After firmware is armed,
/// poll DirectShow until Windows finishes enumerating the device. This does
/// not borrow the manager: otherwise one node's six-second Windows lifecycle
/// blocks every other camera tile behind the manager mutex.
pub fn wait_for_device(node_id: u8, format: UsbFormat, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    /* A descriptor/format switch briefly leaves the old PnP record visible.
     * Force fresh scans and require a stable target-format device instead of
     * accepting the cached pre-transition camera immediately. */
    thread::sleep(Duration::from_millis(500));
    let mut consecutive = 0;
    loop {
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
        thread::sleep(Duration::from_millis(200));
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

fn listing_has_node(listing: &str, node_id: u8) -> bool {
    listing.contains(&format!("FTMCS Camera {node_id}"))
        || listing.contains(&format!("FTMCS Node {node_id}"))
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
        .stderr(Stdio::null());
    hide_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not open USB camera `{name}`: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg did not expose a camera pipe".to_string())?;
    let frames = Arc::new(FrameSlot::new());
    let producer = Arc::clone(&frames);
    thread::spawn(move || match format {
        UsbFormat::Gray => read_gray_frames(stdout, producer, width, height),
        UsbFormat::Jpeg => read_jpeg_frames(stdout, producer),
    });
    Ok(CameraPipe {
        child: Mutex::new(child),
        frames,
        format,
        width,
        height,
        synchronized,
        capture_fps,
    })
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

fn read_jpeg_frames(stdout: impl Read, frames: Arc<FrameSlot>) {
    let mut reader = BufReader::new(stdout);
    let mut chunk = [0u8; 8192];
    let mut frame = Vec::with_capacity(128 * 1024);
    let mut started = false;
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
                frame.push(byte);
                if previous == 0xFF && byte == 0xD9 {
                    let completed = std::mem::take(&mut frame);
                    frames.publish(Ok(completed));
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
    use super::{listing_has_node_format, UsbFormat};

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
}
