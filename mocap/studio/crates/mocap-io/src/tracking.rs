//! 3D tracking math (nalgebra). Receives per-camera centroid sets (IRP1),
//! associates markers across views, triangulates to 3D via ray intersection,
//! and smooths tracks with a constant-velocity Kalman filter.
//!
//! Phase 3 scaffold: the math primitives compile + are unit-testable without
//! OpenCV. Accurate triangulation needs intrinsic + extrinsic camera params
//! from calibration (phase 2); until then these run with whatever params are
//! supplied.

use nalgebra::{Matrix3, Matrix3x6, Matrix6, Vector3, Vector6};

/// Pinheld intrinsics (fx, fy, cx, cy + simple radial model placeholder).
/// Distortion is already applied on-node (`intrinsic_corrected` flag), so the
/// host back-projection uses the plain pinhole model.
#[derive(Debug, Clone, Copy)]
pub struct Intrinsics {
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
}

/// Camera pose in the OpenCV convention: camera = R * world + t.
#[derive(Debug, Clone, Copy)]
pub struct CameraPose {
    pub r: Matrix3<f64>,
    pub t: Vector3<f64>,
}

impl CameraPose {
    pub fn from_rows(r: [[f64; 3]; 3], t: [f64; 3]) -> Self {
        Self {
            r: Matrix3::new(
                r[0][0], r[0][1], r[0][2], //
                r[1][0], r[1][1], r[1][2], //
                r[2][0], r[2][1], r[2][2],
            ),
            t: Vector3::new(t[0], t[1], t[2]),
        }
    }

    /// Optical center in world coordinates: C = -R^T t.
    pub fn center(&self) -> Vector3<f64> {
        -self.r.transpose() * self.t
    }
}

/// Back-project a pixel to a world ray for one camera.
///
/// `pixel` is (x, y) in pixels, undistorted (nodes apply distortion
/// correction before sending, `intrinsic_corrected` flag). With the OpenCV
/// convention camera = R * world + t (what solve_extrinsics.py emits), a
/// camera-frame direction maps to world via R^T:
/// dir_camera = [(u-cx)/fx, (v-cy)/fy, 1], dir_world = R^T dir_camera.
pub fn backproject(intr: &Intrinsics, pose: &CameraPose, pixel: (f64, f64)) -> Ray {
    let dir_cam = Vector3::new(
        (pixel.0 - intr.cx) / intr.fx,
        (pixel.1 - intr.cy) / intr.fy,
        1.0,
    );
    let dir_world = pose.r.transpose() * dir_cam;
    Ray {
        origin: pose.center(),
        dir: dir_world.normalize(),
    }
}

/// Project a world point to pixel coordinates. `None` when the point is
/// behind the camera.
pub fn project(intr: &Intrinsics, pose: &CameraPose, world: &Vector3<f64>) -> Option<(f64, f64)> {
    let p_cam = pose.r * (world - pose.center());
    if p_cam.z <= 1.0e-6 {
        return None;
    }
    Some((
        intr.fx * p_cam.x / p_cam.z + intr.cx,
        intr.fy * p_cam.y / p_cam.z + intr.cy,
    ))
}

/// A back-projected camera ray (origin + unit direction).
#[derive(Debug, Clone, Copy)]
pub struct Ray {
    pub origin: Vector3<f64>,
    pub dir: Vector3<f64>,
}

/// Why a flush produced no measurement, or "" when it produced one.
pub type RejectReason = &'static str;

/// The geometry of one triangulation attempt, for recording and diagnosis.
///
/// Emitted for REJECTED attempts too: logging only successes leaves a gap
/// exactly where the interesting event happened.
#[derive(Debug, Clone)]
pub struct RayDebug {
    /// (camera_id, origin, unit direction) per contributing ray.
    pub rays: Vec<(u8, [f64; 3], [f64; 3])>,
    pub point: Option<[f64; 3]>,
    pub max_residual_mm: Option<f64>,
    pub gate_mm: f64,
    pub min_cameras: usize,
    pub rejected: RejectReason,
}

/// A Kalman track update, including whether the track reset.
#[derive(Debug, Clone)]
pub struct TrackDebug {
    pub measured: [f64; 3],
    pub filtered: [f64; 3],
    pub jump_mm: f64,
    pub reset: bool,
}

/// What the estimator reports about its own internals. A callback keeps
/// mocap-io independent of whatever consumes it (the server's recorder today).
pub type DebugSink = Box<dyn Fn(RayDebug, Option<TrackDebug>) + Send + Sync>;

/// Least-squares closest point to a set of rays (triangulation). Minimizes
/// sum_i |((p - o_i) - ((p - o_i) . d_i) d_i)|^2, giving
/// sum (I - d_i d_i^T) p = sum (I - d_i d_i^T) o_i.
pub fn intersect_rays(rays: &[Ray]) -> Option<Vector3<f64>> {
    if rays.len() < 2 {
        return None;
    }
    let mut a = Matrix3::zeros();
    let mut b = Vector3::zeros();
    for r in rays {
        if !r.origin.iter().chain(r.dir.iter()).all(|x| x.is_finite())
            || (r.dir.norm_squared() - 1.0).abs() > 1.0e-6 {
            return None;
        }
        let ddt = r.dir * r.dir.transpose();
        let m = Matrix3::identity() - ddt;
        a += m;
        b += m * r.origin;
    }
    let eig = a.symmetric_eigen().eigenvalues;
    if eig.min() <= eig.max() * 1.0e-8 { return None; }
    let point = a.cholesky()?.solve(&b);
    if !point.iter().all(|v| v.is_finite()) || rays.iter().any(|r| (point - r.origin).dot(&r.dir) <= 0.0) {
        return None;
    }
    Some(point)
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
    acceleration_variance: f64,
    r: Matrix3<f64>,
}

impl KalmanMarker3D {
    pub fn new(init_pos: Vector3<f64>, process_std: f64, meas_std: f64) -> Self {
        let mut x = Vector6::zeros();
        x.fixed_view_mut::<3, 1>(0, 0).copy_from(&init_pos);
        Self {
            x,
            p: Matrix6::identity() * 1.0e3,
            acceleration_variance: process_std.powi(2),
            r: Matrix3::identity() * meas_std.powi(2),
        }
    }

    /// Predict by dt (constant-velocity transition).
    pub fn predict(&mut self, dt: f64) {
        if !dt.is_finite() || dt <= 0.0 { return; }
        let mut q = Matrix6::zeros();
        for axis in 0..3 {
            q[(axis, axis)] = dt.powi(3) / 3.0;
            q[(axis, axis + 3)] = dt.powi(2) / 2.0;
            q[(axis + 3, axis)] = dt.powi(2) / 2.0;
            q[(axis + 3, axis + 3)] = dt;
        }
        q *= self.acceleration_variance;
        let mut f = Matrix6::identity();
        f[(0, 3)] = dt;
        f[(1, 4)] = dt;
        f[(2, 5)] = dt;
        self.x = &f * &self.x;
        self.p = &f * &self.p * f.transpose() + q;
    }

    /// Update with an observed 3D position.
    pub fn update(&mut self, z: &Vector3<f64>) {
        let h = h_pos();
        let s: Matrix3<f64> = &h * &self.p * h.transpose() + &self.r;
        let Some(chol) = s.cholesky() else {
            return;
        };
        let k = chol.solve(&(h * self.p)).transpose(); // 6x3
        let y = z - (&h * &self.x);
        self.x += &k * &y;
        let ikh = Matrix6::identity() - &k * &h;
        self.p = ikh * self.p * ikh.transpose() + k * self.r * k.transpose();
    }

    pub fn position(&self) -> Vector3<f64> {
        self.x.fixed_view::<3, 1>(0, 0).into_owned()
    }
}
/// The calibrated rig: intrinsics + extrinsics per camera, loaded from the
/// studio host `calibrations/` directory (node-N.json intrinsics written by
/// persist_host_solution, extrinsics.json written after a successful solve).
#[derive(Clone)]
pub struct Rig {
    pub cameras: Vec<(u8, Intrinsics, CameraPose)>,
}

impl Rig {
    /// `intrinsics_json`: { "node_id": { "k": [[..]] } } as the server's
    /// load_saved_intrinsics emits. `extrinsics_json`: an ExtrinsicSolution
    /// as solved. Plain serde_json so the server passes its own values verbatim.
    pub fn from_json(
        intrinsics_json: &serde_json::Value,
        extrinsics_json: &serde_json::Value,
    ) -> Result<Self, String> {
        let entries = extrinsics_json
            .get("extrinsics")
            .and_then(|v| v.as_array())
            .ok_or("extrinsics missing `extrinsics` array")?;
        if entries.len() < 2 {
            return Err("extrinsics has fewer than 2 cameras".into());
        }
        let mut cameras = Vec::with_capacity(entries.len());
        for entry in entries {
            let id = entry
                .get("camera_id")
                .and_then(|v| v.as_u64())
                .ok_or("extrinsic entry missing camera_id")? as u8;
            let r = entry
                .get("R")
                .and_then(json_matrix3)
                .ok_or_else(|| format!("camera {id}: missing/short R"))?;
            let t = entry
                .get("t")
                .and_then(json_vec3)
                .ok_or_else(|| format!("camera {id}: missing/short t"))?;
            let k = intrinsics_json
                .get(id.to_string())
                .and_then(|n| n.get("k"))
                .ok_or_else(|| format!("camera {id}: no saved intrinsics"))?;
            let get = |r: usize, c: usize| {
                k.get(r).and_then(|row| row.get(c)).and_then(|v| v.as_f64())
            };
            let (Some(fx), Some(fy), Some(cx), Some(cy)) = (get(0, 0), get(1, 1), get(0, 2), get(1, 2)) else {
                return Err(format!("camera {id}: intrinsics K matrix malformed"));
            };
            cameras.push((id, Intrinsics { fx, fy, cx, cy }, CameraPose { r, t }));
        }
        cameras.sort_by_key(|(id, _, _)| *id);
        Ok(Self { cameras })
    }

    pub fn pose(&self, camera_id: u8) -> Option<&CameraPose> {
        self.cameras
            .iter()
            .find(|(id, _, _)| *id == camera_id)
            .map(|(_, _, p)| p)
    }

    pub fn intrinsics(&self, camera_id: u8) -> Option<&Intrinsics> {
        self.cameras
            .iter()
            .find(|(id, _, _)| *id == camera_id)
            .map(|(_, i, _)| i)
    }
}

fn json_matrix3(v: &serde_json::Value) -> Option<Matrix3<f64>> {
    let rows = v.as_array()?;
    if rows.len() != 3 {
        return None;
    }
    let mut m = Matrix3::zeros();
    for (r, row) in rows.iter().enumerate() {
        let cells = row.as_array()?;
        if cells.len() != 3 {
            return None;
        }
        for (c, cell) in cells.iter().enumerate() {
            m[(r, c)] = cell.as_f64()?;
        }
    }
    Some(m)
}

fn json_vec3(v: &serde_json::Value) -> Option<Vector3<f64>> {
    let cells = v.as_array()?;
    if cells.len() != 3 {
        return None;
    }
    Some(Vector3::new(
        cells[0].as_f64()?,
        cells[1].as_f64()?,
        cells[2].as_f64()?,
    ))
}

use serde::Serialize;

/// One observed 2D marker, ready for association.
#[derive(Debug, Clone, Copy)]
pub struct Observation {
    pub camera_id: u8,
    pub pixel: (f64, f64),
}

/// A published 3D marker estimate.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct TrackedMarker {
    pub id: u64,
    /// Millimetres, world (board) frame.
    pub position: [f64; 3],
    pub hits: u64,
}

struct Track {
    id: u64,
    kalman: KalmanMarker3D,
    last_seen: f64,
    hits: u64,
    misses: u64,
}

/// Sync-window 3D estimator for a single-marker wand (thesis baseline).
///
/// accumulate per-camera observations -> when all rig cameras have fresh
/// data (or the window goes stale), triangulate the one marker from every
/// camera's newest pixel, gate on worst per-ray residual, then feed a
/// constant-velocity Kalman filter. Track = the marker; id survives gaps up
/// to `max_misses` flushes.
///
/// ponytail: single marker per view. Multi-marker association is the
/// documented upgrade path (greedy reprojection matching per marker).
pub struct Estimator {
    pub rig: Rig,
    tracks: Vec<Track>,
    next_id: u64,
    sync_window_s: f64,
    gate_mm: f64,
    max_misses: u64,
    min_cameras: usize,
    pending: Vec<(f64, Observation)>,
    last_flush: Option<f64>,
    flushes: u64,
    flushes_with_quorum: u64,
    late_observations: u64,
    ingest_ns: u64,
    /// Optional observer of triangulation internals. None by default, so the
    /// estimator costs nothing when nobody is recording.
    debug_sink: Option<DebugSink>,
}

impl Estimator {
    /// Attach an observer of triangulation internals (rays, gate decision,
    /// track resets). Off by default.
    pub fn set_debug_sink(&mut self, sink: DebugSink) {
        self.debug_sink = Some(sink);
    }

    pub fn new(rig: Rig) -> Self {
        Self {
            rig,
            tracks: Vec::new(),
            debug_sink: None,
            next_id: 1,
            sync_window_s: 0.02,
            gate_mm: 100.0,  // worst per-ray miss distance to accept a triangulation
            max_misses: 5,   // flushes without a hit before the track dies
            min_cameras: 2,
            pending: Vec::new(),
            last_flush: None,
            flushes: 0,
            flushes_with_quorum: 0,
            late_observations: 0,
            ingest_ns: 0,
        }
    }

    /// Observations dropped for arriving after their group had already closed.
    /// A rising count means the sync window is shorter than the network's
    /// reordering, not that a camera is failing.
    pub fn late_observations(&self) -> u64 {
        self.late_observations
    }

    /// Capture time of the newest closed group (the instant the published
    /// state describes).
    pub fn last_flush(&self) -> Option<f64> {
        self.last_flush
    }

    pub fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Cumulative wall time spent inside `ingest`, for benchmarking.
    pub fn ingest_ns(&self) -> u64 {
        self.ingest_ns
    }

    /// Add one camera packet's observations at host time `t_s`. Returns
    /// tracked markers when a synchronized window flushes, else empty.
    /// Empty `observations` (cameras see nothing) ages all tracks.
    /* Fraction of sync windows in which at least `min_cameras` saw the marker.
     * This is what a capture cadence should be tuned to maximise: per-node fps
     * can look healthy while the cameras disagree about which instants they
     * captured. Returns None until a window has actually been flushed. */
    pub fn quorum_yield(&self) -> Option<f64> {
        if self.flushes == 0 {
            return None;
        }
        Some(self.flushes_with_quorum as f64 / self.flushes as f64)
    }

    pub fn ingest(&mut self, t_s: f64, observations: &[Observation]) -> Vec<TrackedMarker> {
        let started = std::time::Instant::now();
        let out = self.ingest_inner(t_s, observations);
        self.ingest_ns += started.elapsed().as_nanos() as u64;
        out
    }

    fn ingest_inner(&mut self, t_s: f64, observations: &[Observation]) -> Vec<TrackedMarker> {
        if !t_s.is_finite() {
            return Vec::new();
        }
        // An observation older than the last flush cannot join a group that is
        // already closed. This is normal now that grouping uses capture time:
        // packets arrive in network order, not exposure order. Dropping it is
        // the lazy correct answer for a 20 ms window - reopening the group
        // would mean retrodicting the Kalman state (Bar-Shalom 2002), which is
        // only worth it if the count below shows it happening often.
        if self.last_flush.is_some_and(|f| t_s < f) {
            self.late_observations += 1;
            return Vec::new();
        }
        // Expire a group before adding fresh data, so one missing camera cannot
        // hold every other camera indefinitely. Storage is bounded by rig size.
        // Pending is in ARRIVAL order, which capture-time grouping makes
        // unrelated to capture order, so `first()` is not the oldest sample.
        // Expire against the oldest capture time actually held.
        let mut expired = Vec::new();
        if self.oldest_pending().is_some_and(|t| t_s - t > self.sync_window_s) {
            let group_time = self.newest_pending().unwrap_or(t_s);
            expired = self.flush(group_time);
        }
        if observations.is_empty() {
            if self.last_flush.is_some_and(|f| t_s - f > 0.05) {
                return self.flush(t_s);
            }
            return if expired.is_empty() { self.snapshot() } else { expired };
        }
        for o in observations {
            if self.rig.pose(o.camera_id).is_some() && o.pixel.0.is_finite() && o.pixel.1.is_finite() {
                // Keep the first sample in this short group; a fast camera must
                // not shift the deadline or erase the sample paired with peers.
                if !self.pending.iter().any(|(_, p)| p.camera_id == o.camera_id) {
                    self.pending.push((t_s, *o));
                }
            }
        }
        let covered = self.rig.cameras.iter()
            .all(|(id, _, _)| self.pending.iter().any(|(_, o)| o.camera_id == *id));
        // Flush at the NEWEST capture time in the group, not the last packet's.
        // Arrival order is not capture order, so using `t_s` dropped any
        // already-pending sample captured later than the last arrival - the
        // complete group was then thrown away by the `clear()` in flush.
        if covered { self.flush(self.newest_pending().unwrap_or(t_s)) } else { expired }
    }

    fn oldest_pending(&self) -> Option<f64> {
        self.pending.iter().map(|(t, _)| *t).reduce(f64::min)
    }

    fn newest_pending(&self) -> Option<f64> {
        self.pending.iter().map(|(t, _)| *t).reduce(f64::max)
    }

    fn flush(&mut self, now_s: f64) -> Vec<TrackedMarker> {
        self.last_flush = Some(now_s);
        // Newest observation per camera, windowed.
        let mut rays = Vec::new();
        /* Kept alongside the rays so a recording can say WHICH camera produced
         * which ray; the ray itself carries no identity. */
        let mut ray_cameras: Vec<u8> = Vec::new();
        for (id, intr, pose) in &self.rig.cameras {
            if let Some((_t, o)) = self
                .pending
                .iter()
                .rev()
                .find(|(_t, o)| o.camera_id == *id && now_s >= *_t && now_s - _t <= self.sync_window_s)
            {
                rays.push(backproject(intr, pose, o.pixel));
                ray_cameras.push(*id);
            }
        }
        self.pending.clear();

        /* rays.len() is the number of cameras that saw this instant, which is
         * the quantity triangulation actually depends on - not any single
         * node's frame rate. A cadence that halves one node's rate costs far
         * more shared instants than its fps suggests, so this is the signal to
         * tune capture cadence against. */
        self.flushes += 1;
        if rays.len() >= self.min_cameras {
            self.flushes_with_quorum += 1;
        }

        let mut out = Vec::new();
        let mut debug_point: Option<[f64; 3]> = None;
        let mut debug_residual: Option<f64> = None;
        let mut rejected: RejectReason = "";
        if rays.len() < self.min_cameras {
            rejected = "quorum";
        } else if let Some(point) = intersect_rays(&rays) {
            let residual = self.max_ray_residual(&point, &rays);
            debug_point = Some([point[0], point[1], point[2]]);
            debug_residual = Some(residual);
            if residual <= self.gate_mm {
                out.push(point);
            } else {
                rejected = "gate";
            }
        } else {
            rejected = "no_intersection";
        }

        // Single-marker: at most one measurement per flush. Track follows it.
        /* Captured for the debug sink: a reset means the track BROKE, which is
         * invisible in the smoothed output but is exactly what a jitter or
         * swap complaint is about. */
        let mut track_debug: Option<TrackDebug> = None;
        if let Some(point) = out.first() {
            if let Some(track) = self.tracks.last_mut() {
                track.kalman.predict(now_s - track.last_seen);
                let jump = (point - track.kalman.position()).norm();
                let reset = !(jump.is_finite() && jump < 500.0);
                if !reset {
                    track.kalman.update(point);
                } else {
                    track.kalman = KalmanMarker3D::new(*point, 50.0, 3.0);
                }
                let filtered = track.kalman.position();
                track_debug = Some(TrackDebug {
                    measured: [point[0], point[1], point[2]],
                    filtered: [filtered[0], filtered[1], filtered[2]],
                    jump_mm: jump,
                    reset,
                });
                track.last_seen = now_s;
                track.hits += 1;
                track.misses = 0;
            } else {
                self.tracks.push(Track {
                    id: self.next_id,
                    kalman: KalmanMarker3D::new(*point, 50.0, 3.0),
                    last_seen: now_s,
                    hits: 1,
                    misses: 0,
                });
                self.next_id += 1;
            }
        } else {
            for track in &mut self.tracks {
                track.kalman.predict(now_s - track.last_seen);
                track.last_seen = now_s;
                track.misses += 1;
            }
        }
        if let Some(sink) = &self.debug_sink {
            sink(
                RayDebug {
                    rays: rays
                        .iter()
                        .zip(&ray_cameras)
                        .map(|(r, id)| {
                            (
                                *id,
                                [r.origin[0], r.origin[1], r.origin[2]],
                                [r.dir[0], r.dir[1], r.dir[2]],
                            )
                        })
                        .collect(),
                    point: debug_point,
                    max_residual_mm: debug_residual,
                    gate_mm: self.gate_mm,
                    min_cameras: self.min_cameras,
                    rejected,
                },
                track_debug,
            );
        }
        self.tracks.retain(|t| t.misses < self.max_misses);
        self.snapshot()
    }

    fn snapshot(&self) -> Vec<TrackedMarker> {
        self.tracks
            .iter()
            .map(|t| TrackedMarker {
                id: t.id,
                position: *t.kalman.position().as_ref(),
                hits: t.hits,
            })
            .collect()
    }

    fn max_ray_residual(&self, point: &Vector3<f64>, rays: &[Ray]) -> f64 {
        rays.iter()
            .map(|r| {
                let v = point - r.origin;
                let along = v.dot(&r.dir);
                (v - along * r.dir).norm()
            })
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod estimator_tests {
    use std::sync::{Arc, Mutex};

    /// The debug sink must report WHY a flush produced nothing, not just that
    /// it did. A wrong reason is worse than no reason: it sends you debugging
    /// calibration when the real problem is that a camera stopped sending.
    #[test]
    fn debug_sink_reports_quorum_rejection() {
        let rig = test_rig();
        let mut est = Estimator::new(rig);
        let seen: Arc<Mutex<Vec<(String, usize)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        est.set_debug_sink(Box::new(move |rays, _track| {
            sink_seen
                .lock()
                .unwrap()
                .push((rays.rejected.to_string(), rays.rays.len()));
        }));

        // Only ONE camera observes: below min_cameras, so quorum must reject.
        est.ingest(0.0, &[Observation { camera_id: 1, pixel: (160.0, 120.0) }]);
        est.ingest(0.2, &[]);

        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty(), "sink must fire even when nothing triangulates");
        assert_eq!(
            seen[0],
            ("quorum".to_string(), 1),
            "one ray below quorum must be reported as `quorum`, with its ray kept"
        );
    }

    use super::*;

    /// Canonical two-camera rig: cameras at x = +/-500 mm, 1000 mm from the
    /// origin, looking at it. fx = fy = 500 px, 320x240 sensor.
    fn test_rig() -> Rig {
        let look_at = |eye: [f64; 3]| {
            // OpenCV camera frame: z forward, x right, y down.
            let z = nalgebra::Vector3::new(-eye[0], -eye[1], -eye[2]).normalize();
            let x = nalgebra::Vector3::new(0.0, 1.0, 0.0).cross(&z).normalize();
            let y = z.cross(&x);
            // OpenCV world->camera: camera axes as ROWS.
            let r = Matrix3::new(x.x, x.y, x.z, y.x, y.y, y.z, z.x, z.y, z.z);
            CameraPose {
                r,
                // OpenCV: X_cam = R*X_world + t, camera center C = -R^T t,
                // so t = -R*C puts the camera at `eye`.
                t: -r * nalgebra::Vector3::new(eye[0], eye[1], eye[2]),
            }
        };
        Rig {
            cameras: vec![
                (1, Intrinsics { fx: 500.0, fy: 500.0, cx: 160.0, cy: 120.0 }, look_at([500.0, 0.0, 1000.0])),
                (2, Intrinsics { fx: 500.0, fy: 500.0, cx: 160.0, cy: 120.0 }, look_at([-500.0, 0.0, 1000.0])),
            ],
        }
    }

    /* The failure this metric exists to catch: one camera running at half the
     * other's rate. Per-node fps and error counters both look survivable, but
     * half the sync windows then have only one camera and cannot triangulate.
     * A cadence tuner keyed on fps alone would not see this. */
    #[test]
    fn quorum_yield_falls_when_one_camera_halves_its_rate() {
        let obs = |cam: u8| Observation { camera_id: cam, pixel: (160.0, 120.0) };

        let mut healthy = Estimator::new(test_rig());
        for i in 0..20 {
            let t = i as f64 * 0.033;
            healthy.ingest(t, &[obs(1), obs(2)]);
        }
        let healthy_yield = healthy.quorum_yield().expect("windows were flushed");

        let mut degraded = Estimator::new(test_rig());
        for i in 0..20 {
            let t = i as f64 * 0.033;
            /* Camera 2 only reports on even ticks: half rate, no errors. */
            if i % 2 == 0 {
                degraded.ingest(t, &[obs(1), obs(2)]);
            } else {
                degraded.ingest(t, &[obs(1)]);
            }
        }
        let degraded_yield = degraded.quorum_yield().expect("windows were flushed");

        assert!(
            degraded_yield < healthy_yield,
            "half-rate camera must lower quorum yield: {degraded_yield} vs {healthy_yield}"
        );
    }

    #[test]
    fn quorum_yield_is_none_before_any_flush() {
        assert!(Estimator::new(test_rig()).quorum_yield().is_none());
    }

    #[test]
    fn rig_from_json_matches_server_artifacts() {
        // Exact shapes the server passes: load_saved_intrinsics (per-node
        // "k" matrices keyed by node id) and ExtrinsicSolution.
        let intrinsics: serde_json::Value = serde_json::from_str(
            r#"{"1": {"k": [[500.0, 0.0, 160.0], [0.0, 500.0, 120.0], [0.0, 0.0, 1.0]]},
                 "2": {"k": [[500.0, 0.0, 160.0], [0.0, 500.0, 120.0], [0.0, 0.0, 1.0]]}}"#,
        )
        .unwrap();
        let extrinsics: serde_json::Value = serde_json::from_str(
            r#"{"world": "board", "n_images": 2,
                 "extrinsics": [
                   {"camera_id": 1, "R": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], "t": [0.0, 0.0, -1000.0], "reproj_error": 0.1},
                   {"camera_id": 2, "R": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], "t": [0.0, 0.0, -1000.0], "reproj_error": 0.2}
                 ]}"#,
        )
        .unwrap();
        let rig = Rig::from_json(&intrinsics, &extrinsics).unwrap();
        assert_eq!(rig.cameras.len(), 2);
        assert_eq!(rig.cameras[0].0, 1);
        assert!((rig.cameras[0].1.fx - 500.0).abs() < 1.0e-9);
        // Missing intrinsics for a solved camera must error, not silently skip.
        let mut broken = intrinsics.clone();
        broken.as_object_mut().unwrap().remove("2");
        assert!(Rig::from_json(&broken, &extrinsics).is_err());
        // A one-camera solve must error.
        let one: serde_json::Value = serde_json::from_str(
            r#"{"extrinsics": [{"camera_id": 1, "R": [[1,0,0],[0,1,0],[0,0,1]], "t": [0,0,-1], "reproj_error": 0.0}]}"#,
        )
        .unwrap();
        assert!(Rig::from_json(&intrinsics, &one).is_err());
    }

    #[test]
    fn project_backproject_roundtrip() {
        let rig = test_rig();
        let (id, intr, pose) = &rig.cameras[0];
        let world = nalgebra::Vector3::new(30.0, -20.0, 50.0);
        let px = project(intr, pose, &world).expect("in front");
        let ray = backproject(intr, pose, px);
        // The ray must pass through the world point.
        let v = world - ray.origin;
        let along = v.dot(&ray.dir);
        let perp = (v - along * ray.dir).norm();
        assert!(perp < 1.0e-6, "residual {perp}");
        assert_eq!(*id, 1);
    }

    #[test]
    fn two_camera_triangulation_recovers_marker() {
        let rig = test_rig();
        let world = nalgebra::Vector3::new(30.0, -20.0, 50.0);
        let obs: Vec<Observation> = rig
            .cameras
            .iter()
            .map(|(id, intr, pose)| Observation {
                camera_id: *id,
                pixel: project(intr, pose, &world).unwrap(),
            })
            .collect();
let mut est = Estimator::new(rig.clone());
        let out = est.ingest(0.0, &obs);
        assert_eq!(out.len(), 1, "first flush triangulates and creates a track");
        let got = nalgebra::Vector3::new(out[0].position[0], out[0].position[1], out[0].position[2]);
        assert!((got - world).norm() < 1.0, "error {} mm", (got - world).norm());
        assert_eq!(out[0].hits, 1);
    }

    #[test]
    fn moving_marker_smooths_and_keeps_id() {
        let rig = test_rig();
let mut est = Estimator::new(rig.clone());
        let mut last_id = 0;
        for k in 0..20i32 {
            let t = f64::from(k) / 120.0;
            let world = nalgebra::Vector3::new(f64::from(k) * 5.0, 0.0, 0.0); // 600 mm/s
            let obs: Vec<Observation> = rig
                .cameras
                .iter()
                .map(|(id, intr, pose)| Observation {
                    camera_id: *id,
                    pixel: project(intr, pose, &world).unwrap(),
                })
                .collect();
            let out = est.ingest(t, &obs);
            if !out.is_empty() {
                if last_id == 0 {
                    last_id = out[0].id;
                }
                assert_eq!(out[0].id, last_id, "track id must survive");
            }
        }
        assert!(last_id != 0, "never produced an estimate");
    }

    #[test]
    fn gated_wild_rays_are_rejected() {
        let rig = test_rig();
        let mut est = Estimator::new(rig.clone());
        // Camera 2 sees a wildly different pixel -> rays nearly skew -> big residual.
        let obs = vec![
            Observation { camera_id: 1, pixel: (160.0, 120.0) },
            Observation { camera_id: 2, pixel: (310.0, 30.0) },
        ];
        let out = est.ingest(0.0, &obs);
        assert!(out.is_empty(), "skew rays must be gated, got {out:?}");
    }

    #[test]
    fn track_dies_after_max_misses() {
        let rig = test_rig();
        let mut est = Estimator::new(rig.clone());
        let world = nalgebra::Vector3::new(0.0, 0.0, 0.0);
        let obs: Vec<Observation> = rig
            .cameras
            .iter()
            .map(|(id, intr, pose)| Observation {
                camera_id: *id,
                pixel: project(intr, pose, &world).unwrap(),
            })
            .collect();
        assert!(!est.ingest(0.0, &obs).is_empty());
        // Marker disappears: stale flush with nothing new but time passing.
        let _ = est.ingest(1.0, &[]);
        let _ = est.ingest(2.0, &[]);
        let _ = est.ingest(3.0, &[]);
        let _ = est.ingest(4.0, &[]);
        let _ = est.ingest(5.0, &[]);
        assert!(est.tracks.is_empty(), "track must retire after 5 misses");
    }
    #[test]
    fn reordered_arrival_still_triangulates_the_group() {
        // Capture-time grouping makes out-of-order arrival normal: packets are
        // ordered by Wi-Fi queuing, not by exposure. The same two in-window
        // observations must produce the same result in either arrival order.
        let rig = test_rig();
        let world = Vector3::new(30.0, -20.0, 50.0);
        let obs: Vec<Observation> = rig.cameras.iter().map(|(id, intr, pose)| Observation {
            camera_id: *id, pixel: project(intr, pose, &world).unwrap(),
        }).collect();

        // Camera 2's packet arrives second but was captured 5 ms EARLIER.
        let mut reordered = Estimator::new(rig.clone());
        reordered.ingest(1.010, &obs[0..1]);
        let out = reordered.ingest(1.005, &obs[1..2]);
        assert_eq!(out.len(), 1, "reordered arrival must still triangulate");
        assert_eq!(reordered.quorum_yield(), Some(1.0), "group had both cameras");

        let mut chronological = Estimator::new(rig);
        chronological.ingest(1.005, &obs[1..2]);
        let ordered_out = chronological.ingest(1.010, &obs[0..1]);
        assert_eq!(ordered_out.len(), out.len(), "arrival order must not matter");
    }

    #[test]
    fn expiry_uses_the_oldest_pending_capture_time() {
        // `pending` is in arrival order, so the first entry is not the oldest
        // capture. Expiring on it kept a truly stale sample alive.
        let rig = test_rig();
        let mut est = Estimator::new(rig);
        let obs = Observation { camera_id: 1, pixel: (160.0, 120.0) };
        est.ingest(1.000, &[obs]);
        assert_eq!(est.oldest_pending(), Some(1.000));
        // 30 ms later: past the 20 ms window, so the group must expire.
        est.ingest(1.030, &[Observation { camera_id: 2, pixel: (160.0, 120.0) }]);
        assert!(
            est.oldest_pending().is_none_or(|t| t >= 1.030),
            "stale 1.000 s sample must not survive: {:?}", est.oldest_pending()
        );
    }

    fn observations(rig: &Rig) -> Vec<Observation> {
        rig.cameras.iter().map(|(id, intr, pose)| Observation {
            camera_id: *id, pixel: project(intr, pose, &Vector3::zeros()).unwrap(),
        }).collect()
    }

    #[test]
    fn distant_frames_do_not_triangulate() {
        let rig = test_rig(); let obs = observations(&rig);
        let mut est = Estimator::new(rig);
        assert!(est.ingest(0.0, &obs[..1]).is_empty());
        assert!(est.ingest(0.5, &obs[1..]).is_empty());
        assert!(est.tracks.is_empty());
    }

    #[test]
    fn missing_camera_does_not_starve_two_view_tracking() {
        let mut rig = test_rig(); let obs = observations(&rig);
        let mut third = rig.cameras[0]; third.0 = 3; rig.cameras.push(third);
        let mut est = Estimator::new(rig); let mut outputs = 0;
        for i in 0..400 {
            let out = est.ingest(i as f64 * 0.01, &obs[i % 2..i % 2 + 1]);
            outputs += usize::from(!out.is_empty());
            assert!(est.pending.len() <= 3);
        }
        assert!(outputs > 50, "only {outputs} outputs");
    }

    #[test]
    fn rejects_behind_camera_and_degenerate_rays() {
        let origin = Vector3::new(-1.0, 0.0, 0.0);
        let rays = [Ray { origin, dir: Vector3::new(-1.0,0.0,1.0).normalize() },
            Ray { origin: -origin, dir: Vector3::new(1.0,0.0,1.0).normalize() }];
        assert!(intersect_rays(&rays).is_none());
        assert!(intersect_rays(&[rays[0], rays[0]]).is_none());
    }

    #[test]
    fn prediction_is_invariant_to_time_partition() {
        let mut one = KalmanMarker3D::new(Vector3::zeros(), 50.0, 3.0);
        let mut split = KalmanMarker3D::new(Vector3::zeros(), 50.0, 3.0);
        one.predict(0.1);
        for _ in 0..10 { split.predict(0.01); }
        assert!((one.p - split.p).norm() < 1e-8);
        let rig = test_rig(); let obs = observations(&rig);
        let mut est = Estimator::new(rig);
        est.ingest(0.0, &obs);
        est.tracks[0].kalman.x[3] = 100.0;
        est.ingest(0.1, &[]); est.ingest(0.2, &[]);
        assert!((est.tracks[0].kalman.position().x - 20.0).abs() < 1e-8);
    }

}