//! 3D tracking math (nalgebra). Receives per-camera centroid sets (IRP1),
//! associates markers across views, triangulates to 3D via ray intersection,
//! and smooths tracks with a constant-velocity Kalman filter.
//!
//! Phase 3 scaffold: the math primitives compile + are unit-testable without
//! OpenCV. Accurate triangulation needs intrinsic + extrinsic camera params
//! from calibration (phase 2); until then these run with whatever params are
//! supplied.

use nalgebra::{Matrix3, Matrix3x6, Matrix6, Vector3, Vector6};

/// A back-projected camera ray (origin + unit direction).
#[derive(Debug, Clone, Copy)]
pub struct Ray {
    pub origin: Vector3<f64>,
    pub dir: Vector3<f64>,
}

/// Least-squares closest point to a set of rays (triangulation). Minimizes
/// sum_i |((p - o_i) - ((p - o_i) . d_i) d_i)|^2, giving
/// sum (I - d_i d_i^T) p = sum (I - d_i d_i^T) o_i.
pub fn intersect_rays(rays: &[Ray]) -> Option<Vector3<f64>> {
    if rays.is_empty() {
        return None;
    }
    let mut a = Matrix3::zeros();
    let mut b = Vector3::zeros();
    for r in rays {
        let ddt = r.dir * r.dir.transpose();
        let m = Matrix3::identity() - ddt;
        a += m;
        b += m * r.origin;
    }
    a.try_inverse().map(|inv| inv * b)
}

/// Measurement matrix H = [I3 | 0] (observe position only) for a 6-state
/// constant-velocity model.
fn h_pos() -> Matrix3x6<f64> {
    Matrix3x6::new(
        1.0, 0.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    )
}

/// Constant-velocity Kalman filter for one 3D marker.
/// State x = [px py pz vx vy vz].
pub struct KalmanMarker3D {
    pub x: Vector6<f64>,
    pub p: Matrix6<f64>,
    q: Matrix6<f64>,
    r: Matrix3<f64>,
}

impl KalmanMarker3D {
    pub fn new(init_pos: Vector3<f64>, process_std: f64, meas_std: f64) -> Self {
        let mut x = Vector6::zeros();
        x.fixed_view_mut::<3, 1>(0, 0).copy_from(&init_pos);
        Self {
            x,
            p: Matrix6::identity() * 1.0e3,
            q: Matrix6::identity() * process_std.powi(2),
            r: Matrix3::identity() * meas_std.powi(2),
        }
    }

    /// Predict by dt (constant-velocity transition).
    pub fn predict(&mut self, dt: f64) {
        let mut f = Matrix6::identity();
        f[(0, 3)] = dt;
        f[(1, 4)] = dt;
        f[(2, 5)] = dt;
        self.x = &f * &self.x;
        self.p = &f * &self.p * f.transpose() + &self.q;
    }

    /// Update with an observed 3D position.
    pub fn update(&mut self, z: &Vector3<f64>) {
        let h = h_pos();
        let s: Matrix3<f64> = &h * &self.p * h.transpose() + &self.r;
        let Some(s_inv) = s.try_inverse() else {
            return;
        };
        let k = self.p * h.transpose() * s_inv; // 6x3
        let y = z - (&h * &self.x);
        self.x += &k * &y;
        let ikh = Matrix6::identity() - &k * &h;
        self.p = &ikh * &self.p;
    }

    pub fn position(&self) -> Vector3<f64> {
        self.x.fixed_view::<3, 1>(0, 0).into_owned()
    }
}
