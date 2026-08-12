// Mocap Studio Tauri app. Rust backend (mocap-io NodeRegistry) in managed
// state; background thread polls + emits `nodes` events. Commands do I/O
// OUTSIDE the registry lock (review C1 fix).

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{Emitter, Manager, State};

use mocap_io::{Connection, NodeRegistry, NodeState};

const WIFI_BASE: &str = "192.168.137";

struct AppState {
    registry: Arc<Mutex<NodeRegistry>>,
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
        "vga" | "sxga" => Ok(()),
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

// ---- Lock-free I/O helpers (review C1: never do I/O under the lock) ----

/// Snapshot a node's channel info under the lock, then release. The caller
/// does serial/TCP I/O lock-free.
fn channel_info(state: &State<'_, AppState>, key: &str) -> Result<(Option<String>, Option<String>), String> {
    state
        .registry
        .lock()
        .unwrap()
        .channel_info(key)
        .ok_or_else(|| format!("node not found: {key}"))
}

/// Send a command via USB-CDC (preferred) with Wi-Fi fallback. Lock-free.
fn send_cmd_lockfree(usb_port: &Option<String>, ip: &Option<String>, cmd: &str) -> Result<String, String> {
    if let Some(port) = usb_port {
        if let Ok(mut s) = mocap_io::SerialSession::open(port) {
            match s.command(cmd) {
                Ok(out) => return Ok(out),
                Err(_) => {} // fall through to Wi-Fi (review H4)
            }
        }
    }
    if let Some(ip) = ip {
        return mocap_io::NetworkSession::new(ip).command(cmd).map_err(|e| e.to_string());
    }
    Err("no available channel".into())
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
    let (usb_port, ip) = channel_info(&state, &key)?;
    send_cmd_lockfree(&usb_port, &ip, &cmd)
}

#[tauri::command]
fn cam_on(state: State<'_, AppState>, key: String, res: String) -> Result<String, String> {
    validate_res(&res)?;
    send_command(state, key, format!("cam on {res}"))
}

#[tauri::command]
fn cam_off(state: State<'_, AppState>, key: String) -> Result<String, String> {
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

#[tauri::command]
fn set_node_id(state: State<'_, AppState>, key: String, id: u8) -> Result<String, String> {
    send_command(state, key, format!("node_id {id}"))
}

#[tauri::command]
fn frame(state: State<'_, AppState>, key: String) -> Result<tauri::ipc::Response, String> {
    let (_usb, ip) = channel_info(&state, &key)?;
    let ip = ip.ok_or_else(|| "node has no Wi-Fi IP".to_string())?;
    let jpeg = mocap_io::tcp_stream::grab_one_frame(&ip)
        .map_err(|e| e.to_string())?
        .jpeg;
    Ok(tauri::ipc::Response::new(jpeg))
}

#[derive(Serialize, Clone)]
struct CalibrationResultDto {
    rms: f64,
    k: [[f64; 3]; 3],
    dist: Vec<f64>,
    image_size: (i32, i32),
    n_images: usize,
    pushed_to_node: bool,
}

#[tauri::command]
fn calibrate_intrinsic(
    state: State<'_, AppState>,
    key: String,
    cols: i32,
    rows: i32,
    square_mm: f64,
    num_frames: usize,
) -> Result<CalibrationResultDto, String> {
    let (usb_port, ip) = channel_info(&state, &key)?;
    let ip = ip.ok_or_else(|| "node has no Wi-Fi IP for frame grab".to_string())?;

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
        "intrinsic set vga {k_csv} {d_csv} {} {} 0 {}",
        result.image_size.0, result.image_size.1, result.rms
    );
    let pushed = send_cmd_lockfree(&usb_port, &Some(ip), &cmd).is_ok();

    Ok(CalibrationResultDto {
        rms: result.rms,
        k: result.k,
        dist: result.dist,
        image_size: result.image_size,
        n_images: result.n_images,
        pushed_to_node: pushed,
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            let registry = Arc::new(Mutex::new(NodeRegistry::new()));
            app.manage(AppState {
                registry: registry.clone(),
            });

            // Background poll: discover OUTSIDE the lock (review C1), then swap.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let emit_nodes = || {
                    let nodes = NodeRegistry::discover(WIFI_BASE); // I/O, no lock
                    let dto: Vec<NodeDto> = nodes.iter().map(to_dto).collect();
                    let _ = handle.emit("nodes", NodesEvent { nodes: dto });
                    registry.lock().unwrap().update(nodes); // quick swap
                };
                emit_nodes();
                loop {
                    std::thread::sleep(Duration::from_secs(5));
                    emit_nodes();
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_nodes,
            send_command,
            cam_on,
            cam_off,
            identify_node,
            restart_node,
            set_node_id,
            calibrate_intrinsic,
            frame,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
