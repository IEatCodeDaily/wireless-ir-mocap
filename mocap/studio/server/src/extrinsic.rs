//! Extrinsic calibration: one shared static checkerboard, per-camera solvePnP.
//!
//! Flow (mirrors the intrinsic pipeline's subprocess contract — OpenCV stays
//! out of the Rust process, see tools/calibrate_intrinsics.py):
//!  1. Caller (frontend) puts every node into `mode frame`, grabs one JPEG per
//!     node, and POSTs them here with the camera IDs.
//!  2. `solve` writes a manifest (frames + the saved intrinsics from the host
//!     `calibrations/` directory) and runs tools/solve_extrinsics.py.
//!  3. The helper returns per-camera R/t/reproj_error in the board frame,
//!     which becomes the shared world frame for tracking.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Deserialize)]
pub struct ExtrinsicFrame {
    pub camera_id: u8,
    /// Raw JPEG bytes, base64-encoded by the caller.
    pub jpeg_base64: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ExtrinsicRequest {
    pub cols: i32,
    pub rows: i32,
    pub square_size_mm: f64,
    pub frames: Vec<ExtrinsicFrame>,
}

impl ExtrinsicRequest {
    pub fn validate(&self) -> Result<(), String> {
        if !(3..=20).contains(&self.cols) || !(3..=16).contains(&self.rows) {
            return Err("checkerboard inner corners must be within 3..20 by 3..16".into());
        }
        if !self.square_size_mm.is_finite() || !(1.0..=500.0).contains(&self.square_size_mm) {
            return Err("checkerboard square size must be within 1..500 mm".into());
        }
        if self.frames.len() < 2 {
            return Err("need at least 2 camera frames to define a world frame".into());
        }
        if self.frames.len() > 16 {
            return Err("at most 16 cameras are supported".into());
        }
        let mut ids: Vec<u8> = self.frames.iter().map(|f| f.camera_id).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != self.frames.len() {
            return Err("duplicate camera_id in frames".into());
        }
        for frame in &self.frames {
            if frame.jpeg_base64.len() > 12 * 1024 * 1024 {
                return Err(format!("camera {} frame is too large", frame.camera_id));
            }
            if frame.jpeg_base64.is_empty() {
                return Err(format!("camera {} frame is empty", frame.camera_id));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtrinsicEntry {
    pub camera_id: u8,
    // The solver emits "R" (rotation matrix, conventional capital) while Rust
    // fields are snake_case. Without this rename the endpoint fails to decode
    // its own solver's output with `missing field 'r'` - which is why the HTTP
    // path never worked even though the CLI solver was correct.
    #[serde(rename = "R")]
    pub r: Vec<Vec<f64>>,
    pub t: Vec<f64>,
    pub reproj_error: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtrinsicSolution {
    pub world: String,
    pub n_images: usize,
    pub extrinsics: Vec<ExtrinsicEntry>,
}

/// Saved per-node intrinsics, in the shape persist_host_solution writes:
/// { "node_id": N, "resolution": "vga", "solution": { "k": [[..]], "dist": [..] } }.
fn load_saved_intrinsics() -> Result<serde_json::Value, String> {
    let studio = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| "Studio directory is unavailable".to_string())?
        .to_path_buf();
    load_saved_intrinsics_for_tracking(&studio)
}

/// Same, for an explicit studio root (used by the live 3D tracker).
pub fn load_saved_intrinsics_for_tracking(
    studio: &Path,
) -> Result<serde_json::Value, String> {
    load_intrinsics(studio, None)
}

pub fn load_saved_intrinsics_at_resolution(studio: &Path, resolution: &str) -> Result<serde_json::Value, String> {
    load_intrinsics(studio, Some(resolution))
}

fn load_intrinsics(studio: &Path, resolution: Option<&str>) -> Result<serde_json::Value, String> {
    let directory = studio.join("calibrations");
    let mut per_node: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    // A missing directory means "no intrinsics calibrated yet", not a failure
    // to read the disk. Treating it as an IO error surfaced as an opaque
    // "cannot find the path specified" on a clean install; let the empty-result
    // check below produce the message that actually tells the user what to do.
    if !directory.exists() {
        return Err(
            "no intrinsic calibrations found; calibrate camera intrinsics before solving \
             extrinsics"
                .to_string(),
        );
    }
    let entries = fs::read_dir(&directory)
        .map_err(|error| format!("read host calibrations directory: {error}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.starts_with("node-") || !name.ends_with(".json") {
            continue;
        }
        let bytes = fs::read(&path)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        let record: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("parse {}: {error}", path.display()))?;
        if resolution.is_some_and(|res| record.get("resolution").and_then(|v| v.as_str()) != Some(res)) {
            continue;
        }
        let node_id = match record.get("node_id").and_then(|v| v.as_u64()) {
            Some(id) if id <= 15 => id,
            _ => continue,
        };
        let solution = record.get("solution").cloned().unwrap_or(serde_json::Value::Null);
        if per_node.insert(node_id.to_string(), solution).is_some() {
            return Err(format!("ambiguous intrinsics for node {node_id}; select one matching resolution"));
        }
    }
    if per_node.is_empty() {
        return Err(
            "no saved intrinsics found in studio/calibrations; calibrate intrinsics first"
                .into(),
        );
    }
    Ok(serde_json::Value::Object(per_node))
}

fn decode_jpeg(frame: &ExtrinsicFrame, directory: &Path, index: usize) -> Result<PathBuf, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(frame.jpeg_base64.as_bytes())
        .map_err(|error| format!("camera {}: base64 decode failed: {error}", frame.camera_id))?;
    if bytes.len() < 4 || &bytes[..2] != b"\xff\xd8" {
        return Err(format!("camera {}: payload is not a JPEG", frame.camera_id));
    }
    let path = directory.join(format!("cam{}.jpg", frame.camera_id));
    fs::write(&path, &bytes).map_err(|error| format!("write {}: {error}", path.display()))?;
    let _ = index;
    Ok(path)
}

pub fn solve(request: &ExtrinsicRequest) -> Result<ExtrinsicSolution, String> {
    request.validate()?;
    let intrinsics = load_saved_intrinsics()?;

    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("extrinsic-frames");
    fs::create_dir_all(&work).map_err(|error| format!("create work directory: {error}"))?;
    let mut images = Vec::new();
    for (index, frame) in request.frames.iter().enumerate() {
        let path = decode_jpeg(frame, &work, index)?;
        images.push(serde_json::json!({
            "camera_id": frame.camera_id,
            "path": path.to_string_lossy(),
        }));
    }

    let manifest_path = work.join("manifest.json");
    let manifest = serde_json::json!({
        "cols": request.cols,
        "rows": request.rows,
        "square_size_mm": request.square_size_mm,
        "intrinsics": intrinsics,
        "images": images,
    });
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write extrinsic manifest: {error}"))?;

    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tools")
        .join("solve_extrinsics.py");
    if !script.is_file() {
        return Err(format!("extrinsic solver is missing: {}", script.display()));
    }

    // Default interpreter: on Windows a bare `python` usually resolves to the
    // Microsoft Store alias, which prints an install advert instead of running
    // the script - the failure surfaces as an opaque 400 from this endpoint.
    // The `py` launcher is the reliable entry point there; keep `python3`
    // elsewhere. MOCAP_PYTHON overrides both.
    let default_python = if cfg!(windows) { "py" } else { "python3" };
    let python = std::env::var("MOCAP_PYTHON").unwrap_or_else(|_| default_python.into());
    let mut command = Command::new(&python);
    command.arg(&script).arg("--manifest").arg(&manifest_path);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("start extrinsic solver `{python}`: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("poll extrinsic solver: {error}"))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("extrinsic solver exceeded its 60-second limit".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| "extrinsic solver stdout unavailable".to_string())?
        .take(1024 * 1024)
        .read_to_end(&mut stdout)
        .map_err(|error| format!("read extrinsic solver output: {error}"))?;
    child
        .stderr
        .take()
        .ok_or_else(|| "extrinsic solver stderr unavailable".to_string())?
        .take(64 * 1024)
        .read_to_end(&mut stderr)
        .map_err(|error| format!("read extrinsic solver error: {error}"))?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("extrinsic solver exited with {status}")
        } else {
            stderr
        });
    }

    let solution: ExtrinsicSolution = serde_json::from_slice(&stdout)
        .map_err(|error| format!("decode extrinsic solver result: {error}"))?;

    // Keep the accepted frames + result for offline inspection; harmless size.
    let _ = fs::write(
        work.join("last-solution.json"),
        serde_json::to_vec_pretty(&solution).map_err(|error| error.to_string())?,
    );
    Ok(solution)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(frames: Vec<(u8, &str)>) -> ExtrinsicRequest {
        ExtrinsicRequest {
            cols: 9,
            rows: 7,
            square_size_mm: 30.0,
            frames: frames
                .into_iter()
                .map(|(camera_id, data)| ExtrinsicFrame {
                    camera_id,
                    jpeg_base64: data.into(),
                })
                .collect(),
        }
    }

    #[test]
    fn validates_geometry_and_frames() {
        assert!(request(vec![(0, "x"), (1, "y")]).validate().is_ok());
        assert!(request(vec![(0, "x")]).validate().is_err()); // <2 cameras
        assert!(request(vec![(0, "x"), (0, "y")]).validate().is_err()); // dup id
        let mut bad = request(vec![(0, "x"), (1, "y")]);
        bad.cols = 2;
        assert!(bad.validate().is_err());
        let mut big = request(vec![(0, "x"), (1, "y")]);
        big.frames[0].jpeg_base64 = "a".repeat(13 * 1024 * 1024);
        assert!(big.validate().is_err());
    }
    #[test]
    fn tracking_intrinsics_match_resolution_and_reject_ambiguity() {
        let suffix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("mocap-calibration-test-{}-{suffix}", std::process::id()));
        let directory = root.join("calibrations"); fs::create_dir_all(&directory).unwrap();
        let qvga = directory.join("node-1-qvga.json");
        let vga = directory.join("node-1-vga.json");
        let duplicate = directory.join("node-1-copy.json");
        let record = |resolution: &str, focal: f64| serde_json::json!({"node_id":1, "resolution":resolution,
            "solution":{"k":[[focal,0,160],[0,focal,120],[0,0,1]]}}).to_string();
        fs::write(&qvga, record("qvga", 500.0)).unwrap();
        fs::write(&vga, record("vga", 1000.0)).unwrap();
        let selected = load_saved_intrinsics_at_resolution(&root, "qvga").unwrap();
        assert_eq!(selected["1"]["k"][0][0], 500.0);
        assert!(load_saved_intrinsics_at_resolution(&root, "hd").is_err());
        assert!(load_saved_intrinsics_for_tracking(&root).is_err());
        fs::write(&duplicate, record("qvga", 600.0)).unwrap();
        assert!(load_saved_intrinsics_at_resolution(&root, "qvga").is_err());
        for file in [qvga,vga,duplicate] { fs::remove_file(file).unwrap(); }
        fs::remove_dir(directory).unwrap(); fs::remove_dir(root).unwrap();
    }

}
