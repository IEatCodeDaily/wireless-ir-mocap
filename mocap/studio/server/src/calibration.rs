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

#[derive(Clone, Debug, Serialize)]
pub struct CalibrationSessionStatus {
    pub calibration_id: u64,
    pub key: String,
    pub node_id: u8,
    pub preview_session: u64,
    pub recorded: usize,
    pub target_frames: usize,
    pub phase: &'static str,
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
            "detected {detected_cols}x{detected_rows} inner corners, requested {cols}x{rows}"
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

fn coverage_metrics(points: &[Vec<Pt2>], width: usize, height: usize) -> (usize, f64) {
    let mut bins = [false; 16];
    let mut min_spacing = f64::INFINITY;
    let mut max_spacing: f64 = 0.0;
    for view in points {
        for point in view {
            let x = ((point.x / width as f64) * 4.0).floor().clamp(0.0, 3.0) as usize;
            let y = ((point.y / height as f64) * 4.0).floor().clamp(0.0, 3.0) as usize;
            bins[y * 4 + x] = true;
        }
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

    for (index, path) in manifest.images.iter().enumerate() {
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
        match detect_exact_board(&image, manifest.cols, manifest.rows) {
            Ok(points) => {
                accepted_indices.push(index);
                detected_points.push(points);
            }
            Err(_) => rejected_indices.push(index),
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
            detected: detected_points.len(),
            diverse: detected_points.len(),
            coverage_bins,
            scale_ratio,
            angle_span_deg: 0.0,
            outliers_rejected: rejected_indices.len(),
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
