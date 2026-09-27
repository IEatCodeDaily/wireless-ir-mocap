//! Extrinsic calibration: one shared static checkerboard, per-camera solvePnP.
//!
//! Flow:
//!  1. Caller (frontend) puts every node into `mode frame`, grabs one JPEG per
//!     node, and POSTs them here with the camera IDs.
//!  2. `solve` detects the exact requested board and loads saved intrinsics.
//!  3. A distortion-aware planar pose is solved per camera in-process.

use calib_targets_chessboard::{
    default_chess_config, detect_corners, ChessboardDetection, ChessboardDetector,
    ChessboardParams, GrayImageView,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use vision_calibration::core::{FxFyCxCySkew, Mat3, Pt2, Pt3};
use vision_calibration::geometry::homography::dlt_homography;
use vision_calibration::linear::{planar_pose::estimate_planar_pose_from_h, pnp::PnpSolver};

#[derive(Clone, Debug, Deserialize)]
pub struct ExtrinsicFrame {
    pub camera_id: u8,
    /// Raw JPEG bytes, base64-encoded by the caller.
    pub jpeg_base64: String,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtrinsicTarget {
    CheckerboardMagenta,
    CheckerboardAmbiguous,
    IrConstellation,
}

impl Default for ExtrinsicTarget {
    fn default() -> Self { Self::CheckerboardMagenta }
}

fn default_target() -> ExtrinsicTarget { ExtrinsicTarget::default() }

#[derive(Clone, Debug, Deserialize)]
pub struct ExtrinsicRequest {
    #[serde(default = "default_target")]
    pub target: ExtrinsicTarget,
    pub cols: i32,
    pub rows: i32,
    pub square_size_mm: f64,
    #[serde(default)]
    pub constellation_points_mm: Vec<[f64; 3]>,
    pub frames: Vec<ExtrinsicFrame>,
}

impl ExtrinsicRequest {
    pub fn validate(&self) -> Result<(), String> {
        match self.target {
            ExtrinsicTarget::IrConstellation => {
                if !(4..=8).contains(&self.constellation_points_mm.len())
                    || self.constellation_points_mm.iter().flatten().any(|value| !value.is_finite())
                {
                    return Err("a still IR constellation needs 4..8 LEDs (not all on one line): with 3 LEDs one frame has up to 4 equally exact camera poses. For a 3-LED L use 'Record wand & solve' (move it through the volume), then 'Zero world coordinate' with it lying still".into());
                }
            }
            _ => {
                if !(3..=20).contains(&self.cols) || !(3..=16).contains(&self.rows) {
                    return Err("checkerboard inner corners must be within 3..20 by 3..16".into());
                }
                if !self.square_size_mm.is_finite() || !(1.0..=500.0).contains(&self.square_size_mm) {
                    return Err("checkerboard square size must be within 1..500 mm".into());
                }
            }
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
pub fn load_saved_intrinsics_for_tracking(studio: &Path) -> Result<serde_json::Value, String> {
    load_intrinsics(studio, None)
}

pub fn load_saved_intrinsics_at_resolution(
    studio: &Path,
    resolution: &str,
) -> Result<serde_json::Value, String> {
    load_intrinsics(studio, Some(resolution))
}

fn load_intrinsics(studio: &Path, resolution: Option<&str>) -> Result<serde_json::Value, String> {
    let directory = studio.join("calibrations");
    let mut per_node: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    let mut real_nodes = std::collections::HashSet::new();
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
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        let record: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("parse {}: {error}", path.display()))?;
        if resolution
            .is_some_and(|res| record.get("resolution").and_then(|v| v.as_str()) != Some(res))
        {
            continue;
        }
        let node_id = match record.get("node_id").and_then(|v| v.as_u64()) {
            Some(id) if id <= 15 => id,
            _ => continue,
        };
        let solution = record.get("solution").cloned().unwrap_or(serde_json::Value::Null);
        let simulated = name.ends_with("-sim.json") || record.get("source").and_then(|v| v.as_str()) == Some("blender-sim");
        if simulated && real_nodes.contains(&node_id) { continue; }
        if !simulated && !real_nodes.insert(node_id) {
            return Err(format!("ambiguous intrinsics for node {node_id}; select one matching resolution"));
        }
        if per_node.insert(node_id.to_string(), solution).is_some() && simulated {
            return Err(format!("ambiguous intrinsics for node {node_id}; select one matching resolution"));
        }
    }
    if per_node.is_empty() {
        return Err(
            "no saved intrinsics found in studio/calibrations; calibrate intrinsics first".into(),
        );
    }
    Ok(serde_json::Value::Object(per_node))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SavedIntrinsics {
    pub(crate) k: [[f64; 3]; 3],
    pub(crate) dist: [f64; 5],
}

pub(crate) fn parse_intrinsics(
    intrinsics: &serde_json::Value,
    camera_id: u8,
) -> Result<SavedIntrinsics, String> {
    let solution = intrinsics
        .get(camera_id.to_string())
        .ok_or_else(|| format!("camera {camera_id}: no saved intrinsics"))?;
    let k: [[f64; 3]; 3] = serde_json::from_value(
        solution
            .get("k")
            .cloned()
            .ok_or_else(|| format!("camera {camera_id}: saved intrinsics have no k matrix"))?,
    )
    .map_err(|error| format!("camera {camera_id}: invalid k matrix: {error}"))?;
    let coefficients: Vec<f64> = serde_json::from_value(
        solution
            .get("dist")
            .cloned()
            .ok_or_else(|| format!("camera {camera_id}: saved intrinsics have no distortion"))?,
    )
    .map_err(|error| format!("camera {camera_id}: invalid distortion: {error}"))?;
    if coefficients.len() < 5 {
        return Err(format!(
            "camera {camera_id}: expected k1,k2,p1,p2,k3 distortion"
        ));
    }
    if k.iter().flatten().any(|value| !value.is_finite())
        || coefficients[..5].iter().any(|value| !value.is_finite())
        || k[0][0] <= 0.0
        || k[1][1] <= 0.0
    {
        return Err(format!("camera {camera_id}: invalid saved camera model"));
    }
    Ok(SavedIntrinsics {
        k,
        dist: [
            coefficients[0],
            coefficients[1],
            coefficients[2],
            coefficients[3],
            coefficients[4],
        ],
    })
}

fn validate_image_size(saved: &serde_json::Value, camera_id: u8, image: &image::DynamicImage) -> Result<(), String> {
    let size: [u32; 2] = serde_json::from_value(saved[camera_id.to_string()]["image_size"].clone())
        .map_err(|_| format!("camera {camera_id}: saved intrinsics have no valid image_size; recalibrate intrinsics"))?;
    if size != [image.width(), image.height()] {
        return Err(format!("camera {camera_id}: JPEG is {}x{} but saved intrinsics are {}x{}; capture at the calibrated resolution", image.width(), image.height(), size[0], size[1]));
    }
    Ok(())
}

fn decode_jpeg(frame: &ExtrinsicFrame) -> Result<image::DynamicImage, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(frame.jpeg_base64.as_bytes())
        .map_err(|error| format!("camera {}: base64 decode failed: {error}", frame.camera_id))?;
    if bytes.len() < 4 || !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(format!("camera {}: payload is not a JPEG", frame.camera_id));
    }
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .map_err(|error| format!("camera {}: decode JPEG: {error}", frame.camera_id))
}

pub fn candidate_has_board_and_marker(jpeg: &[u8], cols: i32, rows: i32) -> bool {
    image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()
        .is_some_and(|image| magenta_centroid(&image).is_some() && detect_exact_board(&image.to_luma8(), cols, rows).is_ok())
}

fn magenta_centroid(image: &image::DynamicImage) -> Option<Pt2> {
    let rgb = image.to_rgb8();
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut count = 0usize;
    for (x, y, pixel) in rgb.enumerate_pixels() {
        let [r, g, b] = pixel.0;
        if r > 140 && b > 140 && g.saturating_mul(2) < r.min(b) {
            sx += f64::from(x);
            sy += f64::from(y);
            count += 1;
        }
    }
    (count >= 12).then(|| Pt2::new(sx / count as f64, sy / count as f64))
}

fn orient_to_magenta(mut points: Vec<Pt2>, cols: i32, rows: i32, marker: Pt2) -> Vec<Pt2> {
    let corners = [0, (cols - 1) as usize, ((rows - 1) * cols) as usize, (rows * cols - 1) as usize];
    let nearest = corners.into_iter().min_by(|a, b| {
        (points[*a] - marker).norm_squared().total_cmp(&(points[*b] - marker).norm_squared())
    }).unwrap_or(0);
    let flip_x = nearest == (cols - 1) as usize || nearest == (rows * cols - 1) as usize;
    let flip_y = nearest == ((rows - 1) * cols) as usize || nearest == (rows * cols - 1) as usize;
    if flip_x || flip_y {
        let old = points.clone();
        for row in 0..rows as usize {
            for col in 0..cols as usize {
                let src_row = if flip_y { rows as usize - 1 - row } else { row };
                let src_col = if flip_x { cols as usize - 1 - col } else { col };
                points[row * cols as usize + col] = old[src_row * cols as usize + src_col];
            }
        }
    }
    points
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
        if (0..cols).contains(&u) && (0..rows).contains(&v) {
            ordered[(v * cols + u) as usize] = Some(Pt2::new(
                f64::from(corner.position.x),
                f64::from(corner.position.y),
            ));
        }
    }
    if ordered.iter().any(Option::is_none) {
        return Err(format!(
            "checkerboard detection is incomplete: found {} of {} requested inner corners",
            ordered.iter().filter(|corner| corner.is_some()).count(),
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

fn distort_normalized(point: Pt2, dist: [f64; 5]) -> Pt2 {
    let [k1, k2, p1, p2, k3] = dist;
    let x = point.x;
    let y = point.y;
    let r2 = x * x + y * y;
    let radial = 1.0 + k1 * r2 + k2 * r2 * r2 + k3 * r2 * r2 * r2;
    Pt2::new(
        x * radial + 2.0 * p1 * x * y + p2 * (r2 + 2.0 * x * x),
        y * radial + p1 * (r2 + 2.0 * y * y) + 2.0 * p2 * x * y,
    )
}

pub(crate) fn undistort_pixel(pixel: Pt2, intrinsics: SavedIntrinsics) -> Result<Pt2, String> {
    let fx = intrinsics.k[0][0];
    let skew = intrinsics.k[0][1];
    let fy = intrinsics.k[1][1];
    let cx = intrinsics.k[0][2];
    let cy = intrinsics.k[1][2];
    let distorted_y = (pixel.y - cy) / fy;
    let distorted_x = (pixel.x - cx - skew * distorted_y) / fx;
    let target = Pt2::new(distorted_x, distorted_y);
    let mut estimate = target;

    for _ in 0..12 {
        let projected = distort_normalized(estimate, intrinsics.dist);
        let error = target - projected;
        estimate += error;
        if error.norm_squared() < 1.0e-24 {
            break;
        }
    }
    if !estimate.x.is_finite() || !estimate.y.is_finite() {
        return Err("distortion inversion did not converge".into());
    }
    Ok(estimate)
}

fn project_pixel(point: Pt2, intrinsics: SavedIntrinsics) -> Pt2 {
    let distorted = distort_normalized(point, intrinsics.dist);
    Pt2::new(
        intrinsics.k[0][0] * distorted.x + intrinsics.k[0][1] * distorted.y + intrinsics.k[0][2],
        intrinsics.k[1][1] * distorted.y + intrinsics.k[1][2],
    )
}

/// Every bright blob (>= 3 px) as (area, centroid), largest first. Shared by the
/// constellation solve and the capture overlay so both show the same points.
pub fn bright_blobs(image: &image::DynamicImage) -> Vec<(usize, Pt2)> {
    let gray = image.to_luma8();
    /* LEDs in one frame differ ~4x in brightness (angle/distance): measured peaks
     * 229/200/227 on node 0 and 207/88/60 on node 2 over a background of 5. The
     * old max-35 (>=180) cut kept only the brightest LED. A fifth of the peak,
     * floored well above JPEG noise (p99.9 <= 19), keeps every LED. */
    let peak = gray.pixels().map(|p| p[0]).max().unwrap_or(0);
    let threshold = (peak / 5).clamp(35, 180);
    let (width, height) = gray.dimensions();
    let mut seen = vec![false; (width * height) as usize];
    let mut blobs: Vec<(usize, Pt2)> = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) as usize;
            if seen[index] || gray.get_pixel(x, y)[0] < threshold { continue; }
            let mut stack = vec![(x, y)];
            seen[index] = true;
            let (mut n, mut sx, mut sy) = (0usize, 0.0, 0.0);
            while let Some((px, py)) = stack.pop() {
                n += 1; sx += f64::from(px); sy += f64::from(py);
                for (nx, ny) in [(px.wrapping_sub(1), py), (px + 1, py), (px, py.wrapping_sub(1)), (px, py + 1)] {
                    if nx >= width || ny >= height { continue; }
                    let ni = (ny * width + nx) as usize;
                    if !seen[ni] && gray.get_pixel(nx, ny)[0] >= threshold {
                        seen[ni] = true; stack.push((nx, ny));
                    }
                }
            }
            if n >= 3 { blobs.push((n, Pt2::new(sx / n as f64, sy / n as f64))); }
        }
    }
    blobs.sort_by_key(|(area, _)| std::cmp::Reverse(*area));
    blobs
}

fn bright_blob_centroids(image: &image::DynamicImage, count: usize) -> Result<Vec<Pt2>, String> {
    let blobs = bright_blobs(image);
    if blobs.len() < count { return Err(format!("detected {} bright blobs, need {count}", blobs.len())); }
    Ok(blobs.into_iter().take(count).map(|(_, point)| point).collect())
}

/// Decode one captured frame and list its bright blobs as [x, y, area] pixels.
pub fn detect_frame(frame: &ExtrinsicFrame) -> Result<Vec<[f64; 3]>, String> {
    Ok(bright_blobs(&decode_jpeg(frame)?).into_iter().take(32)
        .map(|(area, p)| [p.x, p.y, area as f64]).collect())
}

fn permutations(values: &mut [Pt2], start: usize, visit: &mut impl FnMut(&[Pt2])) {
    if start == values.len() { visit(values); return; }
    for index in start..values.len() {
        values.swap(start, index);
        permutations(values, start + 1, visit);
        values.swap(start, index);
    }
}

fn solve_constellation_pose(camera_id: u8, image: &image::DynamicImage, points_mm: &[[f64; 3]], intrinsics: SavedIntrinsics) -> Result<ExtrinsicEntry, String> {
    if !(4..=8).contains(&points_mm.len()) { return Err("IR constellation requires 4..8 known points".into()); }
    let world: Vec<Pt3> = points_mm.iter().map(|p| Pt3::new(p[0] / 1000.0, p[1] / 1000.0, p[2] / 1000.0)).collect();
    let mut detected = bright_blob_centroids(image, world.len())?;
    let normalized_k = FxFyCxCySkew { fx: 1.0, fy: 1.0, cx: 0.0, cy: 0.0, skew: 0.0 };
    let mut best: Option<(f64, vision_calibration::core::Iso3)> = None;
    permutations(&mut detected, 0, &mut |pixels| {
        let Ok(normalized) = pixels.iter().copied().map(|p| undistort_pixel(p, intrinsics)).collect::<Result<Vec<_>, _>>() else { return; };
        // EPnP alone is a coarse seed on 4-8 points (measured: t off by >0.8 m on exact
        // synthetic data). Seed from every exact P3P root of the first three points
        // plus EPnP, polish each with the bundle solver's Gauss-Newton camera refine
        // over all points, keep the best reprojection.
        let sights: Vec<_> = world.iter().zip(&normalized).map(|(w, n)| (w.coords, [n.x, n.y])).collect();
        let mut seeds = PnpSolver::p3p(&world[..3], &normalized[..3], &normalized_k).unwrap_or_default();
        seeds.extend(PnpSolver::epnp(&world, &normalized, &normalized_k));
        for seed in seeds {
            let mut rt = (*seed.rotation.to_rotation_matrix().matrix(), seed.translation.vector);
            crate::bundle_extrinsics::refine_camera_iters(&mut rt, &sights, intrinsics.k[0][0], 30);
            let pose = vision_calibration::core::Iso3::from_parts(rt.1.into(),
                nalgebra::UnitQuaternion::from_matrix(&rt.0));
            if world.iter().any(|p| pose.transform_point(p).z <= 0.0) { continue; }
            let error = world.iter().zip(pixels).map(|(point, observed)| {
                let p = pose.transform_point(point);
                (project_pixel(Pt2::new(p.x / p.z, p.y / p.z), intrinsics) - observed).norm_squared()
            }).sum::<f64>();
            if best.as_ref().is_none_or(|(old, _)| error < *old) { best = Some((error, pose)); }
        }
    });
    let (squared_error, pose) = best.ok_or_else(|| format!("camera {camera_id}: no valid IR constellation correspondence"))?;
    let rotation_binding = pose.rotation.to_rotation_matrix();
    let rotation = rotation_binding.matrix();
    let t = pose.translation.vector;
    Ok(ExtrinsicEntry {
        camera_id,
        r: (0..3).map(|row| (0..3).map(|col| rotation[(row, col)]).collect()).collect(),
        t: vec![t.x * 1000.0, t.y * 1000.0, t.z * 1000.0], // solve in m, saved rig is mm
        reproj_error: (squared_error / world.len() as f64).sqrt(),
    })
}

fn solve_planar_pose(
    camera_id: u8,
    pixels: &[Pt2],
    cols: i32,
    rows: i32,
    square_size_mm: f64,
    intrinsics: SavedIntrinsics,
) -> Result<ExtrinsicEntry, String> {
    if pixels.len() != (cols * rows) as usize {
        return Err(format!(
            "camera {camera_id}: expected {} corners, got {}",
            cols * rows,
            pixels.len()
        ));
    }
    let square_size_m = square_size_mm / 1000.0;
    let board = (0..rows)
        .flat_map(|row| {
            (0..cols).map(move |col| {
                Pt2::new(
                    f64::from(col) * square_size_m,
                    f64::from(row) * square_size_m,
                )
            })
        })
        .collect::<Vec<_>>();
    let normalized = pixels
        .iter()
        .copied()
        .map(|pixel| undistort_pixel(pixel, intrinsics))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("camera {camera_id}: {error}"))?;
    let homography = dlt_homography(&board, &normalized)
        .map_err(|error| format!("camera {camera_id}: estimate homography: {error}"))?;
    let pose = estimate_planar_pose_from_h(&Mat3::identity(), &homography)
        .map_err(|error| format!("camera {camera_id}: recover planar pose: {error}"))?;

    let rotation_binding = pose.rotation.to_rotation_matrix();
    let rotation = rotation_binding.matrix();
    let translation = pose.translation.vector;
    if translation.z <= 0.0 {
        return Err(format!(
            "camera {camera_id}: checkerboard is behind the camera"
        ));
    }

    let squared_error = board
        .iter()
        .zip(pixels)
        .map(|(board_point, observed)| {
            let camera_point = pose.transform_point(&vision_calibration::core::Pt3::new(
                board_point.x,
                board_point.y,
                0.0,
            ));
            let normalized = Pt2::new(
                camera_point.x / camera_point.z,
                camera_point.y / camera_point.z,
            );
            (project_pixel(normalized, intrinsics) - observed).norm_squared()
        })
        .sum::<f64>();

    Ok(ExtrinsicEntry {
        camera_id,
        r: (0..3)
            .map(|row| (0..3).map(|col| rotation[(row, col)]).collect())
            .collect(),
        t: vec![translation.x * 1000.0, translation.y * 1000.0, translation.z * 1000.0], // solve in m, saved rig is mm
        reproj_error: (squared_error / pixels.len() as f64).sqrt(),
    })
}

pub fn solve(request: &ExtrinsicRequest) -> Result<ExtrinsicSolution, String> {
    request.validate()?;
    solve_with_intrinsics(request, &load_saved_intrinsics()?)
}

fn solve_with_intrinsics(request: &ExtrinsicRequest, saved: &serde_json::Value) -> Result<ExtrinsicSolution, String> {
    let mut extrinsics = Vec::with_capacity(request.frames.len());

    for frame in &request.frames {
        let intrinsics = parse_intrinsics(saved, frame.camera_id)?;
        let image = decode_jpeg(frame)?;
        validate_image_size(saved, frame.camera_id, &image)?;
        let entry = match request.target {
            ExtrinsicTarget::IrConstellation => solve_constellation_pose(
                frame.camera_id,
                &image,
                &request.constellation_points_mm,
                intrinsics,
            )?,
            target => {
                let mut pixels = detect_exact_board(&image.to_luma8(), request.cols, request.rows)
                    .map_err(|error| format!("camera {}: {error}", frame.camera_id))?;
                if matches!(target, ExtrinsicTarget::CheckerboardMagenta) {
                    let marker = magenta_centroid(&image).ok_or_else(|| format!(
                        "camera {}: magenta origin marker not detected",
                        frame.camera_id
                    ))?;
                    pixels = orient_to_magenta(pixels, request.cols, request.rows, marker);
                }
                solve_planar_pose(
                    frame.camera_id,
                    &pixels,
                    request.cols,
                    request.rows,
                    request.square_size_mm,
                    intrinsics,
                )?
            }
        };
        extrinsics.push(entry);
    }
    extrinsics.sort_by_key(|entry| entry.camera_id);

    let solution = ExtrinsicSolution {
        world: "checkerboard".into(),
        n_images: extrinsics.len(),
        extrinsics,
    };
    Ok(solution)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(frames: Vec<(u8, &str)>) -> ExtrinsicRequest {
        ExtrinsicRequest {
            target: ExtrinsicTarget::CheckerboardAmbiguous,
            cols: 9,
            rows: 7,
            square_size_mm: 30.0,
            constellation_points_mm: Vec::new(),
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
    fn bright_blobs_finds_every_led_largest_first() {
        let mut img = image::GrayImage::new(64, 48);
        for (cx, cy, r, v) in [(10u32, 10u32, 1u32, 70u8), (40, 20, 3, 250), (20, 40, 2, 250)] {
            for y in cy - r..=cy + r { for x in cx - r..=cx + r { img.put_pixel(x, y, image::Luma([v])); } }
        }
        img.put_pixel(60, 5, image::Luma([20])); // JPEG-level noise must not count
        let found = bright_blobs(&image::DynamicImage::ImageLuma8(img));
        let at: Vec<(i64, i64)> = found.iter().map(|(_, p)| (p.x.round() as i64, p.y.round() as i64)).collect();
        assert_eq!(at, vec![(40, 20), (20, 40), (10, 10)]);
    }

    #[test]
    fn synthetic_gaussian_leds_survive_noise_and_imbalance() {
        let leds = [(18.2, 19.7), (57.4, 42.3), (98.6, 18.4), (132.3, 52.6)];
        for peaks in [[210.0, 190.0, 255.0, 220.0], [60.0, 120.0, 240.0, 255.0]] {
            let mut img = image::GrayImage::from_pixel(160, 80, image::Luma([5]));
            for y in 0..80 { for x in 0..160 {
                let v = leds.iter().zip(peaks).map(|(&(cx, cy), peak)| {
                    peak * (-((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)) / 8.0).exp()
                }).sum::<f64>();
                // Deterministic sparse salt below the connected-component area gate.
                let noise = if (x * 7919 + y * 104729) % 3797 == 0 { 255.0 } else { 0.0 };
                img.put_pixel(x, y, image::Luma([(5.0_f64 + v + noise).min(255.0).round() as u8]));
            }}
            let found = bright_blobs(&image::DynamicImage::ImageLuma8(img));
            assert_eq!(found.len(), leds.len(), "unexpected blobs: {found:?}");
            for (cx, cy) in leds {
                let error = found.iter().map(|(_, p)| ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt())
                    .fold(f64::INFINITY, f64::min);
                assert!(error < 0.3, "LED at ({cx},{cy}) centroid error {error}");
            }
        }
    }

    #[test]
    fn synthetic_constellation_recovers_pose() {
        let intrinsics = SavedIntrinsics { k: [[800.0, 0.0, 320.0], [0.0, 800.0, 240.0], [0.0, 0.0, 1.0]], dist: [0.0; 5] };
        let points = [[-70.0, -40.0, 0.0], [60.0, -35.0, 20.0], [-45.0, 60.0, 35.0], [75.0, 65.0, -25.0], [5.0, 10.0, 55.0]];
        let pose = vision_calibration::core::Iso3::translation(0.03, -0.02, 0.85)
            * vision_calibration::core::Iso3::rotation(vision_calibration::core::Vec3::new(0.09, -0.07, 0.04));
        let mut img = image::GrayImage::from_pixel(640, 480, image::Luma([5]));
        for (index, p) in points.iter().enumerate() {
            let q = pose.transform_point(&Pt3::new(p[0] / 1000.0, p[1] / 1000.0, p[2] / 1000.0));
            let pixel = project_pixel(Pt2::new(q.x / q.z, q.y / q.z), intrinsics);
            for y in (pixel.y as u32 - 5)..=(pixel.y as u32 + 5) {
                for x in (pixel.x as u32 - 5)..=(pixel.x as u32 + 5) {
                    let value = 5.0 + (210.0 - index as f64 * 35.0)
                        * (-((x as f64 - pixel.x).powi(2) + (y as f64 - pixel.y).powi(2)) / 8.0).exp();
                    img.put_pixel(x, y, image::Luma([value.round() as u8]));
                }
            }
        }
        let solved = solve_constellation_pose(2, &image::DynamicImage::ImageLuma8(img), &points, intrinsics).unwrap();
        assert!(solved.reproj_error < 0.5, "reprojection: {} t={:?} r={:?}", solved.reproj_error, solved.t, solved.r);
        for axis in 0..3 {
            assert!((solved.t[axis] - 1000.0 * pose.translation.vector[axis]).abs() < 10.0, "translation (mm): {:?}", solved.t);
            for col in 0..3 {
                let expected = pose.rotation.to_rotation_matrix().matrix()[(axis, col)];
                assert!((solved.r[axis][col] - expected).abs() < 0.03, "rotation: {:?}", solved.r);
            }
        }
    }

    #[test]
    fn still_solve_rejects_intrinsics_resolution_mismatch() {
        use base64::Engine as _;
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(320, 240).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        let frame = ExtrinsicFrame { camera_id: 2, jpeg_base64: base64::engine::general_purpose::STANDARD.encode(jpeg) };
        let request = ExtrinsicRequest { target: ExtrinsicTarget::CheckerboardAmbiguous, cols: 9, rows: 7,
            square_size_mm: 30.0, constellation_points_mm: Vec::new(), frames: vec![frame] };
        let saved = serde_json::json!({"2": {"k": [[500.0, 0.0, 160.0], [0.0, 500.0, 120.0], [0.0, 0.0, 1.0]],
            "dist": [0.0, 0.0, 0.0, 0.0, 0.0], "image_size": [640, 480]}});
        let error = solve_with_intrinsics(&request, &saved).unwrap_err();
        assert!(error.contains("JPEG is 320x240 but saved intrinsics are 640x480"), "{error}");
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
    fn synthetic_planar_pose_uses_saved_intrinsics_and_distortion() {
        let intrinsics = SavedIntrinsics {
            k: [[820.0, 0.0, 320.0], [0.0, 805.0, 240.0], [0.0, 0.0, 1.0]],
            dist: [0.04, -0.015, 0.001, -0.0008, 0.002],
        };
        let pose = vision_calibration::core::Iso3::translation(0.08, -0.04, 0.9)
            * vision_calibration::core::Iso3::rotation(vision_calibration::core::Vec3::new(
                0.12, -0.09, 0.04,
            ));
        let cols = 9;
        let rows = 7;
        let square_size_mm = 30.0;
        let pixels = (0..rows)
            .flat_map(|row| {
                (0..cols).map(move |col| {
                    let point = pose.transform_point(&vision_calibration::core::Pt3::new(
                        col as f64 * square_size_mm / 1000.0,
                        row as f64 * square_size_mm / 1000.0,
                        0.0,
                    ));
                    project_pixel(Pt2::new(point.x / point.z, point.y / point.z), intrinsics)
                })
            })
            .collect::<Vec<_>>();

        let solved = solve_planar_pose(3, &pixels, cols, rows, square_size_mm, intrinsics).unwrap();
        assert!(solved.reproj_error < 1.0e-5, "{}", solved.reproj_error);
        // Saved in mm, like every other writer of last-solution.json.
        assert!((solved.t[0] - 80.0).abs() < 1.0e-2);
        assert!((solved.t[1] + 40.0).abs() < 1.0e-2);
        assert!((solved.t[2] - 900.0).abs() < 1.0e-2);
    }

    #[test]
    fn negative_control_wrong_intrinsics_raise_reprojection_error() {
        let true_intrinsics = SavedIntrinsics {
            k: [[800.0, 0.0, 320.0], [0.0, 790.0, 240.0], [0.0, 0.0, 1.0]],
            dist: [0.03, -0.01, 0.001, -0.001, 0.0],
        };
        let pose = vision_calibration::core::Iso3::translation(0.04, -0.02, 0.85)
            * vision_calibration::core::Iso3::rotation(vision_calibration::core::Vec3::new(
                0.1, -0.07, 0.03,
            ));
        let pixels = (0..7)
            .flat_map(|row| {
                (0..9).map(move |col| {
                    let point = pose.transform_point(&vision_calibration::core::Pt3::new(
                        col as f64 * 0.03,
                        row as f64 * 0.03,
                        0.0,
                    ));
                    project_pixel(
                        Pt2::new(point.x / point.z, point.y / point.z),
                        true_intrinsics,
                    )
                })
            })
            .collect::<Vec<_>>();
        let correct = solve_planar_pose(0, &pixels, 9, 7, 30.0, true_intrinsics).unwrap();
        let wrong = solve_planar_pose(
            0,
            &pixels,
            9,
            7,
            30.0,
            SavedIntrinsics {
                k: [[650.0, 0.0, 280.0], [0.0, 650.0, 210.0], [0.0, 0.0, 1.0]],
                dist: [0.0; 5],
            },
        )
        .unwrap();
        assert!(correct.reproj_error < 1.0e-5);
        assert!(wrong.reproj_error > 0.1);
    }

    #[test]
    fn tracking_intrinsics_match_resolution_and_reject_ambiguity() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mocap-calibration-test-{}-{suffix}",
            std::process::id()
        ));
        let directory = root.join("calibrations");
        fs::create_dir_all(&directory).unwrap();
        let qvga = directory.join("node-1-qvga.json");
        let vga = directory.join("node-1-vga.json");
        let duplicate = directory.join("node-1-copy.json");
        let record = |resolution: &str, focal: f64| {
            serde_json::json!({"node_id":1, "resolution":resolution,
            "solution":{"k":[[focal,0,160],[0,focal,120],[0,0,1]]}})
            .to_string()
        };
        fs::write(&qvga, record("qvga", 500.0)).unwrap();
        fs::write(&vga, record("vga", 1000.0)).unwrap();
        let selected = load_saved_intrinsics_at_resolution(&root, "qvga").unwrap();
        assert_eq!(selected["1"]["k"][0][0], 500.0);
        assert!(load_saved_intrinsics_at_resolution(&root, "hd").is_err());
        assert!(load_saved_intrinsics_for_tracking(&root).is_err());
        fs::write(&duplicate, record("qvga", 600.0)).unwrap();
        assert!(load_saved_intrinsics_at_resolution(&root, "qvga").is_err());
        for file in [qvga, vga, duplicate] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(directory).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
