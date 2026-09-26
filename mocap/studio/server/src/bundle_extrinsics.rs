//! Wand / constellation bundle calibration for any marker count (1..N).
//! Each marker observation is a point track. Unknowns: camera poses plus one
//! 3D point per (tick, marker). Known inter-marker distances fix the scale
//! (with 1 marker, the scale comes from `baseline_mm`).
//! Init: 8-point essential matrix vs the reference camera. Refinement: LM
//! with a per-tick Schur complement.
use std::collections::HashMap;

use nalgebra::{Matrix3, Matrix6, Rotation3, SMatrix, Vector3, Vector6};

use crate::world_origin::{fit_frame, rebase, triangulate, Pose};

type Mat3 = Matrix3<f64>;
type Vec3 = Vector3<f64>;

/// One undistorted, normalized marker observation (x/z, y/z).
#[derive(Clone, Copy, Debug)]
pub struct Obs { pub camera: u8, pub marker: usize, pub xy: [f64; 2] }

#[derive(Debug)]
pub struct BundleSolution {
    /// World -> camera poses, metres, with per-camera reprojection RMS in px.
    pub cameras: Vec<(u8, Pose, f64)>,
    pub rms_px: f64,
    pub notes: Vec<String>,
}

fn to_pose(r: &Mat3, t: &Vec3) -> Pose {
    Pose { r: vision_calibration::core::Mat3::from_iterator(r.iter().copied()), t: vision_calibration::core::Vec3::new(t.x, t.y, t.z) }
}
fn from_pose(p: &Pose) -> (Mat3, Vec3) {
    (Mat3::from_iterator(p.r.iter().copied()), Vec3::new(p.t.x, p.t.y, p.t.z))
}

/// Essential matrix from normalized correspondences (x_ref, x_cam), decomposed
/// to (R, t) with |t| = 1, chosen by cheirality. Needs >= 8 pairs.
fn relative_pose(pairs: &[([f64; 2], [f64; 2])]) -> Option<(Mat3, Vec3)> {
    if pairs.len() < 8 { return None; }
    let mut ata = SMatrix::<f64, 9, 9>::zeros();
    for (a, b) in pairs {
        let row = SMatrix::<f64, 1, 9>::from_row_slice(&[
            b[0] * a[0], b[0] * a[1], b[0], b[1] * a[0], b[1] * a[1], b[1], a[0], a[1], 1.0,
        ]);
        ata += row.transpose() * row;
    }
    let eig = ata.symmetric_eigen();
    let (idx, _) = eig.eigenvalues.iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1))?;
    let e = Mat3::from_row_slice(eig.eigenvectors.column(idx).as_slice());
    let svd = e.svd(true, true);
    let (mut u, mut vt) = (svd.u?, svd.v_t?);
    if u.determinant() < 0.0 { u = -u; }
    if vt.determinant() < 0.0 { vt = -vt; }
    let w = Mat3::new(0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0);
    let t = u.column(2).into_owned();
    let candidates = [(u * w * vt, t), (u * w * vt, -t), (u * w.transpose() * vt, t), (u * w.transpose() * vt, -t)];
    let identity = to_pose(&Mat3::identity(), &Vec3::zeros());
    candidates.into_iter().max_by_key(|(r, t)| {
        let other = to_pose(r, t);
        pairs.iter().filter(|(a, b)| {
            triangulate(&[(identity, *a), (other, *b)]).is_some_and(|p| {
                let p = Vec3::new(p.x, p.y, p.z);
                p.z > 0.0 && (r * p + t).z > 0.0
            })
        }).count()
    })
}

/// Camera-centre-free helper: the triangulated point for one (tick, marker)
/// using every camera that has a pose so far.
fn triangulate_key(obs: &[Obs], marker: usize, poses: &HashMap<u8, (Mat3, Vec3)>) -> Option<Vec3> {
    let rays: Vec<(Pose, [f64; 2])> = obs.iter()
        .filter(|o| o.marker == marker)
        .filter_map(|o| poses.get(&o.camera).map(|(r, t)| (to_pose(r, t), o.xy)))
        .collect();
    triangulate(&rays).map(|p| Vec3::new(p.x, p.y, p.z))
}

/// Median, for robust ratios.
fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() { return None; }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

fn rodrigues(w: &Vec3) -> Mat3 { *Rotation3::new(*w).matrix() }

fn skew(v: &Vec3) -> Mat3 { Mat3::new(0.0, -v.z, v.y, v.z, 0.0, -v.x, -v.y, v.x, 0.0) }

/// Poses of every camera co-visible with the reference, in the reference
/// camera frame, at arbitrary scale (|t_first| = 1).
fn initialize(ticks: &[Vec<Obs>], reference: u8, cameras: &[u8], notes: &mut Vec<String>) -> HashMap<u8, (Mat3, Vec3)> {
    let pairs_with = |cam: u8| -> Vec<([f64; 2], [f64; 2])> {
        ticks.iter().flat_map(|tick| tick.iter().filter(|o| o.camera == cam).filter_map(move |o| {
            tick.iter().find(|r| r.camera == reference && r.marker == o.marker).map(|r| (r.xy, o.xy))
        })).collect()
    };
    let mut order: Vec<(u8, Vec<([f64; 2], [f64; 2])>)> = cameras.iter().filter(|c| **c != reference).map(|c| (*c, pairs_with(*c))).collect();
    order.sort_by_key(|(_, p)| std::cmp::Reverse(p.len()));
    let mut poses = HashMap::from([(reference, (Mat3::identity(), Vec3::zeros()))]);
    for (cam, pairs) in order {
        let Some((r, t_dir)) = relative_pose(&pairs) else {
            notes.push(format!("camera {cam}: fewer than 8 marker sightings shared with camera {reference}; skipped"));
            continue;
        };
        if poses.len() == 1 { poses.insert(cam, (r, t_dir)); continue; }
        // ponytail: chained only through the reference camera; add pairwise
        // chaining when a camera never shares view with the reference.
        // Scale s so that x_cam ~ R X + s t_dir for already-triangulated X.
        let (mut num, mut den) = (0.0, 0.0);
        for tick in ticks {
            for o in tick.iter().filter(|o| o.camera == cam) {
                let Some(x) = triangulate_key(tick, o.marker, &poses) else { continue };
                let ray = skew(&Vec3::new(o.xy[0], o.xy[1], 1.0));
                let (a, b) = (ray * (r * x), ray * t_dir);
                num -= a.dot(&b);
                den += b.dot(&b);
            }
        }
        if den > 0.0 { poses.insert(cam, (r, t_dir * (num / den))); }
    }
    poses
}

const HUBER_PX: f64 = 1.5;

fn huber_weight(e_px: f64) -> f64 { if e_px <= HUBER_PX { 1.0 } else { HUBER_PX / e_px } }

/// d(x/z, y/z)/dp for p in camera frame.
fn proj_jac(p: &Vec3) -> SMatrix<f64, 2, 3> {
    SMatrix::<f64, 2, 3>::new(1.0 / p.z, 0.0, -p.x / (p.z * p.z), 0.0, 1.0 / p.z, -p.y / (p.z * p.z))
}

/// Gauss-Newton refine of one camera pose against fixed points (left perturbation).
pub(crate) fn refine_camera(pose: &mut (Mat3, Vec3), sights: &[(Vec3, [f64; 2])], f: f64) {
    refine_camera_iters(pose, sights, f, 5);
}

pub(crate) fn refine_camera_iters(pose: &mut (Mat3, Vec3), sights: &[(Vec3, [f64; 2])], f: f64, iters: usize) {
    for _ in 0..iters {
        let (mut h, mut g) = (Matrix6::<f64>::zeros(), Vector6::<f64>::zeros());
        for (x, xy) in sights {
            let rx = pose.0 * x;
            let p = rx + pose.1;
            if p.z <= 1e-6 { continue; }
            let e = nalgebra::Vector2::new(p.x / p.z - xy[0], p.y / p.z - xy[1]);
            let w = huber_weight(f * e.norm());
            let mut j = SMatrix::<f64, 2, 6>::zeros();
            let jp = proj_jac(&p);
            j.fixed_view_mut::<2, 3>(0, 0).copy_from(&(jp * -skew(&rx)));
            j.fixed_view_mut::<2, 3>(0, 3).copy_from(&jp);
            h += w * j.transpose() * j;
            g += w * j.transpose() * e;
        }
        for i in 0..6 { h[(i, i)] *= 1.0 + 1e-3; }
        let Some(d) = h.lu().solve(&-g) else { return };
        let dr = rodrigues(&Vec3::new(d[0], d[1], d[2]));
        pose.0 = dr * pose.0;
        pose.1 = dr * pose.1 + Vec3::new(d[3], d[4], d[5]);
        if d.norm() < 1e-10 { break; }
    }
}

/// Gauss-Newton refine of one point against fixed cameras.
fn refine_point(x: &mut Vec3, rays: &[((Mat3, Vec3), [f64; 2], f64)]) {
    for _ in 0..5 {
        let (mut h, mut g) = (Mat3::zeros(), Vec3::zeros());
        for ((r, t), xy, f) in rays {
            let p = r * *x + t;
            if p.z <= 1e-6 { continue; }
            let e = nalgebra::Vector2::new(p.x / p.z - xy[0], p.y / p.z - xy[1]);
            let j = proj_jac(&p) * r;
            let w = huber_weight(f * e.norm());
            h += w * j.transpose() * j;
            g += w * j.transpose() * e;
        }
        let Some(d) = h.lu().solve(&-g) else { return };
        *x += d;
        if d.norm() < 1e-12 { break; }
    }
}

/// Solve camera extrinsics from synchronized marker ticks.
/// - `markers_mm`: calibrator marker coordinates in its own frame, any count >= 1.
///   Inter-marker distances set the scale, and the world frame is fitted to
///   the calibrator at `origin_tick`.
/// - `focal`: per-camera focal length in px (for pixel-unit errors/Huber).
/// - `baseline_mm`: scale for a single-marker wand (reference-to-farthest camera).
pub fn solve_bundle(
    markers_mm: &[[f64; 3]],
    ticks: &[Vec<Obs>],
    focal: &HashMap<u8, f64>,
    origin_tick: usize,
    baseline_mm: Option<f64>,
) -> Result<BundleSolution, String> {
    if markers_mm.is_empty() { return Err("calibrator needs at least 1 marker".into()); }
    let mut notes = Vec::new();
    let mut seen: HashMap<u8, usize> = HashMap::new();
    for o in ticks.iter().flatten() { *seen.entry(o.camera).or_default() += 1; }
    let mut cameras: Vec<u8> = seen.keys().copied().collect();
    cameras.sort();
    if cameras.len() < 2 { return Err("need marker sightings from at least 2 cameras".into()); }
    let reference = *cameras.iter().max_by_key(|c| seen[c]).unwrap();
    let mut poses = initialize(ticks, reference, &cameras, &mut notes);
    if poses.len() < 2 { return Err(format!("no camera shares 8+ marker sightings with camera {reference}")); }

    // ponytail: alternating resection/intersection instead of joint LM; converges
    // slower on weak geometry. Switch to joint LM + Schur if RMS stalls on real data.
    let mut points: Vec<Vec<Option<Vec3>>> = vec![vec![None; markers_mm.len()]; ticks.len()];
    for _round in 0..120 {
        for (k, tick) in ticks.iter().enumerate() {
            for m in 0..markers_mm.len() {
                let rays: Vec<_> = tick.iter().filter(|o| o.marker == m)
                    .filter_map(|o| poses.get(&o.camera).map(|p| (*p, o.xy, focal[&o.camera]))).collect();
                if rays.len() < 2 { points[k][m] = None; continue; }
                let mut x = points[k][m].or_else(|| triangulate_key(tick, m, &poses)).unwrap_or_default();
                refine_point(&mut x, &rays);
                points[k][m] = Some(x);
            }
        }
        for cam in cameras.iter().filter(|c| **c != reference) {
            let Some(pose) = poses.get_mut(cam) else { continue };
            let sights: Vec<_> = ticks.iter().enumerate().flat_map(|(k, tick)| {
                let pts = &points[k];
                tick.iter().filter(|o| o.camera == *cam).filter_map(move |o| pts[o.marker].map(|x| (x, o.xy)))
            }).collect();
            refine_camera(pose, &sights, focal[cam]);
        }
    }
    finish(markers_mm, ticks, focal, origin_tick, baseline_mm, reference, poses, points, notes)
}

#[allow(clippy::too_many_arguments)]
fn finish(
    markers_mm: &[[f64; 3]], ticks: &[Vec<Obs>], focal: &HashMap<u8, f64>, origin_tick: usize,
    baseline_mm: Option<f64>, reference: u8, mut poses: HashMap<u8, (Mat3, Vec3)>,
    mut points: Vec<Vec<Option<Vec3>>>, mut notes: Vec<String>,
) -> Result<BundleSolution, String> {
    let body: Vec<Vec3> = markers_mm.iter().map(|p| Vec3::new(p[0], p[1], p[2]) / 1000.0).collect();
    // Scale: known marker spacing, else the requested camera baseline.
    let mut ratios = Vec::new();
    for pts in &points {
        for i in 0..body.len() {
            for j in i + 1..body.len() {
                if let (Some(a), Some(b)) = (pts[i], pts[j]) {
                    let seen = (a - b).norm();
                    if seen > 1e-9 { ratios.push((body[i] - body[j]).norm() / seen); }
                }
            }
        }
    }
    let scale = match median(ratios) {
        Some(s) => s,
        None => {
            let far = poses.values().map(|(r, t)| (r.transpose() * t).norm()).fold(0.0, f64::max);
            let want = baseline_mm.unwrap_or(1000.0) / 1000.0;
            notes.push(format!("single marker: scale unobservable; set reference-to-farthest camera = {:.0} mm", want * 1000.0));
            want / far.max(1e-12)
        }
    };
    for (_, t) in poses.values_mut() { *t *= scale; }
    for x in points.iter_mut().flatten().flatten() { *x *= scale; }

    // Reprojection RMS (similarity-invariant, so measured before re-basing).
    let mut per_cam: HashMap<u8, (f64, usize)> = HashMap::new();
    for (k, tick) in ticks.iter().enumerate() {
        for o in tick {
            let (Some((r, t)), Some(x)) = (poses.get(&o.camera), points[k][o.marker]) else { continue };
            let p = r * x + t;
            let f = focal[&o.camera];
            let e = (f * (p.x / p.z - o.xy[0])).hypot(f * (p.y / p.z - o.xy[1]));
            let s = per_cam.entry(o.camera).or_default();
            s.0 += e * e;
            s.1 += 1;
        }
    }
    let (sum, n) = per_cam.values().fold((0.0, 0), |a, s| (a.0 + s.0, a.1 + s.1));
    let rms_px = (sum / n.max(1) as f64).sqrt();
    if rms_px > 5.0 { return Err(format!("bundle did not converge: RMS {rms_px:.2} px")); }

    // World frame = calibrator pose at origin_tick; "up" = mean camera up.
    let at = points.get(origin_tick).ok_or("origin tick out of range")?;
    let (b, s): (Vec<Vec3>, Vec<Vec3>) = body.iter().zip(at).filter_map(|(b, s)| s.map(|s| (*b, s))).unzip();
    if s.is_empty() { return Err(format!("origin tick {origin_tick}: calibrator not seen by 2+ cameras")); }
    if s.len() < body.len() { notes.push(format!("origin tick: only {}/{} markers visible", s.len(), body.len())); }
    let up = poses.values().map(|(r, _)| r.transpose() * Vec3::new(0.0, -1.0, 0.0)).sum::<Vec3>().normalize();
    let (rot, trans, note) = fit_frame(&b, &s, up);
    notes.extend(note);
    let ids: Vec<u8> = { let mut v: Vec<u8> = poses.keys().copied().collect(); v.sort(); v };
    let rebased = rebase(&ids.iter().map(|c| to_pose(&poses[c].0, &poses[c].1)).collect::<Vec<_>>(), rot, trans);
    let cameras = ids.iter().zip(rebased).map(|(c, p)| {
        let (s, n) = per_cam.get(c).copied().unwrap_or_default();
        (*c, p, (s / n.max(1) as f64).sqrt())
    }).collect();
    let _ = reference;
    Ok(BundleSolution { cameras, rms_px, notes })
}

/// One camera's detections from one IRP1 packet, already normalized
/// (undistorted x/z, y/z).
#[derive(Clone, Debug)]
pub struct Packet { pub camera: u8, pub capture_us: u64, pub points: Vec<[f64; 2]> }

/// Marker order along a straight-line calibrator: indices sorted by position
/// along the line, or None when the markers are not collinear.
fn line_order(markers_mm: &[[f64; 3]]) -> Option<Vec<f64>> {
    let p: Vec<Vec3> = markers_mm.iter().map(|m| Vec3::new(m[0], m[1], m[2])).collect();
    let dir = (p[p.len() - 1] - p[0]).try_normalize(1e-9)?;
    p.iter().all(|x| (x - p[0]).cross(&dir).norm() < 1.0).then(|| p.iter().map(|x| (x - p[0]).dot(&dir)).collect())
}

/// Label one packet's blobs as calibrator markers, or None when ambiguous.
/// 1 marker: the single blob. Straight line of 3+: order along the image line,
/// with the direction picked by matching the unequal gap pattern.
pub fn label(points: &[[f64; 2]], markers_mm: &[[f64; 3]]) -> Option<Vec<[f64; 2]>> {
    if points.len() != markers_mm.len() { return None; }
    if points.len() == 1 { return Some(points.to_vec()); }
    let along = line_order(markers_mm)?;
    if along.len() < 3 { return None; }
    // Principal image direction = the farthest pair.
    let (mut a, mut b, mut best) = (0, 0, -1.0);
    for i in 0..points.len() { for j in i + 1..points.len() {
        let d = (points[i][0] - points[j][0]).hypot(points[i][1] - points[j][1]);
        if d > best { (a, b, best) = (i, j, d); }
    } }
    let dir = [(points[b][0] - points[a][0]) / best, (points[b][1] - points[a][1]) / best];
    let mut idx: Vec<(f64, usize)> = points.iter().enumerate()
        .map(|(k, p)| ((p[0] - points[a][0]) * dir[0] + (p[1] - points[a][1]) * dir[1], k)).collect();
    idx.sort_by(|x, y| x.0.total_cmp(&y.0));
    if along.windows(2).any(|w| w[1] <= w[0]) { return None; } // markers must be listed in line order
    let n = points.len();
    let u: Vec<f64> = idx.iter().map(|(t, _)| (t - idx[0].0) / (idx[n - 1].0 - idx[0].0)).collect();
    let body: Vec<f64> = along.iter().map(|x| (x - along[0]) / (along[n - 1] - along[0])).collect();
    // Forward: image j is marker j. Reverse: image j is marker n-1-j, at 1 - body.
    let fwd: f64 = (0..n).map(|j| (u[j] - body[j]).powi(2)).sum();
    let rev: f64 = (0..n).map(|j| (u[j] - (1.0 - body[n - 1 - j])).powi(2)).sum();
    // ponytail: affine gap match; perspective along a steeply foreshortened wand
    // can flip it. Use cross-ratio when real captures show flips.
    if (fwd - rev).abs() < 0.01 { return None; }
    let mut out = vec![[0.0; 2]; points.len()];
    for (k, (_, src)) in idx.iter().enumerate() {
        out[if fwd < rev { k } else { points.len() - 1 - k }] = points[*src];
    }
    Some(out)
}

/// Group packets from different cameras into synchronized ticks (capture
/// stamps within `window_us`), keep ticks seen by 2+ cameras, label markers,
/// and evenly subsample to at most `max_ticks`.
pub fn ticks_from_packets(mut packets: Vec<Packet>, markers_mm: &[[f64; 3]], window_us: u64, max_ticks: usize) -> Vec<Vec<Obs>> {
    packets.sort_by_key(|p| p.capture_us);
    let mut ticks: Vec<Vec<Obs>> = Vec::new();
    let mut start = None::<u64>;
    let mut current: Vec<Obs> = Vec::new();
    for p in packets {
        if start.is_none_or(|s| p.capture_us - s > window_us) {
            if current.iter().map(|o| o.camera).collect::<std::collections::HashSet<_>>().len() >= 2 { ticks.push(std::mem::take(&mut current)); }
            current.clear();
            start = Some(p.capture_us);
        }
        if current.iter().any(|o| o.camera == p.camera) { continue; }
        if let Some(labelled) = label(&p.points, markers_mm) {
            current.extend(labelled.into_iter().enumerate().map(|(marker, xy)| Obs { camera: p.camera, marker, xy }));
        }
    }
    if current.iter().map(|o| o.camera).collect::<std::collections::HashSet<_>>().len() >= 2 { ticks.push(current); }
    if ticks.len() > max_ticks {
        let step = ticks.len() as f64 / max_ticks as f64;
        ticks = (0..max_ticks).map(|k| ticks[(k as f64 * step) as usize].clone()).collect();
    }
    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 11) as f64 / (1u64 << 53) as f64 }
        fn gauss(&mut self) -> f64 { (-2.0 * self.next().max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * self.next()).cos() }
    }

    fn look_at(c: Vec3) -> (Mat3, Vec3) {
        let target = Vec3::new(0.0, 0.0, 1.0);
        let z = (target - c).normalize();
        let x = Vec3::z().cross(&z).normalize();
        let r = Mat3::from_rows(&[x.transpose(), z.cross(&x).transpose(), z.transpose()]);
        (r, -(r * c))
    }

    /// Returns worst camera-centre error (mm) and rotation error (deg) vs truth,
    /// in the calibrator frame at tick 0 (the solver's world).
    fn run(markers_mm: &[[f64; 3]], baseline_mm: Option<f64>, skip_refine: bool) -> (f64, f64, f64) {
        let mut rng = Rng(0x9e3779b97f4a7c15);
        let truth: Vec<(u8, (Mat3, Vec3))> = [(2.2, 0.1, 2.0), (-0.2, 2.1, 2.2), (-2.0, -0.3, 1.9), (0.3, -2.2, 2.1)]
            .iter().enumerate().map(|(i, &(x, y, z))| (i as u8, look_at(Vec3::new(x, y, z)))).collect();
        let body: Vec<Vec3> = markers_mm.iter().map(|p| Vec3::new(p[0], p[1], p[2]) / 1000.0).collect();
        let f = 560.0;
        let focal: HashMap<u8, f64> = truth.iter().map(|(c, _)| (*c, f)).collect();
        let mut ticks = Vec::new();
        let mut body_at_origin = (Mat3::identity(), Vec3::zeros());
        for k in 0..200 {
            let s = k as f64 * 0.05;
            let rot = rodrigues(&Vec3::new(0.6 * s.sin(), 0.5 * (1.3 * s).cos(), 1.7 * s));
            let pos = Vec3::new(0.6 * (0.7 * s).sin(), 0.6 * (0.9 * s).cos(), 1.0 + 0.5 * (1.1 * s).sin());
            if k == 0 { body_at_origin = (rot, pos); }
            let mut tick = Vec::new();
            for (cam, (r, t)) in &truth {
                if k > 0 && *cam != 0 && rng.next() < 0.2 { continue; } // cam 0 = reference (most sightings)
                for (m, b) in body.iter().enumerate() {
                    let p = r * (rot * b + pos) + t;
                    tick.push(Obs { camera: *cam, marker: m, xy: [p.x / p.z + 0.3 * rng.gauss() / f, p.y / p.z + 0.3 * rng.gauss() / f] });
                }
            }
            ticks.push(tick);
        }
        let solved = if skip_refine {
            let mut notes = Vec::new();
            let cams: Vec<u8> = truth.iter().map(|(c, _)| *c).collect();
            let poses = initialize(&ticks, 0, &cams, &mut notes);
            let pts = vec![vec![None; body.len()]; ticks.len()];
            let mut pts = pts;
            for (k, tick) in ticks.iter().enumerate() { for m in 0..body.len() { pts[k][m] = triangulate_key(tick, m, &poses); } }
            finish(markers_mm, &ticks, &focal, 0, baseline_mm, 0, poses, pts, notes).unwrap()
        } else {
            solve_bundle(markers_mm, &ticks, &focal, 0, baseline_mm).unwrap()
        };
        // Gauge-free comparison: for every camera pair, the other camera's centre
        // expressed in this camera's frame (mm) and the relative rotation (deg).
        let _ = body_at_origin;
        let (mut worst_c, mut worst_r) = (0.0f64, 0.0f64);
        let get = |c: u8| -> (Mat3, Vec3) { let (r, t) = truth.iter().find(|(x, _)| *x == c).unwrap().1; (r, t) };
        for (i, pi, _) in &solved.cameras {
            for (j, pj, _) in &solved.cameras {
                if i >= j { continue; }
                let ((ri, ti), (rj, tj)) = (from_pose(pi), from_pose(pj));
                let ((qi, ui), (qj, uj)) = (get(*i), get(*j));
                let rel = |r1: Mat3, t1: Vec3, r2: Mat3, t2: Vec3| r1 * (-(r2.transpose() * t2)) + t1;
                worst_c = worst_c.max((rel(ri, ti, rj, tj) - rel(qi, ui, qj, uj)).norm() * 1000.0);
                let dr = (ri * rj.transpose()) * (qi * qj.transpose()).transpose();
                worst_r = worst_r.max(Rotation3::from_matrix_unchecked(dr).angle().to_degrees());
            }
        }
        assert_eq!(solved.cameras.len(), 4, "notes: {:?}", solved.notes);
        (worst_c, worst_r, solved.rms_px)
    }

    #[test]
    fn bundle_any_marker_count() {
        let cases: [(&str, Vec<[f64; 3]>); 3] = [
            ("4-marker body", vec![[0.0, 0.0, 0.0], [120.0, 0.0, 0.0], [0.0, 90.0, 0.0], [40.0, 30.0, 70.0]]),
            ("3-marker wand", vec![[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [400.0, 0.0, 0.0]]),
            ("2-marker wand", vec![[0.0, 0.0, 0.0], [300.0, 0.0, 0.0]]),
        ];
        for (name, markers) in &cases {
            let (c, r, rms) = run(markers, None, false);
            eprintln!("{name}: centre {c:.2} mm, rot {r:.3} deg, rms {rms:.3} px");
            assert!(c < 5.0 && r < 0.3 && rms < 1.0, "{name}: centre {c} mm rot {r} deg rms {rms}");
        }
    }

    #[test]
    fn bundle_single_marker_up_to_scale() {
        // The baseline from camera 0 to the farthest camera, in truth.
        let c: Vec<Vec3> = [(2.2, 0.1, 2.0), (-0.2, 2.1, 2.2), (-2.0, -0.3, 1.9), (0.3, -2.2, 2.1)].iter().map(|&(x, y, z)| Vec3::new(x, y, z)).collect();
        let far = c.iter().map(|x| (x - c[0]).norm()).fold(0.0, f64::max);
        let (cerr, r, rms) = run(&[[0.0, 0.0, 0.0]], Some(far * 1000.0), false);
        eprintln!("1 marker: centre {cerr:.2} mm, rot {r:.3} deg, rms {rms:.3} px");
        assert!(cerr < 5.0 && r < 0.3 && rms < 1.0, "1 marker: centre {cerr} rot {r} rms {rms}");
    }

    #[test]
    fn wand_labels_follow_the_gap_pattern() {
        let wand = [[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [400.0, 0.0, 0.0]];
        // Shuffled blobs on a line, near end at x=1.0.
        let got = label(&[[1.4, 0.2], [1.0, 0.2], [1.15, 0.2]], &wand).unwrap();
        assert_eq!(got, vec![[1.0, 0.2], [1.15, 0.2], [1.4, 0.2]]);
        // Wand pointing the other way in the image: marker 0 is the end next to the short gap.
        let got = label(&[[0.0, 0.0], [-0.25, 0.0], [-0.4, 0.0]], &wand).unwrap();
        assert_eq!(got, vec![[-0.4, 0.0], [-0.25, 0.0], [0.0, 0.0]]);
        // Equal gaps are ambiguous, 2 markers are ambiguous, wrong count rejects.
        assert!(label(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], &[[0.0; 3], [100.0, 0.0, 0.0], [200.0, 0.0, 0.0]]).is_none());
        assert!(label(&[[0.0, 0.0], [1.0, 0.0]], &[[0.0; 3], [100.0, 0.0, 0.0]]).is_none());
        assert!(label(&[[0.0, 0.0]], &wand).is_none());
        let pk = |camera, capture_us| Packet { camera, capture_us, points: vec![[0.1, 0.1]] };
        let ticks = ticks_from_packets(vec![pk(0, 1000), pk(1, 1300), pk(0, 34000), pk(2, 70000)], &[[0.0; 3]], 5000, 300);
        assert_eq!(ticks.len(), 1, "only the 2-camera group survives");
        assert_eq!(ticks[0].len(), 2);
    }

    #[test]
    fn bundle_negative_control_init_only_is_worse() {
        let (c, r, _) = run(&[[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [400.0, 0.0, 0.0]], None, true);
        eprintln!("init only: centre {c:.2} mm, rot {r:.3} deg");
        assert!(c > 5.0 || r > 0.3, "init-only already within tolerance ({c} mm, {r} deg): the refinement test proves nothing");
    }
}
