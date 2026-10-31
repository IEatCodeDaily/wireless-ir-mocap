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
    /// Reprojection RMS (px) after the first guess, then after every refinement round.
    pub rms_by_round: Vec<f64>,
}

fn to_pose(r: &Mat3, t: &Vec3) -> Pose {
    Pose { r: vision_calibration::core::Mat3::from_iterator(r.iter().copied()), t: vision_calibration::core::Vec3::new(t.x, t.y, t.z) }
}
pub(crate) fn from_pose(p: &Pose) -> (Mat3, Vec3) {
    (Mat3::from_iterator(p.r.iter().copied()), Vec3::new(p.t.x, p.t.y, p.t.z))
}

/// Essential matrix from normalized correspondences (x_ref, x_cam), decomposed
/// to (R, t) with |t| = 1, chosen by cheirality. Needs >= 8 pairs.
/// Hartley-normalized 8-point fit, then projected onto the essential manifold
/// (singular values 1, 1, 0). Without the normalization, a wand that only
/// sweeps a small patch of the image gives an ill-conditioned fit and a wrong pose.
fn relative_pose(pairs: &[([f64; 2], [f64; 2])]) -> Option<(Mat3, Vec3)> {
    if pairs.len() < 8 { return None; }
    // T maps points to zero mean, mean distance sqrt(2).
    let normalizer = |pts: &mut dyn Iterator<Item = [f64; 2]>| -> Mat3 {
        let v: Vec<[f64; 2]> = pts.collect();
        let n = v.len() as f64;
        let (mx, my) = (v.iter().map(|p| p[0]).sum::<f64>() / n, v.iter().map(|p| p[1]).sum::<f64>() / n);
        let spread = v.iter().map(|p| (p[0] - mx).hypot(p[1] - my)).sum::<f64>() / n;
        let s = std::f64::consts::SQRT_2 / spread.max(1e-12);
        Mat3::new(s, 0.0, -s * mx, 0.0, s, -s * my, 0.0, 0.0, 1.0)
    };
    let (ta, tb) = (normalizer(&mut pairs.iter().map(|p| p.0)), normalizer(&mut pairs.iter().map(|p| p.1)));
    let apply = |t: &Mat3, p: [f64; 2]| { let q = t * Vec3::new(p[0], p[1], 1.0); [q.x, q.y] };
    let mut ata = SMatrix::<f64, 9, 9>::zeros();
    for (a0, b0) in pairs {
        let (a, b) = (apply(&ta, *a0), apply(&tb, *b0));
        let row = SMatrix::<f64, 1, 9>::from_row_slice(&[
            b[0] * a[0], b[0] * a[1], b[0], b[1] * a[0], b[1] * a[1], b[1], a[0], a[1], 1.0,
        ]);
        ata += row.transpose() * row;
    }
    let eig = ata.symmetric_eigen();
    let (idx, _) = eig.eigenvalues.iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1))?;
    let e = tb.transpose() * Mat3::from_row_slice(eig.eigenvectors.column(idx).as_slice()) * ta;
    let svd = e.svd(true, true);
    let e = svd.u? * Mat3::from_diagonal(&Vec3::new(1.0, 1.0, 0.0)) * svd.v_t?;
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
    let mut rms_by_round = Vec::new();
    for round in 0..120 {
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
        if round == 0 { rms_by_round.push(reprojection(ticks, focal, &poses, &points).1); }
        for cam in cameras.iter().filter(|c| **c != reference) {
            let Some(pose) = poses.get_mut(cam) else { continue };
            let sights: Vec<_> = ticks.iter().enumerate().flat_map(|(k, tick)| {
                let pts = &points[k];
                tick.iter().filter(|o| o.camera == *cam).filter_map(move |o| pts[o.marker].map(|x| (x, o.xy)))
            }).collect();
            refine_camera(pose, &sights, focal[cam]);
        }
        rms_by_round.push(reprojection(ticks, focal, &poses, &points).1);
    }
    let mut solved = finish(markers_mm, ticks, focal, origin_tick, baseline_mm, reference, poses, points, notes)?;
    solved.rms_by_round = rms_by_round;
    Ok(solved)
}

/// Per-camera (sum of squared px, count) and overall RMS px. Similarity-invariant, so valid before scaling.
fn reprojection(ticks: &[Vec<Obs>], focal: &HashMap<u8, f64>, poses: &HashMap<u8, (Mat3, Vec3)>, points: &[Vec<Option<Vec3>>]) -> (HashMap<u8, (f64, usize)>, f64) {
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
    let rms = (sum / n.max(1) as f64).sqrt();
    (per_cam, rms)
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
    let (per_cam, rms_px) = reprojection(ticks, focal, &poses, &points);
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
    Ok(BundleSolution { cameras, rms_px, notes, rms_by_round: Vec::new() })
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

/// All orderings of 0..n (n! of them).
fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 { return vec![vec![]]; }
    permutations(n - 1).into_iter().flat_map(|p| (0..n).map(move |k| { let mut q = p.clone(); q.insert(k, n - 1); q })).collect()
}

fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }

fn index_pairs(n: usize) -> Vec<(usize, usize)> { (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j))).collect() }

/// Per camera, follow blobs from packet to packet by nearest neighbour. Returns
/// per packet (track id, blobs in that track's fixed order); a new track starts
/// after a gap, a blob-count change, or a jump that could swap two blobs.
fn follow_tracks(packets: &[Packet], n: usize) -> Vec<Option<(usize, Vec<[f64; 2]>)>> {
    let mut last: HashMap<u8, (u64, usize, Vec<[f64; 2]>)> = HashMap::new();
    let mut tracks = 0;
    packets.iter().map(|p| {
        if p.points.len() != n { last.remove(&p.camera); return None; }
        let spacing = index_pairs(n).into_iter().map(|(i, j)| dist2(p.points[i], p.points[j])).fold(f64::INFINITY, f64::min);
        // 100 ms gap / 35% of the closest spacing: beyond either, the blobs could have swapped.
        let follow = last.get(&p.camera).filter(|(t, _, _)| p.capture_us - t < 100_000).and_then(|(_, id, prev)| {
            let mut used = vec![false; n];
            let order: Option<Vec<[f64; 2]>> = prev.iter().map(|q| {
                let j = (0..n).min_by(|&a, &b| dist2(*q, p.points[a]).total_cmp(&dist2(*q, p.points[b])))?;
                if used[j] || dist2(*q, p.points[j]) > 0.35 * spacing { return None; }
                used[j] = true;
                Some(p.points[j])
            }).collect();
            order.map(|o| (*id, o))
        });
        let (id, order) = follow.unwrap_or_else(|| { tracks += 1; (tracks, p.points.clone()) });
        last.insert(p.camera, (p.capture_us, id, order.clone()));
        Some((id, order))
    }).collect()
}

/// Index of the smallest value, if it beats the runner-up by 2x.
fn clear_best(v: impl Iterator<Item = f64>) -> Option<usize> {
    let mut r: Vec<(f64, usize)> = v.enumerate().map(|(k, e)| (e, k)).collect();
    r.sort_by(|a, b| a.0.total_cmp(&b.0));
    (r[0].0.is_finite() && (r.len() == 1 || r[1].0 > 2.0 * r[0].0)).then_some(r[0].1)
}

/// Marker labels for packets (sorted by capture time) of a non-line body, given
/// rough camera poses. One view of 3 points cannot tell an L's arms apart
/// (any triangle is an oblique view of another); two views can. For each
/// synchronized camera pair, the blob pairing that triangulates cleanly gives
/// correspondences, and the 3D spacing that matches the body gives labels.
/// Each blob track takes the labelling most of its pairs vote for.
fn label_by_geometry(packets: &[Packet], markers_mm: &[[f64; 3]], poses: &HashMap<u8, (Mat3, Vec3)>, window_us: u64) -> Vec<Option<Vec<[f64; 2]>>> {
    let n = markers_mm.len();
    // ponytail: brute force over n! orderings per camera pair; fine to 5 markers, slow past that.
    if n > 5 { return vec![None; packets.len()]; }
    let perms = permutations(n);
    let tracked = follow_tracks(packets, n);
    let pairs = index_pairs(n);
    let unit = |d: Vec<f64>| { let m = d.iter().copied().fold(0.0, f64::max).max(1e-12); d.into_iter().map(|x| x / m).collect::<Vec<_>>() };
    let body = unit(pairs.iter().map(|&(i, j)| (0..3).map(|k| (markers_mm[i][k] - markers_mm[j][k]).powi(2)).sum::<f64>().sqrt()).collect());
    let reproj = |x: &Vec3, (r, t): &(Mat3, Vec3), xy: [f64; 2]| { let p = r * x + t; if p.z <= 0.0 { f64::INFINITY } else { (p.x / p.z - xy[0]).hypot(p.y / p.z - xy[1]) } };
    let mut votes: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    let mut start = 0;
    while start < packets.len() {
        let mut end = start;
        while end < packets.len() && packets[end].capture_us - packets[start].capture_us <= window_us { end += 1; }
        let group: Vec<(usize, &Vec<[f64; 2]>, &(Mat3, Vec3))> = (start..end)
            .filter_map(|k| { let (id, order) = tracked[k].as_ref()?; Some((*id, order, poses.get(&packets[k].camera)?)) }).collect();
        for (a, &(ida, oa, pa)) in group.iter().enumerate() {
            for &(idb, ob, pb) in &group[a + 1..] {
                // m[i] = the blob of B that is A's blob i.
                let fits: Vec<Option<(Vec<Vec3>, f64)>> = perms.iter().map(|m| {
                    let xs: Vec<Vec3> = (0..n).map(|i| triangulate(&[(to_pose(&pa.0, &pa.1), oa[i]), (to_pose(&pb.0, &pb.1), ob[m[i]])]).map(|x| Vec3::new(x.x, x.y, x.z))).collect::<Option<_>>()?;
                    let e = (0..n).map(|i| reproj(&xs[i], pa, oa[i]) + reproj(&xs[i], pb, ob[m[i]])).sum();
                    Some((xs, e))
                }).collect();
                let Some(m) = clear_best(fits.iter().map(|f| f.as_ref().map_or(f64::INFINITY, |f| f.1))) else { continue };
                let Some((xs, _)) = &fits[m] else { continue };
                // la[marker] = A's blob index.
                let Some(la) = clear_best(perms.iter().map(|perm| {
                    let seen = unit(pairs.iter().map(|&(i, j)| (xs[perm[i]] - xs[perm[j]]).norm()).collect());
                    seen.iter().zip(&body).map(|(s, b)| (s - b).powi(2)).sum::<f64>()
                })) else { continue };
                let lb: Vec<usize> = perms[la].iter().map(|&i| perms[m][i]).collect();
                let kb = perms.iter().position(|p| *p == lb).expect("composed permutation");
                *votes.entry(ida).or_default().entry(la).or_default() += 1;
                *votes.entry(idb).or_default().entry(kb).or_default() += 1;
            }
        }
        start = end;
    }
    // A track is labelled only by a clear majority (3+ votes, 60%+).
    let winner: HashMap<usize, usize> = votes.into_iter().filter_map(|(id, v)| {
        let total: usize = v.values().sum();
        let (k, top) = v.into_iter().max_by_key(|(_, c)| *c)?;
        (top >= 3 && top * 5 >= total * 3).then_some((id, k))
    }).collect();
    tracked.into_iter().map(|t| {
        let (id, order) = t?;
        winner.get(&id).map(|&k| perms[k].iter().map(|&i| order[i]).collect())
    }).collect()
}

/// Ticks for a wand solve. Straight wands and single markers label per packet.
/// Any other shape first solves rough poses from each packet's blob centroid
/// (a 1-marker bundle: the centroid of the projections is near the projection
/// of the centroid), then labels with `label_by_geometry`.
pub fn wand_ticks(packets: Vec<Packet>, markers_mm: &[[f64; 3]], focal: &HashMap<u8, f64>, window_us: u64, max_ticks: usize) -> Result<Vec<Vec<Obs>>, String> {
    let n = markers_mm.len();
    if n < 3 || line_order(markers_mm).is_some() { return Ok(ticks_from_packets(packets, markers_mm, window_us, max_ticks, None)); }
    let centroids: Vec<Packet> = packets.iter().filter(|p| p.points.len() == n).map(|p| {
        let c = p.points.iter().fold([0.0, 0.0], |s, q| [s[0] + q[0] / n as f64, s[1] + q[1] / n as f64]);
        Packet { camera: p.camera, capture_us: p.capture_us, points: vec![c] }
    }).collect();
    let rough = ticks_from_packets(centroids, &[[0.0; 3]], window_us, max_ticks, None);
    if rough.len() < 20 {
        return Err(format!("only {} synchronized ticks where 2+ cameras each see exactly {n} blobs (need 20)", rough.len()));
    }
    let solved = solve_bundle(&[[0.0; 3]], &rough, focal, 0, Some(1000.0)).map_err(|e| {
        // Usual cause: the wand stayed in a small, flat patch, so camera geometry is unobservable.
        let mut spread: Vec<String> = focal.iter().filter_map(|(c, f)| {
            let xs: Vec<[f64; 2]> = rough.iter().flatten().filter(|o| o.camera == *c).map(|o| o.xy).collect();
            let n = xs.len() as f64;
            if n < 2.0 { return None; }
            let m = xs.iter().fold([0.0, 0.0], |s, p| [s[0] + p[0] / n, s[1] + p[1] / n]);
            let sd = (xs.iter().map(|p| (p[0] - m[0]).powi(2) + (p[1] - m[1]).powi(2)).sum::<f64>() / n).sqrt();
            Some(format!("cam {c} ±{:.0} px", sd * f))
        }).collect();
        spread.sort();
        format!("wand motion too small or too flat to place the cameras ({e}). Coverage: {}. Sweep the whole volume, including toward and away from the cameras.", spread.join(", "))
    })?;
    let poses: HashMap<u8, (Mat3, Vec3)> = solved.cameras.iter().map(|(c, p, _)| (*c, from_pose(p))).collect();
    Ok(ticks_from_packets(packets, markers_mm, window_us, max_ticks, Some(&poses)))
}

/// Group packets from different cameras into synchronized ticks (capture
/// stamps within `window_us`), keep ticks seen by 2+ cameras, label markers,
/// and evenly subsample to at most `max_ticks`.
/// `poses` (rough world -> camera) enables labelling non-line bodies.
pub fn ticks_from_packets(mut packets: Vec<Packet>, markers_mm: &[[f64; 3]], window_us: u64, max_ticks: usize, poses: Option<&HashMap<u8, (Mat3, Vec3)>>) -> Vec<Vec<Obs>> {
    packets.sort_by_key(|p| p.capture_us);
    let mut labels = match poses {
        Some(poses) if markers_mm.len() >= 3 && line_order(markers_mm).is_none() => label_by_geometry(&packets, markers_mm, poses, window_us),
        _ => packets.iter().map(|p| label(&p.points, markers_mm)).collect(),
    }.into_iter();
    let mut ticks: Vec<Vec<Obs>> = Vec::new();
    let mut start = None::<u64>;
    let mut current: Vec<Obs> = Vec::new();
    for p in packets {
        if start.is_none_or(|s| p.capture_us - s > window_us) {
            if current.iter().map(|o| o.camera).collect::<std::collections::HashSet<_>>().len() >= 2 { ticks.push(std::mem::take(&mut current)); }
            current.clear();
            start = Some(p.capture_us);
        }
        let labelled = labels.next().flatten();
        if current.iter().any(|o| o.camera == p.camera) { continue; }
        if let Some(labelled) = labelled {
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
        let ticks = ticks_from_packets(vec![pk(0, 1000), pk(1, 1300), pk(0, 34000), pk(2, 70000)], &[[0.0; 3]], 5000, 300, None);
        assert_eq!(ticks.len(), 1, "only the 2-camera group survives");
        assert_eq!(ticks[0].len(), 2);
    }

    #[test]
    fn l_wand_tracks_label_through_shuffled_blobs() {
        // The rig's L (rigid_bodies.json "Calibrator"), moving and rotating in front of 2 cameras.
        let l = [[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [0.0, 200.0, 0.0]];
        let cams = [look_at(Vec3::new(1.5, 0.2, 2.0)), look_at(Vec3::new(-0.3, 1.6, 2.2))];
        let mut rng = Rng(7);
        let (mut packets, mut truth) = (Vec::new(), Vec::new());
        for k in 0..240u64 {
            let s = k as f64 * 0.03;
            let rot = rodrigues(&Vec3::new(0.3 * s.sin(), 0.4 * s.cos(), 0.8 * s));
            // 3D path: a planar one is degenerate for the essential-matrix init.
            let pos = Vec3::new(0.5 * (0.7 * s).sin(), 0.5 * (0.9 * s).cos(), 1.0 + 0.4 * (1.1 * s).sin());
            for (c, (r, t)) in cams.iter().enumerate() {
                let img: Vec<[f64; 2]> = l.iter().map(|b| { let p = r * (rot * Vec3::new(b[0], b[1], b[2]) / 1000.0 + pos) + t; [p.x / p.z, p.y / p.z] }).collect();
                let mut shuffled = img.clone();
                shuffled.rotate_left((rng.next() * 3.0) as usize); // detector blob order is arbitrary
                packets.push(Packet { camera: c as u8, capture_us: k * 33_333 + c as u64 * 10, points: shuffled });
                truth.push(img);
            }
        }
        let poses: HashMap<u8, (Mat3, Vec3)> = cams.iter().enumerate().map(|(c, p)| (c as u8, *p)).collect();
        let mut sorted: Vec<(Packet, Vec<[f64; 2]>)> = packets.clone().into_iter().zip(truth).collect();
        sorted.sort_by_key(|(p, _)| p.capture_us);
        let (sorted, truth): (Vec<Packet>, Vec<Vec<[f64; 2]>>) = sorted.into_iter().unzip();
        let labels = label_by_geometry(&sorted, &l, &poses, 5_000);
        let labelled = labels.iter().flatten().count();
        assert!(labelled * 10 >= labels.len() * 9, "only {labelled}/{} packets labelled", labels.len());
        for (got, want) in labels.iter().zip(&truth) {
            if let Some(got) = got { assert_eq!(got, want, "L marker order wrong"); }
        }
        // End to end from raw packets (rough poses from blob centroids), and the old path labels nothing.
        let focal: HashMap<u8, f64> = [(0, 560.0), (1, 560.0)].into();
        assert!(wand_ticks(packets.clone(), &l, &focal, 5_000, 300).unwrap().len() >= 100);
        assert!(ticks_from_packets(packets, &l, 5_000, 300, None).is_empty());
    }

    #[test]
    fn bundle_negative_control_init_only_is_worse() {
        let (c, r, _) = run(&[[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [400.0, 0.0, 0.0]], None, true);
        eprintln!("init only: centre {c:.2} mm, rot {r:.3} deg");
        assert!(c > 5.0 || r > 0.3, "init-only already within tolerance ({c} mm, {r} deg): the refinement test proves nothing");
    }
}
