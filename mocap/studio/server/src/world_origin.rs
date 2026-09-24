//! "Set world origin": re-express solved extrinsics so a calibrator placed in
//! the volume becomes the world frame. Works for any marker count:
//! 3+ non-collinear -> origin + full orientation, 2/collinear -> origin + X axis
//! (keeps current up), 1 -> origin only. Scale is never changed.
use vision_calibration::core::{Mat3, Vec3};

/// Camera pose, world -> camera: x_cam = r * x_world + t (metres).
#[derive(Clone, Copy, Debug)]
pub struct Pose { pub r: Mat3, pub t: Vec3 }

impl Pose {
    pub fn center(&self) -> Vec3 { -(self.r.transpose() * self.t) }
}

/// Least-squares intersection of rays (camera centre + undistorted normalized
/// direction). Needs >= 2 non-parallel rays.
pub fn triangulate(rays: &[(Pose, [f64; 2])]) -> Option<Vec3> {
    if rays.len() < 2 { return None; }
    let (mut a, mut b) = (Mat3::zeros(), Vec3::zeros());
    for (pose, n) in rays {
        let d = (pose.r.transpose() * Vec3::new(n[0], n[1], 1.0)).normalize();
        let p = Mat3::identity() - d * d.transpose();
        a += p;
        b += p * pose.center();
    }
    a.lu().solve(&b)
}

/// Rigid transform (rot, trans) with world_point = rot * body_point + trans that
/// best maps `body` (calibrator frame, metres) onto `seen` (current world).
pub fn fit_frame(body: &[Vec3], seen: &[Vec3], current_up: Vec3) -> (Mat3, Vec3, Option<String>) {
    let n = body.len() as f64;
    let (cb, cs) = (body.iter().sum::<Vec3>() / n, seen.iter().sum::<Vec3>() / n);
    if body.len() == 1 {
        return (Mat3::identity(), seen[0] - body[0], Some("1 marker: origin moved, axes kept".into()));
    }
    let mut h = Mat3::zeros();
    for (b, s) in body.iter().zip(seen) { h += (b - cb) * (s - cs).transpose(); }
    let svd = h.svd(true, true);
    let spread = svd.singular_values;
    let collinear = spread[1] < 1e-9 * spread[0].max(1e-12);
    if collinear {
        // Body axis (marker 0 -> 1) maps onto the seen axis; roll comes from current up.
        let (bx, sx) = ((body[1] - body[0]).normalize(), (seen[1] - seen[0]).normalize());
        let frame = |x: Vec3, up: Vec3| -> Option<Mat3> {
            let z = (up - x * x.dot(&up)).try_normalize(1e-6)?;
            Some(Mat3::from_columns(&[x, z.cross(&x), z]))
        };
        let ups = [current_up, Vec3::x(), Vec3::y()];
        let fb = ups.iter().find_map(|u| frame(bx, *u)).unwrap();
        let fs = ups.iter().find_map(|u| frame(sx, *u)).unwrap();
        let rot = fs * fb.transpose();
        return (rot, seen[0] - rot * body[0], Some("collinear markers: roll taken from the current up axis".into()));
    }
    let (u, vt) = (svd.u.unwrap(), svd.v_t.unwrap());
    let mut d = Mat3::identity();
    if (vt.transpose() * u.transpose()).determinant() < 0.0 { d[(2, 2)] = -1.0; }
    let rot = vt.transpose() * d * u.transpose();
    (rot, cs - rot * cb, None)
}

/// New world = calibrator frame. old_world = rot * new_world + trans.
pub fn rebase(poses: &[Pose], rot: Mat3, trans: Vec3) -> Vec<Pose> {
    poses.iter().map(|p| Pose { r: p.r * rot, t: p.r * trans + p.t }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look_at(center: Vec3) -> Pose {
        let z = (-center).normalize();
        let x = Vec3::z().cross(&z).normalize();
        let r = Mat3::from_rows(&[x.transpose(), z.cross(&x).transpose(), z.transpose()]);
        Pose { r, t: -(r * center) }
    }
    fn observe(p: &Pose, w: Vec3) -> [f64; 2] { let c = p.r * w + p.t; [c.x / c.z, c.y / c.z] }

    fn check(body_mm: &[[f64; 3]], expect_exact: bool) -> f64 {
        let rig: Vec<Pose> = [(2.0, 0.0), (0.0, 2.0), (-2.0, 0.3), (0.2, -2.0)]
            .iter().map(|&(x, y)| look_at(Vec3::new(x, y, 1.5))).collect();
        let body: Vec<Vec3> = body_mm.iter().map(|p| Vec3::new(p[0], p[1], p[2]) / 1000.0).collect();
        // Calibrator placed somewhere in the current world, with a yaw.
        let (c, s) = (0.7f64.cos(), 0.7f64.sin());
        let true_rot = Mat3::new(c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0);
        let true_trans = Vec3::new(0.31, -0.22, 0.05);
        let seen: Vec<Vec3> = body.iter().map(|b| {
            let w = true_rot * b + true_trans;
            triangulate(&rig.iter().map(|p| (*p, observe(p, w))).collect::<Vec<_>>()).unwrap()
        }).collect();
        let (rot, trans, _) = fit_frame(&body, &seen, Vec3::z());
        let new_rig = rebase(&rig, rot, trans);
        // In the new world, each marker must re-triangulate onto its body coordinate.
        body.iter().map(|b| {
            let w = true_rot * b + true_trans;
            let got = triangulate(&new_rig.iter().zip(&rig).map(|(n, o)| (*n, observe(o, w))).collect::<Vec<_>>()).unwrap();
            let err = (got - b).norm() * 1000.0;
            if expect_exact { assert!(err < 1.0, "marker off by {err} mm"); }
            err
        }).fold(0.0, f64::max)
    }

    #[test]
    fn world_origin_any_marker_count() {
        check(&[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0], [0.0, 150.0, 0.0], [50.0, 60.0, 80.0]], true);
        check(&[[0.0, 0.0, 0.0], [200.0, 0.0, 0.0], [0.0, 150.0, 0.0]], true);
        // Collinear wand lying flat: roll from the up axis still matches (calibrator yaw only).
        check(&[[0.0, 0.0, 0.0], [150.0, 0.0, 0.0], [400.0, 0.0, 0.0]], true);
        check(&[[0.0, 0.0, 0.0]], true);
    }

    #[test]
    fn world_origin_negative_control() {
        // Wrong label order must NOT reproduce the body: proves the check can fail.
        let rig = [look_at(Vec3::new(2.0, 0.0, 1.5)), look_at(Vec3::new(0.0, 2.0, 1.5))];
        let body = [Vec3::zeros(), Vec3::new(0.2, 0.0, 0.0), Vec3::new(0.0, 0.15, 0.0)];
        let seen: Vec<Vec3> = [body[1], body[0], body[2]].iter().map(|w|
            triangulate(&rig.iter().map(|p| (*p, observe(p, *w))).collect::<Vec<_>>()).unwrap()).collect();
        let (rot, trans, _) = fit_frame(&body, &seen, Vec3::z());
        let worst = body.iter().zip(&seen).map(|(b, s)| (rot * b + trans - s).norm()).fold(0.0, f64::max);
        assert!(worst > 0.05, "mislabelled fit unexpectedly exact: {worst}");
    }
}
