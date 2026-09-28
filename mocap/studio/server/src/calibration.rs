use calib_targets_chessboard::{
    default_chess_config, detect_corners, ChessboardDetection, ChessboardDetector,
    ChessboardParams, GrayImageView,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use vision_calibration::planar_intrinsics::{run_calibration, PlanarIntrinsicsProblem};
use vision_calibration::prelude::{
    CalibrationSession as VisionCalibrationSession, CorrespondenceView, PlanarDataset, Pt2, Pt3,
    View,
};

const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_SESSION_FRAMES: usize = 200;
static SESSION_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Deserialize)]
struct SolverManifest {
    images: Vec<PathBuf>,
    cols: i32,
    rows: i32,
    square_size_mm: f64,
    min_views: usize,
    #[serde(default)]
    corners: Vec<Vec<[f64; 2]>>,
    #[serde(default)]
    selected_indices: Vec<usize>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StartCalibration {
    pub cols: i32,
    pub rows: i32,
    pub square_size_mm: f64,
    pub resolution: String,
    #[serde(default = "default_transport")]
    pub transport: String,
    #[serde(default)]
    pub capture_fps: u32,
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

fn default_transport() -> String {
    "udp".into()
}

impl StartCalibration {
    pub fn validate(&mut self) -> Result<(), String> {
        self.resolution.make_ascii_lowercase();
        self.transport.make_ascii_lowercase();
        if !matches!(self.transport.as_str(), "udp" | "usb") {
            return Err("calibration transport must be udp or usb".into());
        }
        if self.capture_fps > 120 {
            return Err("calibration capture rate must be at most 120 FPS".into());
        }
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
    pub reject_reason: Option<String>,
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
    corners: Vec<Vec<Pt2>>,
    pub attempts: usize,
    pub board_seen: usize,
    pub auto_enabled: bool,
    auto_generation: u64,
    pub last_reject_reason: Option<String>,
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

#[derive(Clone, Debug, Serialize)]
pub struct CalibrationSessionStatus {
    pub calibration_id: u64,
    pub key: String,
    pub node_id: u8,
    pub preview_session: u64,
    pub recorded: usize,
    pub target_frames: usize,
    pub phase: &'static str,
    pub attempts: usize,
    pub board_seen_rate: f64,
    pub coverage: Vec<bool>,
    pub auto_enabled: bool,
    pub last_reject_reason: Option<String>,
}

pub struct CaptureSnapshot {
    width: usize,
    height: usize,
    pub cols: i32,
    pub rows: i32,
    generation: u64,
    directory: PathBuf,
}

pub struct PreparedCapture {
    snapshot: CaptureSnapshot,
    detection: Result<Vec<Pt2>, String>,
    path: Option<PathBuf>,
    hash: u64,
    bytes: usize,
}
impl Drop for PreparedCapture {
    fn drop(&mut self) {
        if let Some(path) = &self.path { let _ = fs::remove_file(path); }
    }
}
impl CaptureSnapshot {
    // Decoding, detection and disk I/O run without the manager lock.
    pub fn analyze(self, pixels: &[u8], jpeg: bool) -> Result<PreparedCapture, String> {
        if pixels.len() > MAX_FRAME_BYTES { return Err("calibration frame too large".into()); }
        let gray = if jpeg {
            if !pixels.starts_with(&[0xff, 0xd8]) || !pixels.ends_with(&[0xff, 0xd9]) { return Err("camera returned an incomplete JPEG".into()); }
            image::load_from_memory_with_format(pixels, image::ImageFormat::Jpeg)
                .map_err(|e| format!("decode calibration JPEG: {e}"))?.to_luma8()
        } else {
            image::GrayImage::from_raw(self.width as u32, self.height as u32, pixels.to_vec())
                .ok_or_else(|| "gray frame size does not match calibration session".to_string())?
        };
        if gray.width() as usize != self.width || gray.height() as usize != self.height { return Err("calibration frame dimensions changed".into()); }
        let detection = detect_exact_board(&gray, self.cols, self.rows);
        let mut capture = PreparedCapture { snapshot: self, detection, path: None, hash: fnv1a64(pixels), bytes: pixels.len() };
        if capture.detection.is_ok() {
            let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
            let extension = if jpeg { "jpg" } else { "pgm" };
            let path = capture.snapshot.directory.join(format!("capture_{nonce}.{extension}"));
            capture.path = Some(path.clone());
            let mut bytes = if jpeg { Vec::new() } else { format!("P5\n{} {}\n255\n", capture.snapshot.width, capture.snapshot.height).into_bytes() };
            bytes.extend_from_slice(pixels);
            fs::write(path, bytes).map_err(|error| format!("record calibration frame: {error}"))?;
        }
        Ok(capture)
    }
}

#[derive(Default)]
pub struct CalibrationManager {
    next_id: u64,
    sessions: HashMap<u64, CalibrationSession>,
}

impl CalibrationManager {
    pub fn statuses(&self) -> Vec<CalibrationSessionStatus> {
        self.sessions.iter().map(|(&calibration_id, session)| CalibrationSessionStatus {
            calibration_id,
            key: session.key.clone(),
            node_id: session.node_id,
            preview_session: session.preview_session,
            recorded: session.frames.len(),
            target_frames: session.config.target_frames,
            phase: if session.solving { "solving" } else if session.solution.is_some() { "solved" } else { "capturing" },
            attempts: session.attempts,
            board_seen_rate: if session.attempts == 0 { 0.0 } else { session.board_seen as f64 / session.attempts as f64 },
            coverage: coverage_grid(&session.corners, session.width, session.height).to_vec(),
            auto_enabled: session.auto_enabled,
            last_reject_reason: session.last_reject_reason.clone(),
        }).collect()
    }

    pub fn cancel_all(&mut self) -> Vec<(u8, u64)> {
        let identities = self.sessions.values().map(|session| (session.node_id, session.preview_session)).collect();
        self.sessions.clear();
        identities
    }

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
        self.sessions.retain(|_, existing| existing.key != key && existing.node_id != node_id);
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
                corners: Vec::new(),
                attempts: 0,
                board_seen: 0,
                auto_enabled: false,
                auto_generation: 0,
                last_reject_reason: None,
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

    pub fn set_auto(&mut self, id: u64, key: &str, enabled: bool) -> Result<(u64, u64, bool), String> {
        let session = self.sessions.get_mut(&id).ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key { return Err("calibration session belongs to another node".into()); }
        if enabled && (session.solving || session.solution.is_some() || session.frames.len() >= MAX_SESSION_FRAMES || session.bytes_stored >= MAX_SESSION_BYTES) {
            return Err("calibration is not capturing or has reached its limit".into());
        }
        let spawn = enabled && !session.auto_enabled;
        session.auto_enabled = enabled;
        if spawn || !enabled { session.auto_generation = session.auto_generation.wrapping_add(1); }
        Ok((session.preview_session, session.auto_generation, spawn))
    }

    /* Surfaced in the status like a reject reason, so a failing camera is
     * visible on the page rather than only in the server log. */
    pub fn note_capture_error(&mut self, id: u64, key: &str, error: &str) {
        if let Some(session) = self.sessions.get_mut(&id).filter(|s| s.key == key) {
            session.last_reject_reason = Some(format!("capture failed: {error}"));
        }
    }

    pub fn auto_ready(&self, id: u64, key: &str, epoch: u64, generation: u64) -> bool {
        self.session(id, key).is_ok_and(|s| s.auto_enabled && !s.solving && s.solution.is_none()
            && s.preview_session == epoch && s.auto_generation == generation && s.frames.len() < MAX_SESSION_FRAMES && s.bytes_stored < MAX_SESSION_BYTES)
    }

    pub fn capture_snapshot(&self, id: u64, key: &str) -> Result<CaptureSnapshot, String> {
        let s = self.session(id, key)?;
        if s.solving || s.solution.is_some() { return Err("calibration is not capturing".into()); }
        Ok(CaptureSnapshot { width: s.width, height: s.height, cols: s.config.cols,
            rows: s.config.rows, generation: s.generation, directory: s.directory.clone() })
    }

    pub fn commit_capture(&mut self, id: u64, key: &str, mut capture: PreparedCapture) -> Result<RecordResult, String> {
        let s = self.session(id, key)?;
        if s.solving || s.solution.is_some() || s.generation != capture.snapshot.generation
            || s.directory != capture.snapshot.directory {
            return Err("calibration changed during image analysis".into());
        }
        let s = self.sessions.get_mut(&id).unwrap();
        if s.frames.len() >= MAX_SESSION_FRAMES || s.bytes_stored.saturating_add(capture.bytes) > MAX_SESSION_BYTES {
            s.auto_enabled = false;
            return Err("calibration recording limit reached".into());
        }
        s.attempts += 1;
        if capture.detection.is_ok() { s.board_seen += 1; }
        s.last_reject_reason = match &capture.detection {
            Err(error) => Some(format!("board not fully detected: {error} — keep the whole board in view with a margin")),
            Ok(corners) if s.corners.iter().any(|old| near_duplicate(old, corners, s.width, s.height)) => Some("too similar".into()),
            Ok(_) if s.hashes.contains(&capture.hash) => Some("exact duplicate".into()),
            Ok(_) => None,
        };
        let duplicate = s.last_reject_reason.is_some();
        if !duplicate {
            s.frames.push(capture.path.take().expect("accepted image was written"));
            s.corners.push(capture.detection.as_ref().unwrap().clone());
            s.hashes.push(capture.hash);
            s.bytes_stored += capture.bytes;
            s.generation = s.generation.wrapping_add(1);
            if s.frames.len() >= MAX_SESSION_FRAMES || s.bytes_stored >= MAX_SESSION_BYTES { s.auto_enabled = false; }
        }
        Ok(RecordResult { calibration_id: id, recorded: s.frames.len(), target_frames: s.config.target_frames,
            duplicate, reject_reason: s.last_reject_reason.clone() })
    }

    #[cfg(test)]
    pub fn record_checked(&mut self, id: u64, key: &str, pixels: &[u8], jpeg: bool) -> Result<RecordResult, String> {
        let capture = self.capture_snapshot(id, key)?.analyze(pixels, jpeg)?;
        self.commit_capture(id, key, capture)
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
            reject_reason: if duplicate { Some("exact duplicate".into()) } else { None },
        })
    }

    pub fn set_pattern(
        &mut self,
        id: u64,
        key: &str,
        cols: i32,
        rows: i32,
        square_size_mm: f64,
    ) -> Result<(), String> {
        let session = self.sessions.get_mut(&id)
            .ok_or_else(|| format!("calibration session {id} does not exist"))?;
        if session.key != key {
            return Err("calibration session belongs to another node".into());
        }
        let mut config = session.config.clone();
        config.cols = cols;
        config.rows = rows;
        config.square_size_mm = square_size_mm;
        config.validate()?;
        if session.config.cols != config.cols || session.config.rows != config.rows {
            return Err("checkerboard dimensions cannot change after capture; restart the session".into());
        }
        session.config = config;
        session.solution = None;
        Ok(())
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
        session.auto_enabled = false;
        session.auto_generation = session.auto_generation.wrapping_add(1);
        let manifest_path = session.directory.join("manifest.json");
        let selected_indices = if session.corners.len() == session.frames.len() {
            select_views(&session.corners, session.width, session.height, session.config.target_frames.max(30).min(session.frames.len()))
        } else { (0..session.frames.len()).collect() };
        let corners: Vec<Vec<[f64; 2]>> = session.corners.iter().map(|view| view.iter().map(|p| [p.x, p.y]).collect()).collect();
        let manifest = serde_json::json!({
            "images": session.frames,
            "cols": session.config.cols,
            "rows": session.config.rows,
            "square_size_mm": session.config.square_size_mm,
            "min_views": session.config.target_frames,
            "corners": corners,
            "selected_indices": selected_indices,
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

fn decode_luma(path: &Path) -> Result<image::GrayImage, String> {
    image::ImageReader::open(path)
        .map_err(|error| format!("open {}: {error}", path.display()))?
        .with_guessed_format()
        .map_err(|error| format!("identify {}: {error}", path.display()))?
        .decode()
        .map_err(|error| format!("decode {}: {error}", path.display()))
        .map(|image| image.to_luma8())
}

fn exact_board_corners(
    detection: ChessboardDetection,
    cols: i32,
    rows: i32,
) -> Result<Vec<Pt2>, String> {
    let min_u = detection
        .corners
        .iter()
        .map(|corner| corner.grid.u)
        .min()
        .ok_or_else(|| "detected chessboard has no corners".to_string())?;
    let max_u = detection
        .corners
        .iter()
        .map(|corner| corner.grid.u)
        .max()
        .unwrap();
    let min_v = detection
        .corners
        .iter()
        .map(|corner| corner.grid.v)
        .min()
        .unwrap();
    let max_v = detection
        .corners
        .iter()
        .map(|corner| corner.grid.v)
        .max()
        .unwrap();

    let detected_cols = max_u - min_u + 1;
    let detected_rows = max_v - min_v + 1;
    let transpose = detected_cols == rows && detected_rows == cols;
    if !(detected_cols == cols && detected_rows == rows) && !transpose {
        return Err(format!(
            "found {} of {} requested inner corners (detected {detected_cols}x{detected_rows})",
            detection.corners.len(), cols * rows
        ));
    }

    let mut ordered = vec![None; (cols * rows) as usize];
    for corner in detection.corners {
        let mut u = corner.grid.u - min_u;
        let mut v = corner.grid.v - min_v;
        if transpose {
            std::mem::swap(&mut u, &mut v);
        }
        if !(0..cols).contains(&u) || !(0..rows).contains(&v) {
            continue;
        }
        ordered[(v * cols + u) as usize] = Some(Pt2::new(
            f64::from(corner.position.x),
            f64::from(corner.position.y),
        ));
    }

    if ordered.iter().any(Option::is_none) {
        return Err(format!(
            "checkerboard detection is incomplete: found {} of {} requested inner corners",
            ordered.iter().filter(|point| point.is_some()).count(),
            cols * rows
        ));
    }
    Ok(ordered.into_iter().map(Option::unwrap).collect())
}

fn detect_exact_board(image: &image::GrayImage, cols: i32, rows: i32) -> Result<Vec<Pt2>, String> {
    let view = GrayImageView {
        width: image.width() as usize,
        height: image.height() as usize,
        data: image.as_raw(),
    };
    let corners = detect_corners(&view, &default_chess_config());
    let detector = ChessboardDetector::new(ChessboardParams::default())
        .map_err(|error| format!("configure chessboard detector: {error}"))?;
    let detection = detector
        .detect(&corners)
        .ok_or_else(|| "requested checkerboard was not detected".to_string())?;
    exact_board_corners(detection, cols, rows)
}

fn board_points(cols: i32, rows: i32, square_size_mm: f64) -> Vec<Pt3> {
    let square_size_m = square_size_mm / 1000.0;
    (0..rows)
        .flat_map(|row| {
            (0..cols).map(move |col| {
                Pt3::new(
                    f64::from(col) * square_size_m,
                    f64::from(row) * square_size_m,
                    0.0,
                )
            })
        })
        .collect()
}

fn coverage_grid(points: &[Vec<Pt2>], width: usize, height: usize) -> [bool; 16] {
    let mut bins = [false; 16];
    for view in points { for p in view {
        let x = ((p.x / width as f64) * 4.0).floor().clamp(0.0, 3.0) as usize;
        let y = ((p.y / height as f64) * 4.0).floor().clamp(0.0, 3.0) as usize;
        bins[y * 4 + x] = true;
    }}
    bins
}

fn near_duplicate(a: &[Pt2], b: &[Pt2], width: usize, height: usize) -> bool {
    a.len() == b.len() && !a.is_empty() &&
        a.iter().zip(b).map(|(x,y)| (x-y).norm()).sum::<f64>() / (a.len() as f64)
            < 0.02 * ((width*width + height*height) as f64).sqrt()
}

fn select_views(points: &[Vec<Pt2>], width: usize, height: usize, count: usize) -> Vec<usize> {
    if points.len() <= count { return (0..points.len()).collect(); }
    let bins: Vec<_> = points.iter().map(|p| coverage_grid(std::slice::from_ref(p), width, height)).collect();
    let feature = |p: &[Pt2]| {
        let cx = p.iter().map(|v| v.x).sum::<f64>() / p.len() as f64 / width as f64;
        let cy = p.iter().map(|v| v.y).sum::<f64>() / p.len() as f64 / height as f64;
        let a = p.first().unwrap(); let b = p.last().unwrap();
        let scale = (b-a).norm() / ((width*width + height*height) as f64).sqrt();
        // Perspective foreshortening proxy; in-plane angle alone is not board tilt.
        let edge = if p.len() >= 4 { (p[1]-p[0]).norm() / (p[p.len()-1]-p[p.len()-2]).norm().max(1.0) } else { 1.0 };
        let tilt = edge.ln().clamp(-2.0, 2.0);
        [cx, cy, scale, tilt]
    };
    let features: Vec<_> = points.iter().map(|p| feature(p)).collect();
    let mut chosen = Vec::with_capacity(count);
    let mut covered = [false; 16];
    while chosen.len() < count {
        let next = (0..points.len()).filter(|i| !chosen.contains(i)).max_by(|&a, &b| {
            let score = |i: usize| {
                let gain = (0..16).filter(|&j| bins[i][j] && !covered[j]).count() as f64;
                let distance = if chosen.is_empty() { 0.0 } else { chosen.iter().map(|&j| {
                    features[i].iter().zip(features[j]).map(|(x,y)| (x-y).powi(2)).sum::<f64>()
                }).fold(f64::INFINITY, f64::min).sqrt() };
                gain + distance
            };
            score(a).total_cmp(&score(b)).then_with(|| b.cmp(&a))
        }).unwrap();
        chosen.push(next);
        for j in 0..16 { covered[j] |= bins[next][j]; }
    }
    chosen.sort_unstable();
    chosen
}

fn coverage_metrics(points: &[Vec<Pt2>], width: usize, height: usize) -> (usize, f64) {
    let bins = coverage_grid(points, width, height);
    let mut min_spacing = f64::INFINITY;
    let mut max_spacing: f64 = 0.0;
    for view in points {
        for pair in view.windows(2) {
            let spacing = (pair[1] - pair[0]).norm();
            if spacing.is_finite() && spacing > 0.0 {
                min_spacing = min_spacing.min(spacing);
                max_spacing = max_spacing.max(spacing);
            }
        }
    }
    (
        bins.into_iter().filter(|occupied| *occupied).count(),
        if min_spacing.is_finite() && min_spacing > 0.0 {
            max_spacing / min_spacing
        } else {
            1.0
        },
    )
}

fn reprojection_errors(
    views: &[CorrespondenceView],
    export: &vision_calibration::planar_intrinsics::PlanarIntrinsicsExport,
) -> Result<Vec<f64>, String> {
    let camera = export
        .params
        .build_camera()
        .map_err(|error| format!("build calibrated camera: {error}"))?;
    if export.params.camera_se3_target.len() != views.len() {
        return Err("calibration returned a pose count that does not match its views".into());
    }

    views
        .iter()
        .zip(&export.params.camera_se3_target)
        .map(|(view, pose)| {
            let squared = view
                .points_3d
                .iter()
                .zip(&view.points_2d)
                .map(|(point, observed)| {
                    let camera_point = pose.transform_point(point);
                    let projected = camera
                        .project_point(&camera_point)
                        .ok_or_else(|| "calibrated point projects behind the camera".to_string())?;
                    Ok((projected - observed).norm_squared())
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((squared.iter().sum::<f64>() / squared.len() as f64).sqrt())
        })
        .collect()
}

pub fn run_solver(manifest: &Path, _script: &Path) -> Result<CalibrationSolution, String> {
    let manifest: SolverManifest =
        serde_json::from_slice(&fs::read(manifest).map_err(|error| {
            format!("read calibration manifest {}: {error}", manifest.display())
        })?)
        .map_err(|error| format!("parse calibration manifest: {error}"))?;

    if !(3..=20).contains(&manifest.cols) || !(3..=16).contains(&manifest.rows) {
        return Err("checkerboard inner corners must be within 3..20 by 3..16".into());
    }
    if manifest.images.len() < manifest.min_views || manifest.min_views < 3 {
        return Err(format!(
            "need at least {} recorded views, got {}",
            manifest.min_views,
            manifest.images.len()
        ));
    }

    let object_points = board_points(manifest.cols, manifest.rows, manifest.square_size_mm);
    let mut image_size: Option<[usize; 2]> = None;
    let mut detected_points = Vec::new();
    let mut accepted_indices = Vec::new();
    let mut rejected_indices = Vec::new();

    let indices: Vec<usize> = if manifest.selected_indices.is_empty() { (0..manifest.images.len()).collect() } else { manifest.selected_indices.clone() };
    if indices.iter().any(|&i| i >= manifest.images.len()) { return Err("invalid selected calibration index".into()); }
    for &index in &indices {
        let path = &manifest.images[index];
        let image = decode_luma(path)?;
        let size = [image.width() as usize, image.height() as usize];
        match image_size {
            Some(expected) if expected != size => {
                return Err(format!(
                    "{} is {}x{}, expected {}x{}",
                    path.display(),
                    size[0],
                    size[1],
                    expected[0],
                    expected[1]
                ));
            }
            None => image_size = Some(size),
            _ => {}
        }
        let detected = if manifest.corners.len() == manifest.images.len() {
            Some(manifest.corners[index].iter().map(|p| Pt2::new(p[0], p[1])).collect())
        } else { detect_exact_board(&image, manifest.cols, manifest.rows).ok() };
        match detected {
            Some(points) => {
                accepted_indices.push(index);
                detected_points.push(points);
            }
            None => rejected_indices.push(index),
        }
    }

    if detected_points.len() < manifest.min_views {
        return Err(format!(
            "requested {} usable {}x{} checkerboard views, detected {}",
            manifest.min_views,
            manifest.cols,
            manifest.rows,
            detected_points.len()
        ));
    }

    rejected_indices.extend((0..manifest.images.len()).filter(|i| !indices.contains(i)));
    rejected_indices.sort_unstable();
    let correspondences = detected_points
        .iter()
        .map(|points| {
            CorrespondenceView::new(object_points.clone(), points.clone())
                .map_err(|error| format!("build calibration view: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let views = correspondences
        .iter()
        .cloned()
        .map(View::without_meta)
        .collect();
    let dataset =
        PlanarDataset::new(views).map_err(|error| format!("build calibration set: {error}"))?;
    let mut session = VisionCalibrationSession::<PlanarIntrinsicsProblem>::new();
    session
        .set_input(dataset)
        .map_err(|error| format!("set calibration input: {error}"))?;
    run_calibration(&mut session).map_err(|error| format!("calibrate camera: {error}"))?;
    let export = session
        .export()
        .map_err(|error| format!("export calibration: {error}"))?;

    let intrinsics = export.params.intrinsics();
    let distortion = export
        .params
        .distortion()
        .ok_or_else(|| "calibration did not return Brown-Conrady distortion".to_string())?;
    let per_image_errors = reprojection_errors(&correspondences, &export)?;
    let squared_error_sum = per_image_errors
        .iter()
        .map(|error| error * error)
        .sum::<f64>();
    let rms = (squared_error_sum / per_image_errors.len() as f64).sqrt();
    let image_size = image_size.ok_or_else(|| "calibration has no images".to_string())?;
    let (coverage_bins, scale_ratio) =
        coverage_metrics(&detected_points, image_size[0], image_size[1]);

    Ok(CalibrationSolution {
        rms,
        k: [
            [intrinsics.fx, intrinsics.skew, intrinsics.cx],
            [0.0, intrinsics.fy, intrinsics.cy],
            [0.0, 0.0, 1.0],
        ],
        // Preserve the OpenCV-compatible k1,k2,p1,p2,k3 order consumed by nodes.
        dist: vec![
            distortion.k1,
            distortion.k2,
            distortion.p1,
            distortion.p2,
            distortion.k3,
        ],
        image_size,
        n_images: detected_points.len(),
        per_image_errors,
        accepted_indices,
        rejected_indices: rejected_indices.clone(),
        quality: CalibrationQuality {
            recorded: manifest.images.len(),
            detected: if manifest.corners.len() == manifest.images.len() { manifest.images.len() } else { detected_points.len() },
            diverse: detected_points.len(),
            coverage_bins,
            scale_ratio,
            angle_span_deg: 0.0, // In-plane rotation is not physical board tilt; do not mislabel it.
            outliers_rejected: 0, // Unselected views are not solver outliers.
        },
        fov_x_deg: 2.0
            * (image_size[0] as f64 / (2.0 * intrinsics.fx))
                .atan()
                .to_degrees(),
        fov_y_deg: 2.0
            * (image_size[1] as f64 / (2.0 * intrinsics.fy))
                .atan()
                .to_degrees(),
        pushed_to_node: false,
        verified_on_node: false,
    })
}

pub fn persist_host_solution(
    node_id: u8,
    mac: Option<&str>,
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
    let path = directory.join(calibration_file_name(node_id, mac, sensor_pid, resolution));
    let temporary = path.with_extension("json.tmp");
    let record = serde_json::json!({
        "schema": 1,
        "node_id": node_id,
        "mac": mac,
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
    /* The new save supersedes any other real record for this node and
     * resolution (e.g. the pre-MAC node-N file); two would make the extrinsic
     * loader refuse the rig as ambiguous. */
    for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
        let other = entry.path();
        if other == path || !is_calibration_file(&other) { continue; }
        let Some(v) = fs::read(&other).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
        if v["node_id"] == node_id && v["resolution"] == resolution && v["source"] != "blender-sim" {
            fs::remove_file(&other).map_err(|error| format!("remove superseded calibration: {error}"))?;
        }
    }
    Ok(path)
}

/// Named by the board MAC it was saved through, so a spare board holding the
/// same node id never collides with it. Intrinsics describe the camera, not
/// the board: `node_id` inside stays the lookup key, so a camera moved onto a
/// new board keeps its calibration.
pub fn calibration_file_name(node_id: u8, mac: Option<&str>, sensor_pid: u16, resolution: &str) -> String {
    match mac {
        Some(mac) => format!("board-{mac}-sensor-{sensor_pid:04x}-{resolution}.json"),
        None => format!("node-{node_id}-sensor-{sensor_pid:04x}-{resolution}.json"),
    }
}

/// Saved host intrinsic record (MAC-named or legacy node-named), never a `.tmp`.
pub fn is_calibration_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    (name.starts_with("node-") || name.starts_with("board-")) && name.ends_with(".json")
}

// Kept in the manager contract so main.rs does not need an unrelated edit.
fn solver_path() -> Result<PathBuf, String> {
    Ok(PathBuf::new())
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
    fn calibration_files_are_named_by_board_mac() {
        assert_eq!(calibration_file_name(1, Some("68ee8f4b628c"), 0x5640, "vga"), "board-68ee8f4b628c-sensor-5640-vga.json");
        assert_eq!(calibration_file_name(1, None, 0x5640, "vga"), "node-1-sensor-5640-vga.json");
        assert!(is_calibration_file(Path::new("board-68ee8f4b628c-sensor-5640-vga.json")));
        assert!(!is_calibration_file(Path::new("board-x.json.tmp")));
    }

    #[test]
    fn rejects_invalid_checkerboard_configuration() {
        let mut config = StartCalibration {
            cols: 2,
            rows: 6,
            square_size_mm: 27.0,
            resolution: "VGA".into(),
            transport: "udp".into(),
            capture_fps: 15,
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
            transport: "udp".into(),
            capture_fps: 15,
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
    fn review_capture_rejects_stale_analysis() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 7, rows: 5, square_size_mm: 25.0, resolution: "vga".into(), transport: "udp".into(),
            capture_fps: 15, target_frames: 20, hmirror: true, vflip: true, jpeg_quality: 12, exposure_lines: -1, gain: -1,
        };
        let id = manager.start("node-0".into(), 0, 0x5640, 3, config, 64, 48).unwrap().calibration_id;
        let snapshot = manager.capture_snapshot(id, "node-0").unwrap();
        let prepared = snapshot.analyze(&vec![0; 64 * 48], false).unwrap();
        manager.record_gray(id, "node-0", &vec![1; 64 * 48]).unwrap();
        assert!(manager.commit_capture(id, "node-0", prepared).is_err(), "stale image analysis committed after session changed");
        assert_eq!(manager.session(id, "node-0").unwrap().attempts, 0);
    }

    #[test]
    fn board_misses_are_rejections_not_errors_and_keep_auto_on() {
        // spawn_auto_intrinsic only counts Err toward disabling auto; a
        // no-board frame must stay an Ok rejection or auto dies in seconds.
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 7, rows: 5, square_size_mm: 25.0, resolution: "vga".into(), transport: "udp".into(),
            capture_fps: 15, target_frames: 20, hmirror: true, vflip: true, jpeg_quality: 12, exposure_lines: -1, gain: -1,
        };
        let started = manager.start("node-0".into(), 0, 0x5640, 3, config, 64, 48).unwrap();
        let (epoch, generation, _) = manager.set_auto(started.calibration_id, "node-0", true).unwrap();
        for i in 0..20u8 {
            let blank = vec![i; 64 * 48];
            let result = manager.record_checked(started.calibration_id, "node-0", &blank, false).unwrap();
            assert!(result.duplicate && result.reject_reason.unwrap().starts_with("board not fully detected"));
        }
        assert!(manager.auto_ready(started.calibration_id, "node-0", epoch, generation));
    }

    #[test]
    fn minimum_view_target_is_not_the_recording_cap() {
        let mut manager = CalibrationManager::default();
        let config = StartCalibration {
            cols: 8,
            rows: 6,
            square_size_mm: 30.0,
            resolution: "vga".into(),
            transport: "udp".into(),
            capture_fps: 15,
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
            transport: "udp".into(),
            capture_fps: 15,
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
            transport: "udp".into(),
            capture_fps: 15,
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

    #[test]
    fn near_duplicate_uses_corner_displacement() {
        let a = vec![Pt2::new(100.0, 100.0), Pt2::new(200.0, 200.0)];
        let close = vec![Pt2::new(102.0, 101.0), Pt2::new(201.0, 202.0)];
        let far = vec![Pt2::new(130.0, 100.0), Pt2::new(230.0, 200.0)];
        assert!(near_duplicate(&a, &close, 640, 480));
        assert!(!near_duplicate(&a, &far, 640, 480));
    }

    #[test]
    fn selection_prefers_spread_views() {
        let view = |x: f64, y: f64| vec![Pt2::new(x, y), Pt2::new(x + 30.0, y + 30.0)];
        let points = vec![view(10.0, 10.0), view(12.0, 12.0), view(14.0, 14.0), view(500.0, 350.0), view(300.0, 180.0)];
        let selected = select_views(&points, 640, 480, 3);
        assert_eq!(selected.len(), 3);
        assert!(selected.contains(&3));
        assert!(selected.contains(&4));
    }

    fn synthetic_view(
        cols: i32,
        rows: i32,
        square_mm: f64,
        fx: f64,
        fy: f64,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        rz: f64,
        tx: f64,
        ty: f64,
        tz: f64,
    ) -> View<vision_calibration::core::NoMeta> {
        let rotation = vision_calibration::core::Iso3::rotation(
            vision_calibration::core::Vec3::new(rx, ry, rz),
        );
        let pose = vision_calibration::core::Iso3::translation(tx, ty, tz) * rotation;
        let points_3d = board_points(cols, rows, square_mm);
        let points_2d = points_3d
            .iter()
            .map(|point| {
                let point = pose.transform_point(point);
                Pt2::new(fx * point.x / point.z + cx, fy * point.y / point.z + cy)
            })
            .collect();
        View::without_meta(CorrespondenceView::new(points_3d, points_2d).unwrap())
    }

    #[test]
    fn synthetic_zhang_solve_recovers_intrinsics() {
        let views = vec![
            synthetic_view(
                8, 6, 30.0, 800.0, 790.0, 320.0, 240.0, 0.05, -0.08, 0.02, -0.08, -0.05, 0.8,
            ),
            synthetic_view(
                8, 6, 30.0, 800.0, 790.0, 320.0, 240.0, -0.12, 0.04, -0.05, 0.03, -0.02, 0.9,
            ),
            synthetic_view(
                8, 6, 30.0, 800.0, 790.0, 320.0, 240.0, 0.09, 0.13, 0.04, -0.04, 0.04, 1.0,
            ),
            synthetic_view(
                8, 6, 30.0, 800.0, 790.0, 320.0, 240.0, -0.06, -0.15, 0.08, 0.06, 0.01, 0.85,
            ),
            synthetic_view(
                8, 6, 30.0, 800.0, 790.0, 320.0, 240.0, 0.14, 0.06, -0.09, 0.01, -0.06, 1.1,
            ),
        ];
        let dataset = PlanarDataset::new(views).unwrap();
        let mut session = VisionCalibrationSession::<PlanarIntrinsicsProblem>::new();
        session.set_input(dataset).unwrap();
        run_calibration(&mut session).unwrap();
        let export = session.export().unwrap();
        let k = export.params.intrinsics();
        assert!((k.fx - 800.0).abs() < 1.0, "fx={}", k.fx);
        assert!((k.fy - 790.0).abs() < 1.0, "fy={}", k.fy);
        assert!((k.cx - 320.0).abs() < 1.0, "cx={}", k.cx);
        assert!((k.cy - 240.0).abs() < 1.0, "cy={}", k.cy);
        assert!(export.mean_reproj_error < 1.0e-4);
    }
}
