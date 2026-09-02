//! Intrinsic camera calibration via OpenCV: checkerboard detection + calibrateCamera.
//!
//! API verified against opencv-rust 0.100.1 source (Vector<T>, at_2d,
//! from_slice_2d, TermCriteria struct literal) + the crate's own
//! examples/camera_calibration.rs.

use anyhow::{anyhow, Result};
use opencv::calib3d::{
    calibrate_camera, find_chessboard_corners_sb, CALIB_CB_EXHAUSTIVE, CALIB_CB_NORMALIZE_IMAGE,
    CALIB_USE_INTRINSIC_GUESS,
};
use opencv::core::{
    Mat, Point2f, Point3f, Size, TermCriteria, TermCriteria_EPS, TermCriteria_MAX_ITER, Vector,
};
use opencv::imgcodecs::{imdecode, IMREAD_GRAYSCALE};
use opencv::imgproc::corner_sub_pix;
use opencv::prelude::*;
use serde::Serialize;

/// Full calibration pipeline: grab N frames from a node's TCP:8080 stream,
/// decode to grayscale, detect corners, run calibrateCamera. Encapsulates all
/// opencv types so callers (Tauri commands) only deal with plain Rust types.
pub fn calibrate_from_host(
    host: &str,
    num_frames: usize,
    cfg: &CalibrationConfig,
) -> Result<CalibrationResult> {
    let frames = crate::tcp_stream::grab_frames(host, num_frames)?;
    let grays: Vec<_> = frames
        .iter()
        .filter_map(|f| {
            if f.is_gray {
                gray_bytes_to_mat(&f.data, f.width, f.height).ok()
            } else {
                decode_gray(&f.data).ok()
            }
        })
        .collect();
    calibrate(&grays, cfg)
}

const SUBPIX: TermCriteria = TermCriteria {
    typ: TermCriteria_EPS + TermCriteria_MAX_ITER,
    max_count: 100,
    epsilon: 1e-6,
};

#[derive(Debug, Clone)]
pub struct CalibrationConfig {
    pub cols: i32,
    pub rows: i32,
    pub square_size_mm: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibrationResult {
    pub rms: f64,
    pub k: [[f64; 3]; 3],
    pub dist: Vec<f64>,
    pub image_size: (i32, i32),
    pub n_images: usize,
}

/// Decode JPEG → grayscale Mat.
pub fn decode_gray(jpeg: &[u8]) -> Result<Mat> {
    let buf = Mat::from_slice(jpeg)?;
    Ok(imdecode(&buf, IMREAD_GRAYSCALE)?)
}

/// Copy packed 8-bit grayscale pixels into an owned OpenCV matrix.
pub fn gray_bytes_to_mat(gray: &[u8], width: usize, height: usize) -> Result<Mat> {
    let expected = width
        .checked_mul(height)
        .ok_or_else(|| anyhow::anyhow!("frame dimensions overflow"))?;
    if gray.len() != expected {
        return Err(anyhow::anyhow!(
            "gray frame length {} does not match {}x{}",
            gray.len(),
            width,
            height
        ));
    }
    let flat = Mat::from_slice(gray)?;
    Ok(flat.reshape(1, height as i32)?.try_clone()?)
}

/// Detect + sub-pixel-refine chessboard corners. None if no board.
pub fn detect_corners(gray: &Mat, cfg: &CalibrationConfig) -> Option<Vector<Point2f>> {
    let pattern = Size::new(cfg.cols, cfg.rows);
    let mut corners = Vector::<Point2f>::new();
    let flags = CALIB_CB_NORMALIZE_IMAGE | CALIB_CB_EXHAUSTIVE;
    let found = find_chessboard_corners_sb(gray, pattern, &mut corners, flags).ok()?;
    if !found || corners.is_empty() {
        return None;
    }
    let _ = corner_sub_pix(
        gray,
        &mut corners,
        Size::new(11, 11),
        Size::new(-1, -1),
        SUBPIX,
    );
    Some(corners)
}

/// Run calibrateCamera over grayscale images. Requires ≥4 detections.
pub fn calibrate(grays: &[Mat], cfg: &CalibrationConfig) -> Result<CalibrationResult> {
    if grays.is_empty() {
        return Err(anyhow!("no images"));
    }
    let img_size = Size::new(grays[0].cols(), grays[0].rows());

    // Detect corners in each image.
    let mut image_points = Vector::<Vector<Point2f>>::new();
    for g in grays {
        if let Some(corners) = detect_corners(g, cfg) {
            image_points.push(corners);
        }
    }
    let n_good = image_points.len();
    if n_good < 4 {
        return Err(anyhow!("only {n_good} boards detected (need ≥4)"));
    }

    // Object points: checkerboard grid in mm, one copy per detected image.
    let objp: Vector<Point3f> = Vector::from_iter((0..cfg.rows).flat_map(|j| {
        (0..cfg.cols).map(move |i| {
            Point3f::new(
                i as f32 * cfg.square_size_mm as f32,
                j as f32 * cfg.square_size_mm as f32,
                0.0,
            )
        })
    }));
    let mut object_points = Vector::<Vector<Point3f>>::new();
    for _ in 0..n_good {
        object_points.push(objp.clone());
    }

    // Seed K: fx=fy=image width, principal point at center.
    let w = img_size.width as f64;
    let mut k = Mat::from_slice_2d(&[
        [w, 0.0, img_size.width as f64 / 2.0],
        [0.0, w, img_size.height as f64 / 2.0],
        [0.0, 0.0, 1.0],
    ])?;
    let mut dist = Mat::default();
    let mut rvecs = Vector::<Mat>::new();
    let mut tvecs = Vector::<Mat>::new();

    let rms = calibrate_camera(
        &object_points,
        &image_points,
        img_size,
        &mut k,
        &mut dist,
        &mut rvecs,
        &mut tvecs,
        CALIB_USE_INTRINSIC_GUESS,
        SUBPIX,
    )?;

    // Extract K as [[f64;3];3].
    let mut k_out = [[0.0f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            k_out[r][c] = *k.at_2d::<f64>(r as i32, c as i32)?;
        }
    }
    // Extract distortion (flat 1-row array).
    let dist_len = dist.total() as usize;
    let mut dist_out = Vec::with_capacity(dist_len);
    for i in 0..dist_len {
        dist_out.push(*dist.at::<f64>(i as i32)?);
    }

    Ok(CalibrationResult {
        rms,
        k: k_out,
        dist: dist_out,
        image_size: (img_size.width, img_size.height),
        n_images: n_good,
    })
}
