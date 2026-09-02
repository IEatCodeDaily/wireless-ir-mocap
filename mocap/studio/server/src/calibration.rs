use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_SESSION_FRAMES: usize = 200;
static SESSION_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Deserialize)]
pub struct StartCalibration {
    pub cols: i32,
    pub rows: i32,
    pub square_size_mm: f64,
    pub resolution: String,
    pub target_frames: usize,
    pub hmirror: bool,
    pub vflip: bool,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default = "default_auto")]
    pub exposure_lines: i32,
    #[serde(default = "default_auto")]
    pub gain: i32,
}

fn default_jpeg_quality() -> u8 {
    12
}

fn default_auto() -> i32 {
    -1
}

impl StartCalibration {
    pub fn validate(&mut self) -> Result<(), String> {
        self.resolution.make_ascii_lowercase();
        if !(3..=20).contains(&self.cols) || !(3..=16).contains(&self.rows) {
            return Err("checkerboard inner corners must be within 3..20 by 3..16".into());
        }
        if !self.square_size_mm.is_finite() || !(1.0..=500.0).contains(&self.square_size_mm) {
            return Err("checkerboard square size must be within 1..500 mm".into());
        }
        if !(8..=50).contains(&self.target_frames) {
            return Err("record 8..50 diverse checkerboard views".into());
        }
        if self.jpeg_quality > 30 {
            return Err("calibration JPEG quality must be within 0..30".into());
        }
        if self.exposure_lines != -1 && !(1..=1200).contains(&self.exposure_lines) {
            return Err("manual exposure must be 1..1200 lines or -1 for auto".into());
        }
        if self.gain != -1 && !(0..=64).contains(&self.gain) {
            return Err("manual gain must be 0..64 or -1 for auto".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct StartCalibrationResult {
    pub calibration_id: u64,
    pub preview_session: u64,
    pub target_frames: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecordResult {
    pub calibration_id: u64,
    pub recorded: usize,
    pub target_frames: usize,
    pub duplicate: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalibrationQuality {
    pub recorded: usize,
    pub detected: usize,
    pub diverse: usize,
    pub coverage_bins: usize,
    pub scale_ratio: f64,
    pub angle_span_deg: f64,
    pub outliers_rejected: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalibrationSolution {
    pub rms: f64,
    pub k: [[f64; 3]; 3],
    pub dist: Vec<f64>,
    pub image_size: [usize; 2],
    pub n_images: usize,
    pub per_image_errors: Vec<f64>,
    pub accepted_indices: Vec<usize>,
    pub rejected_indices: Vec<usize>,
    pub quality: CalibrationQuality,
    pub fov_x_deg: f64,
    pub fov_y_deg: f64,
    #[serde(default)]
    pub pushed_to_node: bool,
    #[serde(default)]
    pub verified_on_node: bool,
}

pub struct CalibrationSession {
    pub key: String,
    pub node_id: u8,
    pub sensor_pid: u16,
    pub preview_session: u64,
    pub config: StartCalibration,
    pub width: usize,
    pub height: usize,
    pub directory: PathBuf,
    pub frames: Vec<PathBuf>,
    hashes: Vec<u64>,
    bytes_stored: usize,
    generation: u64,
    solving: bool,
    pub solution: Option<CalibrationSolution>,
}

impl Drop for CalibrationSession {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[derive(Default)]
pub struct CalibrationManager {
    next_id: u64,
    sessions: HashMap<u64, CalibrationSession>,
}

impl CalibrationManager {
    pub fn start(
        &mut self,
        key: String,
        node_id: u8,
        sensor_pid: u16,
        preview_session: u64,
        config: StartCalibration,
        width: usize,
        height: usize,
    ) -> Result<StartCalibrationResult, String> {
        self.sessions.retain(|_, existing| existing.key != key);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir()
            .join("ftmcs-intrinsic")
            .join(format!("{}-{id}-{nonce}", std::process::id()));
        fs::create_dir_all(&directory)
            .map_err(|error| format!("create calibration recording directory: {error}"))?;
        let target_frames = config.target_frames;
        self.sessions.insert(
            id,
            CalibrationSession {
                key,
                node_id,
                sensor_pid,
                preview_session,
                config,
                width,
                height,
                directory,
                frames: Vec::new(),
                hashes: Vec::new(),
                bytes_stored: 0,
                generation: 0,
                solving: false,
                solution: None,
            },
        );
        Ok(StartCalibrationResult {
            calibration_id: id,
            preview_session,
            target_frames,
        })
    }

    pub fn session(&self, id: u64, key: &str) -> Result<&CalibrationSession, String> {
        let session = self
            .sessions
            .get(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        Ok(session)
    }

    pub fn cancel(&mut self, id: u64, key: &str) -> Result<(u8, u64), String> {
        let session = self.session(id, key)?;
        let identity = (session.node_id, session.preview_session);
        self.sessions.remove(&id);
        Ok(identity)
    }

    pub fn record_jpeg(&mut self, id: u64, key: &str, jpeg: &[u8]) -> Result<RecordResult, String> {
        if jpeg.len() < 4 || !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
            return Err("camera returned an incomplete JPEG".into());
        }
        self.record_bytes(id, key, jpeg, "jpg", None)
    }

    pub fn record_gray(&mut self, id: u64, key: &str, gray: &[u8]) -> Result<RecordResult, String> {
        let session = self.session(id, key)?;
        if gray.len() != session.width * session.height {
            return Err(format!(
                "gray frame has {} bytes, expected {}x{}",
                gray.len(),
                session.width,
                session.height
            ));
        }
        let header = format!("P5\n{} {}\n255\n", session.width, session.height);
        self.record_bytes(id, key, gray, "pgm", Some(header.as_bytes()))
    }

    fn record_bytes(
        &mut self,
        id: u64,
        key: &str,
        pixels: &[u8],
        extension: &str,
        prefix: Option<&[u8]>,
    ) -> Result<RecordResult, String> {
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        if session.solving {
            return Err("calibration solve is in progress".into());
        }
        if pixels.len() > MAX_FRAME_BYTES
            || session.bytes_stored.saturating_add(pixels.len()) > MAX_SESSION_BYTES
        {
            return Err("calibration recording storage limit reached".into());
        }
        let hash = fnv1a64(pixels);
        let duplicate = session.hashes.contains(&hash);
        if !duplicate {
            if session.frames.len() >= MAX_SESSION_FRAMES {
                return Err("recording limit reached; solve or restart calibration".into());
            }
            let path = session
                .directory
                .join(format!("frame_{:04}.{extension}", session.frames.len() + 1));
            let mut file = Vec::with_capacity(prefix.map_or(0, |value| value.len()) + pixels.len());
            if let Some(prefix) = prefix {
                file.extend_from_slice(prefix);
            }
            file.extend_from_slice(pixels);
            fs::write(&path, file).map_err(|error| format!("record calibration frame: {error}"))?;
            session.frames.push(path);
            session.hashes.push(hash);
            session.bytes_stored += pixels.len();
            session.generation = session.generation.wrapping_add(1);
            session.solution = None;
        }
        Ok(RecordResult {
            calibration_id: id,
            recorded: session.frames.len(),
            target_frames: session.config.target_frames,
            duplicate,
        })
    }

    pub fn prepare_solve(&mut self, id: u64, key: &str) -> Result<(PathBuf, PathBuf, u64), String> {
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        if session.solving {
            return Err("calibration solve is already in progress".into());
        }
        if session.frames.len() < session.config.target_frames {
            return Err(format!(
                "recorded {} views; record at least {} before solving",
                session.frames.len(),
                session.config.target_frames
            ));
        }
        let manifest_path = session.directory.join("manifest.json");
        let manifest = serde_json::json!({
            "images": session.frames,
            "cols": session.config.cols,
            "rows": session.config.rows,
            "square_size_mm": session.config.square_size_mm,
            "min_views": session.config.target_frames,
        });
        fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?,
        )
        .map_err(|error| format!("write calibration manifest: {error}"))?;
        session.solving = true;
        Ok((manifest_path, solver_path()?, session.generation))
    }

    pub fn set_solution(
        &mut self,
        id: u64,
        key: &str,
        generation: u64,
        solution: CalibrationSolution,
    ) -> Result<(), String> {
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        if session.generation != generation || !session.solving {
            return Err("recording changed while calibration was solving".into());
        }
        if solution.image_size != [session.width, session.height] {
            return Err(format!(
                "solver returned {}x{} for a {}x{} recording",
                solution.image_size[0], solution.image_size[1], session.width, session.height
            ));
        }
        session.solution = Some(solution);
        session.solving = false;
        Ok(())
    }

    pub fn solve_failed(&mut self, id: u64, key: &str, generation: u64) {
        if let Some(session) = self.sessions.get_mut(&id) {
            if session.key == key && session.generation == generation {
                session.solving = false;
            }
        }
    }

    pub fn mark_saved(&mut self, id: u64, key: &str) -> Result<CalibrationSolution, String> {
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        let solution = session
            .solution
            .as_mut()
            .ok_or_else(|| "solve calibration before saving".to_string())?;
        solution.pushed_to_node = true;
        solution.verified_on_node = true;
        Ok(solution.clone())
    }
}

pub fn run_solver(manifest: &Path, script: &Path) -> Result<CalibrationSolution, String> {
    let python = std::env::var("MOCAP_PYTHON").unwrap_or_else(|_| "python".into());
    let mut command = Command::new(&python);
    command.arg(script).arg("--manifest").arg(manifest);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("start Python calibration solver `{python}`: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("poll calibration solver: {error}"))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("calibration solver exceeded its 120-second limit".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| "calibration solver stdout unavailable".to_string())?
        .take(1024 * 1024)
        .read_to_end(&mut stdout)
        .map_err(|error| format!("read calibration solver output: {error}"))?;
    child
        .stderr
        .take()
        .ok_or_else(|| "calibration solver stderr unavailable".to_string())?
        .take(64 * 1024)
        .read_to_end(&mut stderr)
        .map_err(|error| format!("read calibration solver error: {error}"))?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("calibration solver exited with {status}")
        } else {
            stderr
        });
    }
    serde_json::from_slice(&stdout)
        .map_err(|error| format!("decode calibration solver result: {error}"))
}

pub fn persist_host_solution(
    node_id: u8,
    sensor_pid: u16,
    resolution: &str,
    hmirror: bool,
    vflip: bool,
    node_crc: &str,
    solution: &CalibrationSolution,
) -> Result<PathBuf, String> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| "Studio directory is unavailable".to_string())?
        .join("calibrations");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("create host calibration directory: {error}"))?;
    let path = directory.join(format!(
        "node-{node_id}-sensor-{sensor_pid:04x}-{resolution}.json"
    ));
    let temporary = path.with_extension("json.tmp");
    let record = serde_json::json!({
        "schema": 1,
        "node_id": node_id,
        "sensor_pid": sensor_pid,
        "resolution": resolution,
        "profile": if resolution == "qvga" { "tracking-qvga-v1" } else { "stock-v1" },
        "hmirror": hmirror,
        "vflip": vflip,
        "node_crc": node_crc,
        "solution": solution,
    });
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write host calibration: {error}"))?;
    if path.exists() {
        fs::remove_file(&path).map_err(|error| format!("replace host calibration: {error}"))?;
    }
    fs::rename(&temporary, &path).map_err(|error| format!("commit host calibration: {error}"))?;
    Ok(path)
}

fn solver_path() -> Result<PathBuf, String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tools")
        .join("calibrate_intrinsics.py");
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("calibration solver is missing: {}", path.display()))
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_checkerboard_configuration() {
        let mut config = StartCalibration {
            cols: 2,
            rows: 6,
            square_size_mm: 27.0,
            resolution: "VGA".into(),
            target_frames: 12,
            hmirror: true,
            vflip: true,
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
        };
        assert!(config.validate().is_err());
        config.cols = 8;
        assert!(config.validate().is_ok());
        assert_eq!(config.resolution, "vga");
    }

    #[test]
    fn exact_duplicate_recording_is_not_added_twice() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 8,
            rows: 6,
            square_size_mm: 27.0,
            resolution: "vga".into(),
            target_frames: 8,
            hmirror: true,
            vflip: true,
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
        };
        let started = manager
            .start("node-0".into(), 0, 0x5640, 3, config, 640, 480)
            .unwrap();
        let jpeg = [0xff, 0xd8, 1, 2, 3, 0xff, 0xd9];
        assert!(
            !manager
                .record_jpeg(started.calibration_id, "node-0", &jpeg)
                .unwrap()
                .duplicate
        );
        assert!(
            manager
                .record_jpeg(started.calibration_id, "node-0", &jpeg)
                .unwrap()
                .duplicate
        );
    }

    #[test]
    fn minimum_view_target_is_not_the_recording_cap() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 8,
            rows: 6,
            square_size_mm: 30.0,
            resolution: "vga".into(),
            target_frames: 8,
            hmirror: true,
            vflip: true,
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
        };
        let started = manager
            .start("node-0".into(), 0, 0x5640, 3, config, 640, 480)
            .unwrap();
        for index in 0_u8..33 {
            let jpeg = [0xff, 0xd8, index, index.wrapping_mul(3), 0xff, 0xd9];
            manager
                .record_jpeg(started.calibration_id, "node-0", &jpeg)
                .unwrap();
        }
        assert_eq!(
            manager
                .session(started.calibration_id, "node-0")
                .unwrap()
                .frames
                .len(),
            33
        );
    }

    #[test]
    fn gray_recording_is_written_as_a_decodable_pgm() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 8,
            rows: 6,
            square_size_mm: 27.0,
            resolution: "qvga".into(),
            target_frames: 8,
            hmirror: true,
            vflip: true,
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
        };
        let started = manager
            .start("node-0".into(), 0, 0x5640, 4, config, 320, 240)
            .unwrap();
        let gray = vec![127; 320 * 240];
        manager
            .record_gray(started.calibration_id, "node-0", &gray)
            .unwrap();
        let path = &manager
            .session(started.calibration_id, "node-0")
            .unwrap()
            .frames[0];
        let image = fs::read(path).unwrap();
        assert!(image.starts_with(b"P5\n320 240\n255\n"));
        assert_eq!(image.len(), b"P5\n320 240\n255\n".len() + gray.len());
    }

    #[test]
    fn cancelling_a_session_releases_its_identity() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 8,
            rows: 6,
            square_size_mm: 27.0,
            resolution: "vga".into(),
            target_frames: 8,
            hmirror: true,
            vflip: true,
            jpeg_quality: 12,
            exposure_lines: -1,
            gain: -1,
        };
        let started = manager
            .start("node-2".into(), 2, 0x5640, 9, config, 640, 480)
            .unwrap();
        assert_eq!(
            manager.cancel(started.calibration_id, "node-2").unwrap(),
            (2, 9)
        );
        assert!(manager.session(started.calibration_id, "node-2").is_err());
    }
}
