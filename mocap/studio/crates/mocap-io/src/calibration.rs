//! Intrinsic camera calibration via OpenCV: checkerboard detection + calibrateCamera.
//!
//! Status: the `opencv` crate (0.100.1) is installed and compiles against
//! OpenCV 4.13.0 (verified). The calibration API port is in progress — the
//! opencv 0.100 hub module API differs from earlier versions and needs the
//! correct VectorOfMat / Mat constructor / element-access patterns. The types
//! + decode_gray are ready; detect_corners + calibrateCamera are TODO.

use anyhow::Result;
use opencv::imgcodecs::{imdecode, IMREAD_GRAYSCALE};
use opencv::prelude::*;
use serde::Serialize;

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

/// Decode a JPEG byte buffer to a grayscale Mat.
pub fn decode_gray(jpeg: &[u8]) -> Result<opencv::core::Mat> {
    let buf = opencv::core::Mat::from_slice(jpeg)?;
    Ok(imdecode(&buf, IMREAD_GRAYSCALE)?)
}

// TODO: detect_corners(gray, cfg) — findChessboardCornersSB + cornerSubPix.
// TODO: calibrate(grays, cfg) — calibrateCamera + extract K/D.
// These need the opencv 0.100 hub API for VectorOfMat, Mat element access,
// and TermCriteria construction. To be completed via a focused API spike
// or a small C++ wrapper (cc crate) that calls OpenCV directly.
