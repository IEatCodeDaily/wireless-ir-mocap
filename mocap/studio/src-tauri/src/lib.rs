// Mocap Studio Tauri app. Rust backend (mocap-io NodeRegistry) in managed
// state; background thread polls + emits `nodes` events. Commands do I/O
// OUTSIDE the registry lock (review C1 fix).

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, path::PathBuf, process::Command};

use serde::Serialize;
use tauri::{Emitter, Manager, State};

use mocap_io::{Connection, NodeRegistry, NodeState};

mod usb_camera;
use usb_camera::{wait_for_device, UsbCameraManager, UsbFormat};

const WIFI_BASE: &str = "192.168.137";

struct AppState {
    registry: Arc<Mutex<NodeRegistry>>,
    discovery: Arc<Mutex<()>>,
    usb_cameras: Arc<Mutex<UsbCameraManager>>,
}

/// Reject commands containing newlines (review M1: injection prevention).
fn sanitize(cmd: &str) -> Result<(), String> {
    if cmd.contains('\n') || cmd.contains('\r') {
        Err("command contains newline character".into())
    } else {
        Ok(())
    }
}

/// Validate resolution against an allowlist (review M1).
fn validate_res(res: &str) -> Result<(), String> {
    match res {
        "qvga" | "vga" | "hd" | "fhd" | "sxga" => Ok(()),
        _ => Err(format!("invalid resolution: {res}")),
    }
}

// ---- DTO (matches the frontend NodeState interface) ----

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
    last_status_at: Option<u64>,
    last_error: Option<String>,
}

fn conn_str(c: &Connection) -> &'static str {
    match c {
        Connection::Usb => "usb",
        Connection::Wifi => "wifi",
        Connection::Both => "both",
    }
}

fn to_dto(n: &NodeState) -> NodeDto {
    let st = n.status.as_ref();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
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
        connection: conn_str(&n.connection).to_string(),
        camera_running: false,
        sync_valid: st.map(|s| s.model_valid).unwrap_or(false),
        drift_ppm: st.and_then(|s| s.drift_ppm),
        resid_ns_std: st.and_then(|s| s.resid_ns_std),
        resid_ns_max: st.and_then(|s| s.resid_ns_max),
        r2: st.and_then(|s| s.r2),
        rtt_med_ns: st.and_then(|s| s.rtt_med_ns),
        last_status_at: Some(now),
        last_error: None,
    }
}

#[derive(Serialize, Clone)]
struct NodesEvent {
    nodes: Vec<NodeDto>,
}

// ---- Phase 3: IRP1 centroid events ----

#[derive(Serialize, Clone)]
struct MarkerDto {
    x: f32,
    y: f32,
    area: u16,
    peak: u8,
}

#[derive(Serialize, Clone)]
struct CentroidsEvent {
    camera_id: u8,
    sequence: u32,
    capture_us: u64,
    width: u16,
    height: u16,
    frame_ready_us: u16,
    detection_us: u16,
    preprocess_us: u16,
    markers: Vec<MarkerDto>,
}

// ---- Lock-free I/O helpers (review C1: never do I/O under the lock) ----

/// Snapshot a node's channel info under the lock, then release. The caller
/// does serial/TCP I/O lock-free.
fn channel_info(
    state: &State<'_, AppState>,
    key: &str,
) -> Result<(Option<String>, Option<String>), String> {
    state
        .registry
        .lock()
        .unwrap()
        .channel_info(key)
        .ok_or_else(|| format!("node not found: {key}"))
}

/// Send a command via USB-CDC (preferred) with Wi-Fi fallback. Lock-free.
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
        if cmd == "cam on vga gray" && lower.contains("cam <detect|on|off|exp>") {
            return Err(format!(
                "device is running legacy firmware without raw grayscale streaming; install the current firmware\n{out}"
            ));
        }
        return Err(format!("device rejected `{cmd}`\n{out}"));
    }
    if lower.contains(" failed") || lower.starts_with("failed") {
        return Err(out);
    }
    Ok(out)
}

fn transport_reply(label: &str, out: String) -> String {
    if out.trim().is_empty() {
        format!("via {label}\nOK")
    } else {
        format!("via {label}\n{out}")
    }
}

fn send_cmd_lockfree(
    usb_port: &Option<String>,
    ip: &Option<String>,
    cmd: &str,
) -> Result<String, String> {
    let mut usb_error = None;
    if let Some(port) = usb_port {
        match mocap_io::SerialSession::open(port) {
            Ok(mut s) => match s.command(cmd) {
                Ok(out) => {
                    let out = checked_reply(cmd, out)?;
                    return Ok(transport_reply(&format!("USB {port}"), out));
                }
                Err(e) => usb_error = Some(e.to_string()),
            },
            Err(e) => usb_error = Some(e.to_string()),
        }
    }
    if let Some(ip) = ip {
        let out = mocap_io::NetworkSession::new(ip)
            .command(cmd)
            .map_err(|e| match usb_error {
                Some(ref usb) => format!("USB failed ({usb}); Wi-Fi failed ({e})"),
                None => e.to_string(),
            })?;
        let out = checked_reply(cmd, out)?;
        let label = match usb_error {
            Some(usb) => format!("Wi-Fi {ip} (USB unavailable: {usb})"),
            None => format!("Wi-Fi {ip}"),
        };
        return Ok(transport_reply(&label, out));
    }
    match usb_error {
        Some(e) => Err(format!("USB unavailable: {e}; no Wi-Fi channel")),
        None => Err("no available channel".into()),
    }
}

// ---- Tauri commands ----

#[tauri::command]
fn list_nodes(state: State<'_, AppState>) -> Vec<NodeDto> {
    state
        .registry
        .lock()
        .unwrap()
        .snapshot()
        .iter()
        .map(to_dto)
        .collect()
}

#[tauri::command]
fn send_command(state: State<'_, AppState>, key: String, cmd: String) -> Result<String, String> {
    sanitize(&cmd)?;
    /* Discovery uses the firmware's single-client TCP console too. Serialize
     * interactive commands with discovery so a command never sits behind the
     * scanner and times out waiting for the initial prompt. */
    let _control = state
        .discovery
        .lock()
        .map_err(|_| "command transport gate is unavailable".to_string())?;
    let (usb_port, ip) = channel_info(&state, &key)?;
    send_cmd_lockfree(&usb_port, &ip, &cmd)
}

#[tauri::command]
fn cam_on(state: State<'_, AppState>, key: String, res: String) -> Result<String, String> {
    validate_res(&res)?;
    let (usb_port, ip) = channel_info(&state, &key)?;
    state
        .usb_cameras
        .lock()
        .map_err(|_| "USB camera manager is unavailable".to_string())?
        .stop_all();
    /* Camera preview is an exclusive mode. Explicitly stop FRAME_SYNC,
     * LIVE_TRACK, or UVC before asking firmware for the grayscale server. */
    let _ = send_cmd_lockfree(&usb_port, &ip, "mode off");
    send_cmd_lockfree(&usb_port, &ip, &format!("cam on {res} gray"))
}

#[tauri::command]
fn cam_off(state: State<'_, AppState>, key: String) -> Result<String, String> {
    state
        .usb_cameras
        .lock()
        .map_err(|_| "USB camera manager is unavailable".to_string())?
        .stop_all();
    send_command(state, key, "cam off".to_string())
}

#[tauri::command]
fn identify_node(state: State<'_, AppState>, key: String) -> Result<String, String> {
    send_command(state, key, "identify".to_string())
}

#[tauri::command]
fn restart_node(state: State<'_, AppState>, key: String) -> Result<String, String> {
    send_command(state, key, "restart".to_string())
}

const UART_BOOTLOADER: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/bootloader/bootloader.bin"
));
const UART_PARTITIONS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/partition_table/partition-table.bin"
));
const UART_OTA_DATA: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../firmware/ftm_clocksync/build-perf/ota_data_initial.bin"
));

fn validate_uart_port(port: &str) -> Result<String, String> {
    let port = port.trim().to_ascii_uppercase();
    let digits = port
        .strip_prefix("COM")
        .filter(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| "UART port must be COM followed by digits".to_string())?;
    let number = digits
        .parse::<u16>()
        .map_err(|_| "UART port number is invalid".to_string())?;
    if number == 0 || number > 255 {
        return Err("UART port must be between COM1 and COM255".into());
    }
    Ok(format!("COM{number}"))
}

fn find_esptool() -> Result<PathBuf, String> {
    if let Ok(environment) = std::env::var("IDF_PYTHON_ENV_PATH") {
        let candidate = PathBuf::from(environment)
            .join("Scripts")
            .join("esptool.exe");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let envs = PathBuf::from(profile).join(".espressif").join("python_env");
        if let Ok(entries) = fs::read_dir(envs) {
            let mut candidates: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path().join("Scripts").join("esptool.exe"))
                .filter(|path| path.is_file())
                .collect();
            candidates.sort();
            if let Some(candidate) = candidates.pop() {
                return Ok(candidate);
            }
        }
    }
    Err("Espressif esptool.exe was not found; install ESP-IDF Tools first".into())
}

fn flash_uart(port: String, firmware: Vec<u8>) -> Result<String, String> {
    let port = validate_uart_port(&port)?;
    if firmware.len() < 64 * 1024 || firmware.len() > 0x400000 {
        return Err(format!(
            "application image size {} is outside the 64 KiB–4 MiB OTA slot range",
            firmware.len()
        ));
    }
    if firmware.first().copied() != Some(0xe9) {
        return Err("not an ESP application image (missing 0xE9 header)".into());
    }

    let esptool = find_esptool()?;
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp =
        std::env::temp_dir().join(format!("ftmcs-uart-flash-{}-{unique}", std::process::id()));
    fs::create_dir(&temp).map_err(|e| format!("could not create flash workspace: {e}"))?;

    let result = (|| {
        let app = temp.join("application.bin");
        let bootloader = temp.join("bootloader.bin");
        let partitions = temp.join("partition-table.bin");
        let ota_data = temp.join("ota_data_initial.bin");
        fs::write(&app, &firmware).map_err(|e| format!("could not stage application: {e}"))?;
        fs::write(&bootloader, UART_BOOTLOADER)
            .map_err(|e| format!("could not stage bootloader: {e}"))?;
        fs::write(&partitions, UART_PARTITIONS)
            .map_err(|e| format!("could not stage partition table: {e}"))?;
        fs::write(&ota_data, UART_OTA_DATA)
            .map_err(|e| format!("could not stage OTA selector: {e}"))?;

        let inspect = Command::new(&esptool)
            .args(["--chip", "esp32s3", "image_info"])
            .arg(&app)
            .output()
            .map_err(|e| format!("could not validate image with esptool: {e}"))?;
        if !inspect.status.success() {
            return Err(format!(
                "esptool rejected the application image: {}",
                String::from_utf8_lossy(&inspect.stderr).trim()
            ));
        }

        let output = Command::new(&esptool)
            .args([
                "--chip",
                "esp32s3",
                "--port",
                &port,
                "--baud",
                "460800",
                "--before",
                "default_reset",
                "--after",
                "hard_reset",
                "write_flash",
                "--flash_mode",
                "dio",
                "--flash_size",
                "16MB",
                "--flash_freq",
                "80m",
                "0x0",
            ])
            .arg(&bootloader)
            .arg("0x8000")
            .arg(&partitions)
            .arg("0xf000")
            .arg(&ota_data)
            .arg("0x20000")
            .arg(&app)
            .output()
            .map_err(|e| format!("could not start esptool: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() {
            return Err(format!(
                "UART flash failed on {port}. Hold BOOT while resetting the node, then retry.\n{}{}",
                stdout.trim(), stderr.trim()
            ));
        }
        Ok(format!(
            "Flashed and verified {port} ({} bytes). Node restarted; NVS configuration was preserved.",
            firmware.len()
        ))
    })();
    let _ = fs::remove_dir_all(&temp);
    result
}

#[tauri::command]
async fn uart_flash_firmware(
    state: State<'_, AppState>,
    port: String,
    firmware: Vec<u8>,
) -> Result<String, String> {
    state
        .usb_cameras
        .lock()
        .map_err(|_| "USB camera manager is unavailable".to_string())?
        .stop_all();
    tauri::async_runtime::spawn_blocking(move || flash_uart(port, firmware))
        .await
        .map_err(|error| format!("UART flash worker failed: {error}"))?
}

#[tauri::command]
fn set_node_id(state: State<'_, AppState>, key: String, id: u8) -> Result<String, String> {
    send_command(state, key, format!("node_id {id}"))
}

#[tauri::command]
async fn frame(
    state: State<'_, AppState>,
    key: String,
    prefer_jpeg: bool,
    resolution: String,
    transport: String,
    synchronized: bool,
    capture_fps: u32,
) -> Result<tauri::ipc::Response, String> {
    let (resolution, width, height) = preview_geometry(&resolution)?;
    let transport = PreviewTransport::parse(&transport)?;
    let (usb, ip, node_id) = {
        let registry = state.registry.lock().unwrap();
        let node = registry
            .snapshot()
            .iter()
            .find(|node| {
                node.key == key
                    || node.usb_port.as_deref() == Some(key.as_str())
                    || node.ip.as_deref() == Some(key.as_str())
            })
            .cloned()
            .ok_or_else(|| format!("node not found: {key}"))?;
        (node.usb_port, node.ip, node.node_id)
    };
    let usb_cameras = Arc::clone(&state.usb_cameras);
    let control = Arc::clone(&state.discovery);
    let payload = tauri::async_runtime::spawn_blocking(move || {
        frame_blocking(
            usb_cameras,
            control,
            usb,
            ip,
            node_id,
            prefer_jpeg,
            transport,
            synchronized,
            capture_fps,
            resolution,
            width,
            height,
        )
    })
    .await
    .map_err(|error| format!("camera worker failed: {error}"))??;
    Ok(tauri::ipc::Response::new(payload))
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PreviewTransport {
    Auto,
    Usb,
    Wifi,
}

impl PreviewTransport {
    fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "usb" => Ok(Self::Usb),
            "wifi" | "tcp" => Ok(Self::Wifi),
            _ => Err(format!(
                "unsupported camera transport `{value}`; expected auto, usb, or wifi"
            )),
        }
    }
}

fn preview_geometry(resolution: &str) -> Result<(&'static str, usize, usize), String> {
    match resolution.to_ascii_lowercase().as_str() {
        "qvga" => Ok(("qvga", 320, 240)),
        "vga" => Ok(("vga", 640, 480)),
        "hd" => Ok(("hd", 1280, 720)),
        "fhd" => Ok(("fhd", 1920, 1080)),
        "sxga" => Ok(("sxga", 1280, 1024)),
        _ => Err(format!(
            "unsupported camera resolution `{resolution}`; expected qvga, vga, hd, fhd, or sxga"
        )),
    }
}

fn max_usb_mjpeg_fps(width: usize, height: usize) -> u32 {
    match (width, height) {
        (320, 240) => 120,
        (640, 480) => 90,
        (1280, 720) => 60,
        (1920, 1080) => 30,
        _ => 30,
    }
}

fn frame_blocking(
    usb_cameras: Arc<Mutex<UsbCameraManager>>,
    control: Arc<Mutex<()>>,
    usb: Option<String>,
    ip: Option<String>,
    node_id: Option<u8>,
    prefer_jpeg: bool,
    transport: PreviewTransport,
    synchronized: bool,
    capture_fps: u32,
    resolution: &'static str,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let requested_capture_fps = capture_fps;
    let usb_format = if prefer_jpeg {
        UsbFormat::Jpeg
    } else {
        UsbFormat::Gray
    };
    let native_usb_supported = prefer_jpeg || (width == 320 && height == 240);
    let usb_capture_fps = if prefer_jpeg {
        let maximum = max_usb_mjpeg_fps(width, height);
        let maximum = if synchronized {
            maximum.min(60)
        } else {
            maximum
        };
        if requested_capture_fps == 0 {
            maximum
        } else {
            requested_capture_fps.clamp(1, maximum)
        }
    } else {
        /* The current diagnostic USB grayscale descriptor is fixed at 6 FPS.
         * Tracking does not use this path; it will consume raw sensor Y. */
        6
    };
    if transport == PreviewTransport::Wifi && prefer_jpeg {
        return Err("full color uses USB MJPEG; Wi-Fi preview is grayscale-only".into());
    }
    if transport == PreviewTransport::Usb && !native_usb_supported {
        return Err("USB grayscale supports QVGA only; choose QVGA, or use Wi-Fi grayscale".into());
    }

    let mut usb_attempt_error: Option<String> = None;
    if let Some(node_id) =
        node_id.filter(|_| transport != PreviewTransport::Wifi && native_usb_supported)
    {
        let mut enumerated_now = false;
        let (active, can_retry, device_present, any_device_present, timing_update) = {
            let mut cameras = usb_cameras
                .lock()
                .map_err(|_| "USB camera manager is unavailable".to_string())?;
            let active = cameras.is_active(
                node_id,
                usb_format,
                width,
                height,
                synchronized,
                usb_capture_fps,
            );
            if active {
                /* The live FFmpeg pipe is stronger evidence than a fresh PnP
                 * listing. Never launch pnputil while serving frames: it held
                 * the global camera mutex and stalled every tile periodically. */
                (true, true, true, true, false)
            } else {
                (
                    false,
                    cameras.can_retry(node_id),
                    cameras.device_available(node_id, usb_format),
                    cameras.any_device_available(node_id),
                    cameras.timing_needs_update(node_id, synchronized, usb_capture_fps),
                )
            }
        };
        /* Windows PnP is the live cable/device authority. The ESP32-S3
         * bus-reset interrupt is sticky and only means a host was seen at some
         * point. Auto arms UVC only when its camera is already enumerated;
         * explicit USB is allowed to request a descriptor transition. */
        let should_arm_usb = transport == PreviewTransport::Usb || any_device_present;

        /* An already-enumerated matching UVC device is configured by the host:
         * DirectShow/UVC negotiates resolution and FPS without any CDC/Wi-Fi
         * command or USB reset. Out-of-band control is needed only to enter
         * UVC, switch the descriptor wire format, or change sync scheduling. */
        if !active
            && can_retry
            && should_arm_usb
            && (!device_present || timing_update)
            && (ip.is_some() || usb.is_some())
        {
            usb_cameras
                .lock()
                .map_err(|_| "USB camera manager is unavailable".to_string())?
                .stop_node(node_id);
            let wire_format = if prefer_jpeg { "jpeg" } else { "gray" };
            let sync_arg = if synchronized {
                format!(" sync {usb_capture_fps}")
            } else {
                String::new()
            };
            let uvc_cmd = format!("mode uvc {width} {wire_format}{sync_arg} --nomesh");
            let transition = {
                let _control = control
                    .lock()
                    .map_err(|_| "camera control gate is unavailable".to_string())?;
                if ip.is_some() {
                    send_cmd_lockfree(&None, &ip, &uvc_cmd)
                } else {
                    send_cmd_lockfree(&usb, &None, &uvc_cmd)
                }
            };
            enumerated_now = wait_for_device(node_id, usb_format, Duration::from_secs(8));
            if !enumerated_now {
                usb_cameras
                    .lock()
                    .map_err(|_| "USB camera manager is unavailable".to_string())?
                    .note_failure(node_id);
                if transition.is_err() && ip.is_none() {
                    return Err(transition.unwrap_err());
                }
            } else {
                let mut cameras = usb_cameras
                    .lock()
                    .map_err(|_| "USB camera manager is unavailable".to_string())?;
                cameras.note_timing(node_id, synchronized, usb_capture_fps);
            }
        }

        // Honor the retry backoff after DirectShow opened a device but
        // produced no frames. Without this gate every Auto preview call
        // spawned another FFmpeg graph, waited three seconds, then fell back
        // to TCP, making USB appear permanently stuck.
        let should_try_usb = active || enumerated_now || (can_retry && device_present);
        if should_try_usb {
            let camera = usb_cameras
                .lock()
                .map_err(|_| "USB camera manager is unavailable".to_string())?
                .acquire(
                    node_id,
                    usb_format,
                    width,
                    height,
                    synchronized,
                    usb_capture_fps,
                );
            match camera {
                Ok(camera) => match camera.next_frame() {
                    Ok(frame) => {
                        let mut payload = Vec::with_capacity(frame.data.len() + 9);
                        payload.push(match frame.format {
                            UsbFormat::Gray => b'g',
                            UsbFormat::Jpeg => b't',
                        });
                        payload.extend_from_slice(&(frame.width as u32).to_le_bytes());
                        payload.extend_from_slice(&(frame.height as u32).to_le_bytes());
                        payload.extend_from_slice(&0u64.to_le_bytes());
                        payload.extend_from_slice(&0u64.to_le_bytes());
                        payload.extend_from_slice(&frame.data);
                        return Ok(payload);
                    }
                    Err(error) => {
                        usb_attempt_error = Some(error);
                        usb_cameras
                            .lock()
                            .map_err(|_| "USB camera manager is unavailable".to_string())?
                            .invalidate_if(node_id, &camera);
                    }
                },
                Err(error) => {
                    // A DirectShow listing can outlive a disconnected/re-enumerating device.
                    usb_attempt_error = Some(error);
                    usb_cameras
                        .lock()
                        .map_err(|_| "USB camera manager is unavailable".to_string())?
                        .note_failure(node_id);
                }
            }
        }
        if transport == PreviewTransport::Usb {
            return Err(usb_attempt_error.unwrap_or_else(|| format!(
                "native OTG/UVC camera for node {node_id} is not available; UART control alone does not provide video"
            )));
        }
    }

    if prefer_jpeg {
        return Err("USB JPEG was requested, but this node has no available native USB camera; TCP JPEG is disabled".into());
    }

    let ip =
        ip.ok_or_else(|| "native USB camera unavailable and node has no Wi-Fi IP".to_string())?;
    let wifi_capture_fps = if synchronized {
        if requested_capture_fps == 0 {
            30
        } else {
            requested_capture_fps.clamp(1, 30)
        }
    } else {
        0
    };
    let mut tcp_frame = mocap_io::tcp_stream::grab_one_frame(&ip);
    if tcp_frame
        .as_ref()
        .map(|frame| {
            !frame.is_gray
                || frame.width as usize != width
                || frame.height as usize != height
                || synchronized != (frame.tick_us != 0)
        })
        .unwrap_or(true)
    {
        /* Camera off, stale JPEG server, or a format transition: force the
         * only supported network mode and retry once. */
        let _control = control
            .lock()
            .map_err(|_| "camera control gate is unavailable".to_string())?;
        let _ = send_cmd_lockfree(&usb, &Some(ip.clone()), "mode off --nomesh");
        let configure = if synchronized {
            let period_ms = (1000 / wifi_capture_fps.max(1)).max(10);
            format!("sync_cap on {period_ms} {resolution}")
        } else {
            format!("cam on {resolution} gray")
        };
        send_cmd_lockfree(&usb, &Some(ip.clone()), &configure)?;
        let settle_ms = if synchronized {
            (1000 / wifi_capture_fps.max(1)).max(10) + 250
        } else {
            250
        };
        std::thread::sleep(Duration::from_millis(settle_ms.into()));
        tcp_frame = mocap_io::tcp_stream::grab_one_frame(&ip);
    }
    let frame = tcp_frame.map_err(|e| e.to_string())?;
    if !frame.is_gray {
        return Err("node attempted TCP JPEG; network JPEG is blocked by Studio".into());
    }
    /* Small binary envelope for the webview:
     * marker + width LE32 + height LE32 + frame bytes. */
    let mut payload = Vec::with_capacity(frame.data.len() + 9);
    payload.push(b'G');
    payload.extend_from_slice(&(frame.width as u32).to_le_bytes());
    payload.extend_from_slice(&(frame.height as u32).to_le_bytes());
    payload.extend_from_slice(&frame.tick_us.to_le_bytes());
    payload.extend_from_slice(&frame.cap_us.to_le_bytes());
    payload.extend_from_slice(&frame.data);
    Ok(payload)
}

#[tauri::command]
fn stop_camera_previews(state: State<'_, AppState>) -> Result<String, String> {
    state
        .usb_cameras
        .lock()
        .map_err(|_| "USB camera manager is unavailable".to_string())?
        .stop_all();
    Ok("camera preview stopped".to_string())
}

#[tauri::command]
fn refresh_nodes(state: State<'_, AppState>) -> Vec<NodeDto> {
    let _discovery = state.discovery.lock().unwrap();
    let discovered = NodeRegistry::discover(WIFI_BASE);
    let nodes = state.registry.lock().unwrap().update(discovered);
    nodes.iter().map(to_dto).collect()
}

#[derive(Serialize, Clone)]
struct CalibrationResultDto {
    rms: f64,
    k: [[f64; 3]; 3],
    dist: Vec<f64>,
    image_size: (i32, i32),
    n_images: usize,
    pushed_to_node: bool,
    hmirror: bool,
    vflip: bool,
}

#[tauri::command]
fn calibrate_intrinsic(
    state: State<'_, AppState>,
    key: String,
    cols: i32,
    rows: i32,
    square_mm: f64,
    num_frames: usize,
    resolution: String,
    hmirror: bool,
    vflip: bool,
) -> Result<CalibrationResultDto, String> {
    let (usb_port, ip) = channel_info(&state, &key)?;
    let ip = ip.ok_or_else(|| "node has no Wi-Fi IP for frame grab".to_string())?;
    let (resolution, _, _) = preview_geometry(&resolution)?;

    // Calibration frames and the NVS slot must use the same geometry.
    let _ = send_cmd_lockfree(&usb_port, &Some(ip.clone()), "mode off");
    send_cmd_lockfree(
        &usb_port,
        &Some(ip.clone()),
        &format!("cam on {resolution} gray"),
    )?;
    std::thread::sleep(Duration::from_millis(250));

    let cfg = mocap_io::calibration::CalibrationConfig {
        cols,
        rows,
        square_size_mm: square_mm,
    };
    let result = mocap_io::calibration::calibrate_from_host(&ip, num_frames, &cfg)
        .map_err(|e| e.to_string())?;

    // Push K/D to node NVS (review H5: propagate the result).
    let k_csv: String = result
        .k
        .iter()
        .flat_map(|row| row.iter())
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let d_padded: Vec<String> = (0..8)
        .map(|i| {
            result
                .dist
                .get(i)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "0".into())
        })
        .collect();
    let d_csv = d_padded.join(",");
    let cmd = format!(
        "intrinsic set {resolution} {k_csv} {d_csv} {} {} 0 {} {} {}",
        result.image_size.0,
        result.image_size.1,
        result.rms,
        u8::from(hmirror),
        u8::from(vflip),
    );
    let pushed = send_cmd_lockfree(&usb_port, &Some(ip), &cmd).is_ok();

    Ok(CalibrationResultDto {
        rms: result.rms,
        k: result.k,
        dist: result.dist,
        image_size: result.image_size,
        n_images: result.n_images,
        pushed_to_node: pushed,
        hmirror,
        vflip,
    })
}

// ---- Phase 3: tracking start/stop ----

#[tauri::command]
fn start_tracking(state: State<'_, AppState>) -> Result<String, String> {
    let nodes: Vec<(String, Option<String>, Option<String>)> = {
        let reg = state.registry.lock().unwrap();
        reg.snapshot()
            .iter()
            .filter(|n| n.ip.is_some() && n.node_id.is_some())
            .map(|n| (n.key.clone(), n.usb_port.clone(), n.ip.clone()))
            .collect()
    };
    let mut count = 0;
    let mut failures = Vec::new();
    for (key, usb, ip) in &nodes {
        let result = send_cmd_lockfree(usb, ip, "collector 192.168.137.1")
            .and_then(|_| send_cmd_lockfree(usb, ip, "mode live 0 --nomesh"));
        match result {
            Ok(_) => count += 1,
            Err(error) => failures.push(format!("{key}: {error}")),
        }
    }
    if failures.is_empty() {
        Ok(format!("tracking started on {count} nodes"))
    } else {
        Err(format!(
            "tracking started on {count}/{} nodes\n{}",
            nodes.len(),
            failures.join("\n")
        ))
    }
}

#[tauri::command]
fn stop_tracking(state: State<'_, AppState>) -> Result<String, String> {
    let nodes: Vec<(String, Option<String>, Option<String>)> = {
        let reg = state.registry.lock().unwrap();
        reg.snapshot()
            .iter()
            .filter(|n| n.node_id.is_some())
            .map(|n| (n.key.clone(), n.usb_port.clone(), n.ip.clone()))
            .collect()
    };
    let mut count = 0;
    let mut failures = Vec::new();
    for (key, usb, ip) in &nodes {
        match send_cmd_lockfree(usb, ip, "mode off") {
            Ok(_) => count += 1,
            Err(error) => failures.push(format!("{key}: {error}")),
        }
    }
    if failures.is_empty() {
        Ok(format!("tracking stopped on {count} nodes"))
    } else {
        Err(format!(
            "tracking stopped on {count}/{} nodes\n{}",
            nodes.len(),
            failures.join("\n")
        ))
    }
}

// ---- Phase 5: recording ----

#[tauri::command]
fn start_recording(path: String) -> Result<String, String> {
    mocap_io::recording::start(&path).map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_recording() -> Result<mocap_io::recording::RecordingStatus, String> {
    mocap_io::recording::stop().map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .on_page_load(|webview, _payload| {
            // WebView2 can retain a hidden show state across rapid rebuilds.
            // Page load runs after the native window exists, unlike `setup`,
            // where show/focus can block WebView initialization on Windows.
            let window = webview.window();
            let _ = window.show();
            let _ = window.set_focus();
        })
        .setup(|app| {
            if cfg!(debug_assertions) {
                if let Err(error) = app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                ) {
                    eprintln!("debug log plugin unavailable: {error}");
                }
            }

            let registry = Arc::new(Mutex::new(NodeRegistry::new()));
            let discovery = Arc::new(Mutex::new(()));
            app.manage(AppState {
                registry: registry.clone(),
                discovery: discovery.clone(),
                usb_cameras: Arc::new(Mutex::new(UsbCameraManager::new())),
            });

            // Background poll: discover OUTSIDE the lock (review C1), then swap.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let emit_nodes = || {
                    let _discovery = discovery.lock().unwrap();
                    let nodes = NodeRegistry::discover(WIFI_BASE); // I/O, no lock
                    let nodes = registry.lock().unwrap().update(nodes);
                    let dto: Vec<NodeDto> = nodes.iter().map(to_dto).collect();
                    let _ = handle.emit("nodes", NodesEvent { nodes: dto });
                };
                emit_nodes();
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    emit_nodes();
                }
            });

            // Phase 3: IRP1 centroid UDP listener (nodes in LIVE_TRACK mode send
            // IRP1 packets here; we parse + emit `centroids` events to webview).
            let centroid_handle = app.handle().clone();
            std::thread::spawn(move || {
                let socket = match std::net::UdpSocket::bind("0.0.0.0:7777") {
                    Ok(s) => s,
                    Err(e) => {
                        log::warn!("UDP :7777 bind failed: {e}");
                        return;
                    }
                };
                let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));
                log::info!("IRP1 centroid listener on :7777");
                let mut buf = [0u8; 1024];
                loop {
                    match socket.recv_from(&mut buf) {
                        Ok((n, addr)) => {
                            if let Some(pkt) = mocap_io::irp1::parse(&buf[..n]) {
                                // Phase 5: log to recording if active.
                                if mocap_io::recording::is_recording() {
                                    let rec_markers = pkt
                                        .markers
                                        .iter()
                                        .map(|m| mocap_io::recording::RecordedMarker {
                                            x: m.x(), y: m.y(), area: m.area,
                                            peak: m.peak, flags: m.flags,
                                        })
                                        .collect();
                                    mocap_io::recording::log_centroids(mocap_io::recording::CentroidRecord {
                                        host_time_ns: mocap_io::recording::CentroidRecord::now_ns(),
                                        camera_id: pkt.camera_id,
                                        source_ip: addr.ip().to_string(),
                                        sequence: pkt.sequence,
                                        boot_nonce: pkt.boot_nonce,
                                        capture_us: pkt.capture_us,
                                        width: 320,
                                        height: 240,
                                        frame_ready_us: pkt.frame_ready_us,
                                        detection_us: pkt.detection_us,
                                        preprocess_us: pkt.preprocess_us,
                                        flags: pkt.flags,
                                        clock_rev: pkt.clock_rev,
                                        clock_uncertainty_us: pkt.clock_uncertainty_us,
                                        markers: rec_markers,
                                    });
                                }
                                let markers: Vec<MarkerDto> = pkt
                                    .markers
                                    .iter()
                                    .map(|m| MarkerDto {
                                        x: m.x(),
                                        y: m.y(),
                                        area: m.area,
                                        peak: m.peak,
                                    })
                                    .collect();
                                let _ = centroid_handle.emit(
                                    "centroids",
                                    CentroidsEvent {
                                        camera_id: pkt.camera_id,
                                        sequence: pkt.sequence,
                                        capture_us: pkt.capture_us,
                                        width: 320,
                                        height: 240,
                                        frame_ready_us: pkt.frame_ready_us,
                                        detection_us: pkt.detection_us,
                                        preprocess_us: pkt.preprocess_us,
                                        markers,
                                    },
                                );
                            }
                        }
                        Err(ref e)
                            if e.kind() == std::io::ErrorKind::TimedOut
                                || e.kind() == std::io::ErrorKind::WouldBlock =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_nodes,
            refresh_nodes,
            send_command,
            cam_on,
            cam_off,
            identify_node,
            restart_node,
            set_node_id,
            calibrate_intrinsic,
            start_tracking,
            stop_tracking,
            start_recording,
            stop_recording,
            frame,
            stop_camera_previews,
            uart_flash_firmware,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
