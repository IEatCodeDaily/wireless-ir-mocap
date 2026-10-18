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

/// Perpendicular distance from `point` to a ray.
fn ray_distance(point: &Vector3<f64>, r: &Ray) -> f64 {
    let v = point - r.origin;
    (v - v.dot(&r.dir) * r.dir).norm()
}

/// One cross-camera candidate: triangulated point + the (observation index)
/// rays that agree on it.
pub struct Cluster {
    pub point: Vector3<f64>,
    pub members: Vec<usize>,
    pub max_residual_mm: f64,
}

/// Associate rays across cameras for ONE capture-time group.
///
/// Every cross-camera ray pair within `pair_gate_mm` of closest approach is a
/// seed. Each seed grows by the nearest ray from every other camera within the
/// gate, re-triangulating after each join. Candidates are then accepted
/// most-rays first, lowest residual next, never sharing a ray. A 2-ray
/// candidate needs residual <= `two_ray_gate_mm` (two rays always meet
/// somewhere); ghosts that slip through die as tentative tracks.
///
/// ponytail: greedy O(R^3), fine to ~30 rays/camera. Global multi-view
/// assignment if dense scenes mis-pair.
pub fn associate(rays: &[(u8, Ray)], cfg: &TrackingConfig) -> Vec<Cluster> {
    let mut cands = Vec::new();
    for i in 0..rays.len() {
        for j in i + 1..rays.len() {
            if rays[i].0 == rays[j].0 { continue; }
            let Some(mut point) = intersect_rays(&[rays[i].1, rays[j].1]) else { continue };
            if ray_distance(&point, &rays[i].1).max(ray_distance(&point, &rays[j].1)) > cfg.pair_gate_mm { continue; }
            let mut members = vec![i, j];
            loop {
                let best = (0..rays.len())
                    .filter(|&k| !members.iter().any(|&m| rays[m].0 == rays[k].0))
                    .map(|k| (ray_distance(&point, &rays[k].1), k))
                    .filter(|(d, _)| *d <= cfg.pair_gate_mm)
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                let Some((_, k)) = best else { break };
                members.push(k);
                let group: Vec<Ray> = members.iter().map(|&m| rays[m].1).collect();
                match intersect_rays(&group) { Some(p) => point = p, None => { members.pop(); break; } }
            }
            let residual = members.iter().map(|&m| ray_distance(&point, &rays[m].1)).fold(0.0, f64::max);
            let ok = residual <= if members.len() > 2 { cfg.pair_gate_mm } else { cfg.two_ray_gate_mm };
            if ok { members.sort_unstable(); cands.push(Cluster { point, members, max_residual_mm: residual }); }
        }
    }
    cands.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then(a.max_residual_mm.total_cmp(&b.max_residual_mm)));
    let mut used = vec![false; rays.len()];
    cands.retain(|c| {
        if c.members.iter().any(|&m| used[m]) { return false; }
        for &m in &c.members { used[m] = true; }
        true
    });
    cands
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
#[derive(Clone, Debug)]
pub struct KalmanMarker3D {
    pub x: Vector6<f64>,
    pub p: Matrix6<f64>,
    acceleration_variance: f64,
    pub r: Matrix3<f64>,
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

    pub fn velocity(&self) -> Vector3<f64> { self.x.fixed_view::<3, 1>(3, 0).into_owned() }

    pub fn position(&self) -> Vector3<f64> {
        self.x.fixed_view::<3, 1>(0, 0).into_owned()
    }

    /// EKF update with one camera's pixel (nonlinear pinhole, 2x6 Jacobian).
    /// Returns false (no update) if the state projects behind the camera.
    pub fn update_pixel(&mut self, intr: &Intrinsics, pose: &CameraPose, pixel: (f64, f64), pixel_std: f64) -> bool {
        let c = pose.r * self.position() + pose.t;
        if c.z <= 1.0e-6 { return false; }
        let (iz, x, y) = (1.0 / c.z, c.x / c.z, c.y / c.z);
        // d(u,v)/d(camera xyz), then chain through R.
        let jc = nalgebra::Matrix2x3::new(intr.fx * iz, 0.0, -intr.fx * x * iz, 0.0, intr.fy * iz, -intr.fy * y * iz);
        let jp = jc * pose.r;
        let mut h = nalgebra::Matrix2x6::zeros();
        h.fixed_view_mut::<2, 3>(0, 0).copy_from(&jp);
        let r = nalgebra::Matrix2::identity() * pixel_std.powi(2);
        let s = h * self.p * h.transpose() + r;
        let Some(chol) = s.cholesky() else { return false };
        let k = chol.solve(&(h * self.p)).transpose();
        let y = nalgebra::Vector2::new(pixel.0 - (intr.fx * x + intr.cx), pixel.1 - (intr.fy * y + intr.cy));
        // Innovation gate (chi2, 2 dof, 99.9%): one wrong pixel with a tiny
        // pixel_std otherwise yanks the state metres away and it runs off.
        if y.dot(&chol.solve(&y)) > 13.8 { return false; }
        self.x += k * y;
        let ikh = Matrix6::identity() - k * h;
        self.p = ikh * self.p * ikh.transpose() + k * r * k.transpose();
        true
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
    /// Seconds after the packet's group time at which THIS marker was imaged
    /// (rolling-shutter row offset). The EKF updates each pixel at its own
    /// instant instead of pretending the whole group was simultaneous.
    pub t_offset_s: f64,
}

/// Tracker knobs. Loaded from `studio/tracking.json` by the server; every
/// field is optional and falls back to the default below.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(default)]
pub struct TrackingConfig {
    /// Max closest-approach distance (mm) for two rays, or a ray and a
    /// point, to count as the same marker. Covers noise plus in-group time
    /// skew (0.5 m/s x 20 ms window = 10 mm).
    pub pair_gate_mm: f64,
    /// Max worst-ray residual (mm) for a TWO-ray point. Two rays always
    /// "agree" somewhere, so this is the ghost filter.
    pub two_ray_gate_mm: f64,
    /// Squared Mahalanobis gate for point-to-track assignment (chi2, 3 dof).
    pub mahalanobis_gate: f64,
    /// Process noise: white-acceleration std, mm/s^2 (Q scale).
    pub accel_std: f64,
    /// Centroid noise, px (R derives from it).
    pub pixel_std: f64,
    /// Tentative -> confirmed after `confirm_hits` of the last `confirm_window` groups.
    pub confirm_hits: u32,
    pub confirm_window: u32,
    /// Delete after this many consecutive missed groups...
    pub max_misses: u64,
    /// ...or this long without a measurement.
    pub max_coast_s: f64,
    /// EKF measurement model: true = per-camera pixel updates (nonlinear
    /// pinhole, each at its row-corrected capture time); false = one
    /// triangulated 3D point per group.
    pub pixel_updates: bool,
    /// Rigid bodies: max |body distance - track distance| (mm) for a pair
    /// to count as the same two markers...
    pub body_tolerance_mm: f64,
    /// ...and max Kabsch RMS residual (mm) for a fit to be published.
    pub body_max_rms_mm: f64,
    /// Online per-camera pixel correction: gain per leave-one-out residual
    /// (0 = off) and the hard bound on the learned shift, px.
    pub bias_learn_rate: f64,
    pub bias_max_px: f64,
    /// Only markers slower than this (mm/s) teach the correction.
    pub bias_max_speed: f64,
}

impl Default for TrackingConfig {
    fn default() -> Self {
        Self {
            pair_gate_mm: 20.0,
            two_ray_gate_mm: 2.0,
            mahalanobis_gate: 16.27,
            /* Replay of two live sessions (examples/replay_jitter.rs): 5000
             * followed every centroid, 3.6 mm still-marker jitter (p90 30);
             * 1500 gives 0.27 (p90 0.9) and keeps ID life. 500 lost fast moves. */
            accel_std: 1500.0,
            pixel_std: 0.3,
            confirm_hits: 3,
            confirm_window: 5,
            max_misses: 15,
            max_coast_s: 0.5,
            pixel_updates: false,
            body_tolerance_mm: 8.0,
            body_max_rms_mm: 5.0,
            /* Off: on the live rig (2026-10-19, restart-settle.json) learning
             * ran every camera into the 4 px clamp and moved the whole tracked
             * world ~13 mm over 100-170 s after each tracking start, which broke
             * the arm registration (12 mm vs 0.8 mm off). Shape and jitter were
             * unchanged with it off. Re-enable per rig via tracking.json. */
            bias_learn_rate: 0.0,
            bias_max_px: 4.0,
            bias_max_speed: 100.0,
        }
    }
}

/// A published 3D marker estimate.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct TrackedMarker {
    pub id: u64,
    /// Millimetres, world (board) frame.
    pub position: [f64; 3],
    pub hits: u64,
    /// mm/s, world frame.
    pub velocity: [f64; 3],
    /// "tentative" | "confirmed" | "coasting"
    pub state: &'static str,
    /// 0..1: recent hit ratio x positional certainty.
    pub quality: f64,
    pub age_s: f64,
}

struct Track {
    id: u64,
    kalman: KalmanMarker3D,
    last_seen: f64,
    born: f64,
    hits: u64,
    misses: u64,
    /// Bit i = hit in the i-th most recent group.
    history: u32,
    confirmed: bool,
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
    /// Grouping window. Paced (FREX) tracking sets this to 0: the server
    /// stamps every frame with its own trigger slot's exact hub instant, so a
    /// group is the frames of ONE trigger, matched by equal timestamps, and
    /// frames of different triggers can never be solved together. A non-zero
    /// window is only for unpaced capture, which has no trigger identity.
    pub sync_window_s: f64,
    /// Paced FREX trigger period in ps (firmware: 1e12 / fps); 0 = unpaced.
    /// The server maps each packet to its trigger with it before ingest.
    pub slot_period_ps: u64,
    pub cfg: TrackingConfig,
    /// Fewest cameras a marker needs to be triangulated (2 = stereo pairs count).
    pub min_cameras: usize,
    pending: Vec<(f64, Observation)>,
    /// How long a group waits for a camera that has not delivered past it.
    /// Wi-Fi delivers a camera's packets in order but bunched: measured on a
    /// 4-node rig, p90 delivery lag 130-170 ms. Closing groups on arrival
    /// dropped 40% of observations as late (quorum yield 0.42); holding until
    /// every live camera has reported past the group replayed at 0.97.
    /// ponytail: fixed hold; adapt it to measured lag if latency matters (drone loop).
    pub hold_s: f64,
    /// Newest capture time each camera has delivered (empty packets included).
    seen: std::collections::BTreeMap<u8, f64>,
    newest_seen: f64,
    first_seen: f64,
    last_flush: Option<f64>,
    flushes: u64,
    flushes_with_quorum: u64,
    late_observations: u64,
    ingest_ns: u64,
    /// Optional observer of triangulation internals. None by default, so the
    /// estimator costs nothing when nobody is recording.
    debug_sink: Option<DebugSink>,
    /// Rigid bodies to fit each group (see `set_bodies`).
    bodies: Vec<RigidBody>,
    /// Last accepted body-point -> track id assignment, per body name.
    body_tracks: std::collections::HashMap<String, Vec<Option<u64>>>,
    body_poses: Vec<BodyPose>,
    /// Learned additive pixel correction per camera (see `learn_bias`).
    pixel_bias: std::collections::BTreeMap<u8, (f64, f64)>,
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
            slot_period_ps: 0,
            cfg: TrackingConfig::default(),
            min_cameras: 2,
            pending: Vec::new(),
            hold_s: 0.25,
            seen: Default::default(),
            newest_seen: f64::NEG_INFINITY,
            first_seen: f64::INFINITY,
            last_flush: None,
            flushes: 0,
            flushes_with_quorum: 0,
            late_observations: 0,
            ingest_ns: 0,
            bodies: Vec::new(),
            body_tracks: Default::default(),
            body_poses: Vec::new(),
            pixel_bias: Default::default(),
        }
    }

    /// Learned pixel correction per camera, px (added to every centroid).
    pub fn pixel_bias(&self) -> &std::collections::BTreeMap<u8, (f64, f64)> {
        &self.pixel_bias
    }

    /// Self-calibration while tracking: for every marker seen by 3+ cameras,
    /// triangulate it from the OTHER cameras, project into this one, and nudge
    /// this camera's correction toward that consensus. Cameras that disagree
    /// by a steady offset (small extrinsic error) converge in a few seconds,
    /// so the triangulated point stops hopping when the camera subset changes.
    /// A consistent rig gives zero residual, so nothing drifts.
    /// ponytail: a constant image shift per camera models small ROTATION error
    /// only; translation/focal error varies across the image. Online bundle
    /// adjustment of R,t is the upgrade if residuals stay position-dependent.
    fn learn_bias(&mut self, clusters: &[Cluster], still: &[bool], rays: &[(u8, Ray)], pix: &[(f64, f64)]) {
        let (rate, max) = (self.cfg.bias_learn_rate, self.cfg.bias_max_px);
        if rate <= 0.0 { return; }
        for (c, _) in clusters.iter().zip(still).filter(|(c, &s)| s && c.members.len() >= 3) {
            for &m in &c.members {
                let others: Vec<Ray> = c.members.iter().filter(|&&k| k != m).map(|&k| rays[k].1).collect();
                let cam = rays[m].0;
                let (Some(p), Some(intr), Some(pose)) = (intersect_rays(&others), self.rig.intrinsics(cam), self.rig.pose(cam)) else { continue };
                let Some(q) = project(intr, pose, &p) else { continue };
                let (dx, dy) = (q.0 - pix[m].0, q.1 - pix[m].1);
                if dx.hypot(dy) > max { continue; } // mis-association, not calibration
                let b = self.pixel_bias.entry(cam).or_default();
                b.0 = (b.0 + rate * dx).clamp(-max, max);
                b.1 = (b.1 + rate * dy).clamp(-max, max);
            }
        }
        /* A shift common to every camera moves the whole reconstruction
         * without changing any disagreement (leave-one-out cannot see it), so
         * it random-walks into the clamp. Pin the common mode to zero. */
        let n = self.pixel_bias.len() as f64;
        if n > 0.0 {
            let (mx, my) = self.pixel_bias.values().fold((0.0, 0.0), |a, b| (a.0 + b.0 / n, a.1 + b.1 / n));
            for b in self.pixel_bias.values_mut() { b.0 -= mx; b.1 -= my; }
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

    /// Replace the rigid-body set; takes effect at the next group.
    pub fn set_bodies(&mut self, bodies: Vec<RigidBody>) {
        self.body_tracks.retain(|name, _| bodies.iter().any(|b| &b.name == name));
        self.bodies = bodies;
    }

    /// Bodies fitted in the newest closed group.
    pub fn body_poses(&self) -> &[BodyPose] {
        &self.body_poses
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

    /// The hub clock started a new epoch (reference node rebooted): drop every
    /// pending group and time watermark of the old one. A new-epoch frame can
    /// map onto an old frame's timestamp, and a group must never mix epochs.
    /// Tracks and counters survive; the caller rebases onto host time.
    pub fn new_epoch(&mut self) {
        self.pending.clear();
        self.seen.clear();
        self.newest_seen = f64::NEG_INFINITY;
        self.first_seen = f64::INFINITY;
        self.last_flush = None;
    }

    /// `ingest` for one camera's packet, also when it saw nothing: a camera's
    /// empty packet is what tells a held group that this camera is past it.
    pub fn ingest_from(&mut self, camera_id: u8, t_s: f64, observations: &[Observation]) -> Vec<TrackedMarker> {
        if t_s.is_finite() { let seen = self.seen.entry(camera_id).or_insert(t_s); *seen = seen.max(t_s); }
        self.ingest(t_s, observations)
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
        if self.last_flush.is_some_and(|f| t_s < f || (self.sync_window_s == 0.0 && t_s == f)) {
            self.late_observations += 1;
            return Vec::new();
        }
        self.newest_seen = self.newest_seen.max(t_s);
        self.first_seen = self.first_seen.min(t_s);
        let held: Vec<u8> = self.pending.iter().filter(|(t, _)| *t == t_s).map(|(_, o)| o.camera_id).collect();
        for o in observations.iter().filter(|o| !held.contains(&o.camera_id)) {
            let seen = self.seen.entry(o.camera_id).or_insert(t_s);
            *seen = seen.max(t_s);
            if self.rig.pose(o.camera_id).is_some() && o.pixel.0.is_finite() && o.pixel.1.is_finite() {
                self.pending.push((t_s, *o));
            }
        }
        // Close groups oldest first. A group [g0, g0 + window] is complete once
        // every rig camera is in it, has delivered something later (its
        // packets arrive in order), or has gone silent for `hold_s`. Pending
        // is in arrival order, unrelated to capture order: use min/max.
        // One group per packet: the caller publishes one state per call, so a
        // second group closed here would update the tracks but never reach
        // the UI. Packets arrive ~4x faster than groups, so a backlog drains.
        let (mut out, mut flushed) = (Vec::new(), false);
        while let Some(g0) = self.oldest_pending().filter(|_| !flushed) {
            let end = g0 + self.sync_window_s;
            let silent = self.newest_seen - self.hold_s;
            let complete = self.rig.cameras.iter().all(|(id, _, _)| {
                let seen = self.seen.get(id).copied().unwrap_or(self.first_seen);
                (self.seen.contains_key(id) && seen >= end) || seen < silent || self.pending.iter().any(|(t, o)| o.camera_id == *id && *t <= end)
            });
            if !complete && self.newest_seen - g0 <= self.hold_s { break; }
            // Earliest PACKET per camera in [g0, end] (its markers share one
            // stamp). A fast camera's second frame in the same window is
            // dropped, as before: as its own group it would be a one-camera
            // flush that only ages every track.
            let mut first: std::collections::BTreeMap<u8, f64> = Default::default();
            for (t, o) in self.pending.iter().filter(|(t, _)| *t <= end) {
                let f = first.entry(o.camera_id).or_insert(*t);
                *f = f.min(*t);
            }
            let (group, rest): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|(t, _)| *t <= end);
            self.pending = group.into_iter().filter(|(t, o)| first.get(&o.camera_id) == Some(t)).collect();
            out = self.flush(self.newest_pending().unwrap_or(g0));
            self.pending = rest;
            flushed = true;
        }
        if flushed { return out; }
        if observations.is_empty() {
            if self.pending.is_empty() && self.last_flush.is_some_and(|f| t_s - f > 0.05) {
                return self.flush(t_s);
            }
            return self.snapshot();
        }
        Vec::new()
    }

    fn oldest_pending(&self) -> Option<f64> {
        self.pending.iter().map(|(t, _)| *t).reduce(f64::min)
    }

    fn newest_pending(&self) -> Option<f64> {
        self.pending.iter().map(|(t, _)| *t).reduce(f64::max)
    }

    fn flush(&mut self, now_s: f64) -> Vec<TrackedMarker> {
        self.last_flush = Some(now_s);
        let cfg = self.cfg;
        // (camera, ray) per windowed observation, plus its own capture instant.
        let mut rays: Vec<(u8, Ray)> = Vec::new();
        let mut obs: Vec<(f64, Observation)> = Vec::new();
        let mut pix: Vec<(f64, f64)> = Vec::new();
        for (t, mut o) in self.pending.drain(..) {
            if let Some(b) = self.pixel_bias.get(&o.camera_id) { o.pixel = (o.pixel.0 + b.0, o.pixel.1 + b.1); }
            if now_s < t || now_s - t > self.sync_window_s { continue; }
            let (Some(intr), Some(pose)) = (self.rig.intrinsics(o.camera_id), self.rig.pose(o.camera_id)) else { continue };
            let pixel = if !cfg.pixel_updates && o.t_offset_s.is_finite() {
                // Predict each known marker at its row's exposure instant and at
                // the group instant; shift the observed pixel by that motion
                // before cross-camera association. Unknown markers stay raw.
                self.tracks.iter().filter_map(|track| {
                    let velocity = track.kalman.x.fixed_view::<3, 1>(3, 0).into_owned();
                    let at_row = track.kalman.position() + velocity * (t + o.t_offset_s - track.last_seen);
                    let at_group = at_row + velocity * (now_s - t - o.t_offset_s);
                    let row_pixel = project(intr, pose, &at_row)?;
                    let group_pixel = project(intr, pose, &at_group)?;
                    let distance = (o.pixel.0 - row_pixel.0).hypot(o.pixel.1 - row_pixel.1);
                    (distance < 30.0).then_some((distance, (o.pixel.0 + group_pixel.0 - row_pixel.0,
                        o.pixel.1 + group_pixel.1 - row_pixel.1)))
                }).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(o.pixel, |(_, pixel)| pixel)
            } else { o.pixel };
            rays.push((o.camera_id, backproject(intr, pose, pixel)));
            pix.push(pixel);
            obs.push((t + o.t_offset_s, o));
        }
        /* Distinct cameras in the group: what triangulation depends on, not
         * any single node's frame rate. */
        let mut cams: Vec<u8> = rays.iter().map(|r| r.0).collect();
        cams.sort_unstable();
        cams.dedup();
        self.flushes += 1;
        if cams.len() >= self.min_cameras { self.flushes_with_quorum += 1; }
        let clusters = if cams.len() >= self.min_cameras { associate(&rays, &cfg) } else { Vec::new() };

        // Point -> track: Mahalanobis on predicted position, greedy by distance.
        // ponytail: greedy, not Hungarian; the gate keeps markers >~5 sigma apart
        // unambiguous. Switch to Hungarian if ID swaps show up on crossings.
        // 3D sigma of a triangulated point ~ pixel_std x depth / focal.
        let sigmas: Vec<f64> = clusters.iter().map(|c| {
            let depth = (c.point - rays[c.members[0]].1.origin).norm();
            let f = self.rig.intrinsics(rays[c.members[0]].0).map_or(500.0, |i| i.fx);
            // Floor at the rays' own disagreement: rays in one group were
            // captured up to a window apart, so a moving marker triangulates
            // with that much skew error, far above the pixel-noise figure.
            (cfg.pixel_std * depth / f).max(c.max_residual_mm)
        }).collect();
        let mut pairs = Vec::new();
        for (ti, track) in self.tracks.iter().enumerate() {
            let mut k = track.kalman.clone();
            k.predict(now_s - track.last_seen);
            // The cluster point mixes rays up to one window apart: add that
            // motion skew, or a fast marker falls out of its own gate.
            let skew = k.x.fixed_view::<3, 1>(3, 0).norm() * self.sync_window_s;
            let s0 = k.p.fixed_view::<3, 3>(0, 0).into_owned() + Matrix3::identity() * skew.powi(2);
            for (ci, c) in clusters.iter().enumerate() {
                let s = s0 + Matrix3::identity() * sigmas[ci].powi(2);
                let d = c.point - k.position();
                let Some(chol) = s.cholesky() else { continue };
                let m2 = d.dot(&chol.solve(&d));
                if m2 <= cfg.mahalanobis_gate { pairs.push((m2, ti, ci)); }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut track_of = vec![None; clusters.len()];
        let mut hit = vec![false; self.tracks.len()];
        for (_, ti, ci) in pairs {
            if !hit[ti] && track_of[ci].is_none() { hit[ti] = true; track_of[ci] = Some(ti); }
        }
        /* Learn only from confirmed, nearly still markers: a moving one
         * disagrees across cameras by capture-time skew, which is not a
         * calibration error and would be baked in as one. */
        let still: Vec<bool> = track_of.iter().map(|t| t.is_some_and(|ti: usize| {
            let tr = &self.tracks[ti];
            tr.confirmed && tr.kalman.x.fixed_view::<3, 1>(3, 0).norm() < cfg.bias_max_speed
        })).collect();
        self.learn_bias(&clusters, &still, &rays, &pix);

        let window = (1u32 << cfg.confirm_window.min(31)) - 1;
        for (ci, c) in clusters.iter().enumerate() {
            let sigma = sigmas[ci];
            let ti = match track_of[ci] {
                Some(ti) => ti,
                None => {
                    let mut kalman = KalmanMarker3D::new(c.point, cfg.accel_std, sigma);
                    // Position known to triangulation accuracy; velocity unknown (~1 m/s).
                    let (pv, vv) = (sigma.powi(2), 1.0e6);
                    kalman.p = Matrix6::from_diagonal(&Vector6::new(pv, pv, pv, vv, vv, vv));
                    self.tracks.push(Track { id: self.next_id, kalman, last_seen: now_s, born: now_s,
                        hits: 0, misses: 0, history: 0, confirmed: false });
                    self.next_id += 1;
                    hit.push(true);
                    self.tracks.len() - 1
                }
            };
            let before = self.tracks[ti].kalman.position();
            let fresh = self.tracks[ti].hits == 0;
            if !fresh { self.update_track(ti, c, sigma, &obs); }
            let debug = self.debug_sink.is_some()
                .then(|| self.ray_debug(c.members.iter().map(|&m| rays[m]).collect(), Some(c.point), Some(c.max_residual_mm), ""));
            let track = &mut self.tracks[ti];
            track.hits += 1;
            track.misses = 0;
            track.history = (track.history << 1) | 1;
            track.confirmed |= (track.history & window).count_ones() >= cfg.confirm_hits;
            let after = track.kalman.position();
            if let (Some(sink), Some(debug)) = (&self.debug_sink, debug) {
                sink(debug, Some(TrackDebug { measured: c.point.into(), filtered: after.into(), jump_mm: (c.point - before).norm(), reset: fresh }));
            }
        }
        if clusters.is_empty() {
            if let Some(sink) = &self.debug_sink {
                let reason = if cams.len() < self.min_cameras { "quorum" } else { "gate" };
                sink(self.ray_debug(rays.clone(), None, None, reason), None);
            }
        }
        for (ti, track) in self.tracks.iter_mut().enumerate() {
            if !hit[ti] { track.misses += 1; track.history <<= 1; }
        }
        // Culling: stale confirmed tracks (misses / coast time) and tentative
        // tracks that can no longer reach M of N (ghosts that don't persist).
        let tentative_budget = u64::from(cfg.confirm_window.saturating_sub(cfg.confirm_hits));
        self.tracks.retain(|t| t.misses < cfg.max_misses && now_s - t.last_seen <= cfg.max_coast_s
            && (t.confirmed || t.misses <= tentative_budget));
        let out = self.snapshot();
        self.solve_bodies(&out);
        out
    }

    /// EKF update of one track from one cluster. Pixel mode: each member ray's
    /// pixel is applied at its OWN capture instant (row-corrected), so group
    /// time skew becomes filter prediction instead of triangulation error.
    /// Point mode: one 3D update at the group time (the pre-EKF behaviour).
    fn update_track(&mut self, ti: usize, c: &Cluster, sigma: f64, obs: &[(f64, Observation)]) {
        let cfg = self.cfg;
        let rig = &self.rig;
        let track = &mut self.tracks[ti];
        if !cfg.pixel_updates {
            let t = self.last_flush.unwrap_or(track.last_seen);
            track.kalman.predict(t - track.last_seen);
            track.last_seen = track.last_seen.max(t);
            track.kalman.r = Matrix3::identity() * sigma.powi(2);
            track.kalman.update(&c.point);
            return;
        }
        let mut members: Vec<&(f64, Observation)> = c.members.iter().map(|&m| &obs[m]).collect();
        members.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (t, o) in members {
            let (Some(intr), Some(pose)) = (rig.intrinsics(o.camera_id), rig.pose(o.camera_id)) else { continue };
            // Out-of-order inside the group: update without rewinding (sub-ms).
            track.kalman.predict(t - track.last_seen);
            track.last_seen = track.last_seen.max(*t);
            track.kalman.update_pixel(intr, pose, o.pixel, cfg.pixel_std);
        }
    }

    fn ray_debug(&self, rays: Vec<(u8, Ray)>, point: Option<Vector3<f64>>, residual: Option<f64>, rejected: RejectReason) -> RayDebug {
        RayDebug {
            rays: rays.iter().map(|(id, r)| (*id, r.origin.into(), r.dir.into())).collect(),
            point: point.map(Into::into),
            max_residual_mm: residual,
            gate_mm: self.cfg.pair_gate_mm,
            min_cameras: self.min_cameras,
            rejected,
        }
    }

    /// Every live track at `now` (coasting ones extrapolated to it).
    fn snapshot_at(&self, now: f64) -> Vec<TrackedMarker> {
        let window = (1u32 << self.cfg.confirm_window.min(31)) - 1;
        self.tracks.iter().map(|t| {
            let mut k = t.kalman.clone();
            k.predict(now - t.last_seen);
            let v = k.x.fixed_view::<3, 1>(3, 0);
            // Hit ratio over the confirm window x positional certainty
            // (1 at 0 mm sigma, 0.5 at 5 mm).
            let sigma = (k.p[(0, 0)] + k.p[(1, 1)] + k.p[(2, 2)]).max(0.0).sqrt();
            let ratio = f64::from((t.history & window).count_ones()) / f64::from(self.cfg.confirm_window.max(1));
            TrackedMarker {
                id: t.id,
                position: k.position().into(),
                hits: t.hits,
                velocity: [v[0], v[1], v[2]],
                state: if !t.confirmed { "tentative" } else if t.misses > 0 { "coasting" } else { "confirmed" },
                quality: ratio / (1.0 + sigma / 5.0),
                age_s: now - t.born,
            }
        }).collect()
    }

    fn snapshot(&self) -> Vec<TrackedMarker> {
        self.snapshot_at(self.last_flush.unwrap_or(0.0))
    }

    /// Fit every enabled rigid body to this group's confirmed/coasting
    /// tracks; result in `body_poses`. A track serves at most one body.
    fn solve_bodies(&mut self, tracks: &[TrackedMarker]) {
        let mut free: Vec<(u64, Vector3<f64>)> = tracks.iter()
            .filter(|t| t.state != "tentative").map(|t| (t.id, t.position.into())).collect();
        self.body_poses.clear();
        for body in self.bodies.iter().filter(|b| b.enabled) {
            let model: Vec<Vector3<f64>> = body.points_mm.iter().map(|&p| p.into()).collect();
            let prior = self.body_tracks.get(&body.name).cloned().unwrap_or_default();
            let mut m = BodyMatch { model: &model, pts: &free, prior: &prior, tol: self.cfg.body_tolerance_mm,
                max_rms: self.cfg.body_max_rms_mm, cur: vec![None; model.len()], best: None };
            m.search(0);
            let Some(best) = m.best else { self.body_tracks.remove(&body.name); continue };
            let ids: Vec<Option<u64>> = best.assign.iter().map(|a| a.map(|a| free[a].0)).collect();
            let q = nalgebra::UnitQuaternion::from_matrix(&best.r);
            self.body_poses.push(BodyPose {
                name: body.name.clone(), position: best.t.into(), rotation: [q.i, q.j, q.k, q.w], rms_mm: best.rms,
                marker_track_ids: ids.clone(), visible: best.count,
                points_mm: body.points_mm.clone(),
            });
            free.retain(|(id, _)| !ids.contains(&Some(*id)));
            self.body_tracks.insert(body.name.clone(), ids);
        }
    }
}

/// Most markers one body may have: correspondence is a brute-force search.
pub const MAX_BODY_MARKERS: usize = 8;

/// A rigid marker constellation, points in its own body frame (mm).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, Serialize)]
pub struct RigidBody {
    pub name: String,
    pub points_mm: Vec<[f64; 3]>,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool { true }

/// Solved pose: world = R * body + t. `marker_track_ids[i]` = track seen as
/// body point i (null = not visible this group).
#[derive(Debug, Clone, Serialize)]
pub struct BodyPose {
    pub name: String,
    pub position: [f64; 3],
    /// Quaternion [x, y, z, w].
    pub rotation: [f64; 4],
    pub rms_mm: f64,
    pub marker_track_ids: Vec<Option<u64>>,
    pub visible: usize,
    /// Body-frame points, so a reader can draw the constellation.
    pub points_mm: Vec<[f64; 3]>,
}

/// Save-time checks: unique non-empty names, 3..=8 finite, distinct,
/// non-collinear points.
pub fn validate_bodies(bodies: &[RigidBody]) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for b in bodies {
        let name = b.name.trim();
        if name.is_empty() { return Err("body name is empty".into()); }
        if name != b.name || !names.insert(name) { return Err(format!("body name \"{}\" is duplicated or padded", b.name)); }
        let n = b.points_mm.len();
        if !(3..=MAX_BODY_MARKERS).contains(&n) { return Err(format!("{name}: needs 3 to {MAX_BODY_MARKERS} points, has {n}")); }
        if b.points_mm.iter().flatten().any(|v| !v.is_finite()) { return Err(format!("{name}: non-finite coordinate")); }
        let p: Vec<Vector3<f64>> = b.points_mm.iter().map(|&p| p.into()).collect();
        for i in 0..n { for j in i + 1..n {
            if (p[i] - p[j]).norm() < 1.0 { return Err(format!("{name}: points {} and {} coincide", i + 1, j + 1)); }
        } }
        // Some pair of edges from point 0 must span a plane.
        if !spans_plane(&p) { return Err(format!("{name}: points are collinear")); }
    }
    Ok(())
}

/// True when the points are not all on one line (sin > 0.01 between edges).
fn spans_plane(p: &[Vector3<f64>]) -> bool {
    (1..p.len()).any(|i| (i + 1..p.len()).any(|j| {
        let (a, b) = (p[i] - p[0], p[j] - p[0]);
        a.cross(&b).norm() > 0.01 * a.norm() * b.norm()
    }))
}

struct Fit { assign: Vec<Option<usize>>, r: Matrix3<f64>, t: Vector3<f64>, rms: f64, count: usize, sticky: usize }

/// Correspondence search: body point i -> free track index or unseen.
/// A pair is kept only if its distance matches the body's within `tol`
/// against every point already placed; leaves with >= 3 non-collinear
/// points are Kabsch-fitted. Best = most visible, then most agreement with
/// last group's assignment (so symmetric bodies do not flip), then lowest rms.
/// ponytail: brute force, O((tracks+1)^points) before pruning; fine for
/// <= MAX_BODY_MARKERS points and a handful of tracks. Upgrade = seed from the
/// prior assignment / geometric hashing if track counts grow.
struct BodyMatch<'a> {
    model: &'a [Vector3<f64>],
    pts: &'a [(u64, Vector3<f64>)],
    prior: &'a [Option<u64>],
    tol: f64,
    max_rms: f64,
    cur: Vec<Option<usize>>,
    best: Option<Fit>,
}

impl BodyMatch<'_> {
    fn search(&mut self, i: usize) {
        let placed = self.cur[..i].iter().filter(|a| a.is_some()).count();
        if i == self.model.len() {
            if placed >= 3 { self.score(); }
            return;
        }
        for k in 0..self.pts.len() {
            if self.cur[..i].contains(&Some(k)) { continue; }
            let ok = (0..i).all(|j| self.cur[j].is_none_or(|kj| {
                ((self.model[i] - self.model[j]).norm() - (self.pts[k].1 - self.pts[kj].1).norm()).abs() <= self.tol
            }));
            if ok { self.cur[i] = Some(k); self.search(i + 1); }
        }
        // Unseen, only while 3 placed points are still reachable.
        if placed + self.model.len() - i - 1 >= 3 { self.cur[i] = None; self.search(i + 1); }
        self.cur[i] = None;
    }

    fn score(&mut self) {
        let (m, w): (Vec<_>, Vec<_>) = self.cur.iter().enumerate()
            .filter_map(|(i, a)| a.map(|k| (self.model[i], self.pts[k].1))).unzip();
        if !spans_plane(&m) { return; }
        let (r, t, rms) = kabsch(&m, &w);
        if rms > self.max_rms { return; }
        let sticky = self.cur.iter().zip(self.prior).filter(|(a, p)| a.is_some() && a.map(|k| self.pts[k].0) == **p).count();
        let key = (m.len(), sticky, -rms);
        if self.best.as_ref().is_none_or(|b| key > (b.count, b.sticky, -b.rms)) {
            self.best = Some(Fit { assign: self.cur.clone(), r, t, rms, count: m.len(), sticky });
        }
    }
}

/// Least-squares rigid fit world ~ R * model + t (Kabsch, reflection-safe).
pub(crate) fn kabsch(model: &[Vector3<f64>], world: &[Vector3<f64>]) -> (Matrix3<f64>, Vector3<f64>, f64) {
    let n = model.len() as f64;
    let cm = model.iter().sum::<Vector3<f64>>() / n;
    let cw = world.iter().sum::<Vector3<f64>>() / n;
    let h: Matrix3<f64> = model.iter().zip(world).map(|(m, w)| (m - cm) * (w - cw).transpose()).sum();
    let svd = h.svd(true, true);
    let (u, vt) = (svd.u.unwrap(), svd.v_t.unwrap());
    let d = (vt.transpose() * u.transpose()).determinant().signum();
    let r = vt.transpose() * Matrix3::from_diagonal(&Vector3::new(1.0, 1.0, d)) * u.transpose();
    let t = cw - r * cm;
    let sq: f64 = model.iter().zip(world).map(|(m, w)| (r * m + t - w).norm_squared()).sum();
    (r, t, (sq / n).sqrt())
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
        est.ingest(0.0, &[Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 }]);
        est.ingest(0.3, &[]); // past hold_s: camera 2 is treated as silent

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
    /* Self-calibration: camera 3's centroids carry a planted +2/-1.5 px
     * offset (a small rotation error). A still marker seen by all three must
     * teach it back, leaving the consistent cameras near zero. */
    #[test]
    fn learns_back_a_planted_camera_offset() {
        let mut rig = test_rig();
        let mut third = rig.cameras[0].clone();
        third.0 = 3;
        let (r, c) = (third.2.r, nalgebra::Vector3::new(0.0, 500.0, 1000.0));
        let z = (-c).normalize(); let x = nalgebra::Vector3::new(1.0, 0.0, 0.0).cross(&z).normalize(); let y = z.cross(&x);
        third.2 = CameraPose { r: Matrix3::new(x.x, x.y, x.z, y.x, y.y, y.z, z.x, z.y, z.z), t: Vector3::zeros() };
        third.2.t = -third.2.r * c;
        let _ = r;
        rig.cameras.push(third);
        let truth = Vector3::new(20.0, -10.0, 30.0);
        // Worst ray residual of the final group, with learning off vs on.
        let run = |rate: f64| {
            let mut est = Estimator::new(rig.clone());
            est.cfg.bias_learn_rate = rate;
            let last = std::sync::Arc::new(std::sync::Mutex::new(f64::NAN));
            let l2 = last.clone();
            est.set_debug_sink(Box::new(move |rays, _| { if let Some(r) = rays.max_residual_mm { *l2.lock().unwrap() = r; } }));
            for i in 0..900 {
                let obs: Vec<Observation> = rig.cameras.iter().map(|(id, intr, pose)| {
                    let (u, v) = project(intr, pose, &truth).unwrap();
                    let (du, dv) = if *id == 3 { (2.0, -1.5) } else { (0.0, 0.0) };
                    Observation { camera_id: *id, pixel: (u + du, v + dv), t_offset_s: 0.0 }
                }).collect();
                est.ingest(i as f64 / 30.0, &obs);
            }
            let r = *last.lock().unwrap();
            r
        };
        let (off, on) = (run(0.0), run(0.01));
        assert!(off > 3.0 && on < off * 0.1, "residual off {off} mm, learned {on} mm");
    }

    #[test]
    fn quorum_yield_falls_when_one_camera_halves_its_rate() {
        let obs = |cam: u8| Observation { camera_id: cam, pixel: (160.0, 120.0), t_offset_s: 0.0 };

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

    /* Paced 60 Hz grid, camera 2 skips odd slots (an overrunning node). A
     * 20 ms window pairs camera 1's odd-slot sample with camera 2's next even
     * one: rays 16.7 ms apart solved as simultaneous. Half a slot period keeps
     * every group single-instant, so odd slots are camera-1-only windows. */
    #[test]
    fn half_slot_window_never_merges_adjacent_slots() {
        let obs = |cam: u8| Observation { camera_id: cam, pixel: (160.0, 120.0), t_offset_s: 0.0 };
        let run = |window: f64| {
            let mut e = Estimator::new(test_rig());
            e.sync_window_s = window;
            for k in 0..60 {
                let t = k as f64 / 60.0;
                e.ingest(t, &[obs(1)]);
                if k % 2 == 0 { e.ingest(t, &[obs(2)]); }
            }
            e.quorum_yield().expect("windows were flushed")
        };
        // Exactly half the slots hold both cameras; more means slots merged.
        let correct = run(0.5 / 60.0);
        assert!((correct - 0.5).abs() < 0.05, "half-slot window yield {correct}");
        assert!(run(0.02) > 0.6, "20 ms window should merge slots (the bug this guards)");
    }

    /* Live Wi-Fi pattern: each camera's packets arrive in order, but one
     * camera's lag 100 ms behind its peer's. Closing on arrival dropped
     * those as late; holding for every live camera keeps the pairs. */
    #[test]
    fn review_duplicate_slot_keeps_first_packet() {
        let mut e = Estimator::new(test_rig());
        e.sync_window_s = 0.0;
        for _ in 0..1000 {
            e.ingest_from(1, 1.0, &[Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 }]);
        }
        assert_eq!(e.pending.len(), 1);
        e.ingest_from(2, 1.0, &[]);
        e.ingest_from(1, 1.0, &[Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 }]);
        assert_eq!(e.flushes(), 1, "closed slot must not flush twice");
    }

    #[test]
    fn review_empty_peer_completes_slot() {
        let mut e = Estimator::new(test_rig());
        e.sync_window_s = 0.0;
        e.ingest_from(1, 1.0, &[Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 }]);
        e.ingest_from(2, 1.0, &[]);
        assert_eq!(e.flushes(), 1);
        for k in 1..100 { e.ingest_from(1, 1.0 + k as f64 * 0.03, &[Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 }]); }
        assert!(e.flushes() > 80 && e.pending.len() < 10, "silent peer must not deadlock");
    }

    #[test]
    fn lagging_camera_still_pairs_with_its_peer() {
        let obs = |cam: u8| Observation { camera_id: cam, pixel: (160.0, 120.0), t_offset_s: 0.0 };
        let run = |hold: f64| {
            let mut e = Estimator::new(test_rig());
            e.sync_window_s = 0.5 / 30.0;
            e.hold_s = hold;
            for k in 0..90 {
                e.ingest_from(1, k as f64 / 30.0, &[obs(1)]);
                if k >= 3 { e.ingest_from(2, (k - 3) as f64 / 30.0, &[obs(2)]); }
            }
            (e.quorum_yield().unwrap_or(0.0), e.late_observations())
        };
        let (held, late) = run(0.25);
        assert!(held > 0.95 && late == 0, "yield {held} late {late}");
        assert!(run(0.0).0 < 0.5, "no hold must lose the lagging camera (the bug this guards)");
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
    fn rolling_row_alignment_reduces_moving_marker_3d_error() {
        let rig = test_rig();
        let velocity = Vector3::new(800.0, 0.0, 0.0);
        let truth = Vector3::new(30.0, -20.0, 50.0);
        let mut est = Estimator::new(rig.clone());
        let initial = truth - velocity * 0.02;
        let seed: Vec<_> = rig.cameras.iter().map(|(id, intr, pose)| Observation {
            camera_id: *id, pixel: project(intr, pose, &initial).unwrap(), t_offset_s: 0.0,
        }).collect();
        est.ingest(0.0, &seed);
        est.tracks[0].kalman.x.fixed_view_mut::<3, 1>(3, 0).copy_from(&velocity);
        let offsets = [0.001, 0.012]; // different sensor rows, ~25 us/row
        let observations: Vec<_> = rig.cameras.iter().zip(offsets).map(|((id, intr, pose), offset)| Observation {
            camera_id: *id, pixel: project(intr, pose, &(truth + velocity * offset)).unwrap(), t_offset_s: offset,
        }).collect();
        let raw: Vec<_> = observations.iter().map(|o| {
            let intr = rig.intrinsics(o.camera_id).unwrap();
            let pose = rig.pose(o.camera_id).unwrap();
            (o.camera_id, backproject(intr, pose, o.pixel))
        }).collect();
        let raw_error = (associate(&raw, &est.cfg)[0].point - truth).norm();
        let out = est.ingest(0.02, &observations);
        let aligned_error = (Vector3::from(out[0].position) - truth).norm();
        eprintln!("rolling row 3D error: raw {raw_error:.3} mm, aligned {aligned_error:.3} mm");
        assert!(aligned_error < raw_error * 0.5, "rolling row alignment: raw {raw_error:.3} mm, aligned {aligned_error:.3} mm");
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
                pixel: project(intr, pose, &world).unwrap(), t_offset_s: 0.0,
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
                    pixel: project(intr, pose, &world).unwrap(), t_offset_s: 0.0,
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
            Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 },
            Observation { camera_id: 2, pixel: (310.0, 30.0), t_offset_s: 0.0 },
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
                pixel: project(intr, pose, &world).unwrap(), t_offset_s: 0.0,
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
            camera_id: *id, pixel: project(intr, pose, &world).unwrap(), t_offset_s: 0.0,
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
        let obs = Observation { camera_id: 1, pixel: (160.0, 120.0), t_offset_s: 0.0 };
        est.ingest(1.000, &[obs]);
        assert_eq!(est.oldest_pending(), Some(1.000));
        // 30 ms later: past the 20 ms window, so the group must expire.
        est.ingest(1.030, &[Observation { camera_id: 2, pixel: (160.0, 120.0), t_offset_s: 0.0 }]);
        assert!(
            est.oldest_pending().is_none_or(|t| t >= 1.030),
            "stale 1.000 s sample must not survive: {:?}", est.oldest_pending()
        );
    }

    fn observations(rig: &Rig) -> Vec<Observation> {
        rig.cameras.iter().map(|(id, intr, pose)| Observation {
            camera_id: *id, pixel: project(intr, pose, &Vector3::zeros()).unwrap(), t_offset_s: 0.0,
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
            assert!(i < 80 || est.pending.len() <= 3, "pending {} at {i}", est.pending.len());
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
        est.ingest(0.1, &[]);
        let out = est.ingest(0.2, &[]);
        assert!((out[0].position[0] - 20.0).abs() < 1e-8, "{:?}", out[0]);
        assert_eq!(out[0].velocity[0], 100.0);
    }

    /// Three cameras, two moving markers: both triangulate from all rays
    /// (no cross-marker ghosts) and each ID stays on its own marker.
    #[test]
    fn two_markers_track_with_stable_ids_and_no_ghosts() {
        let mut rig = test_rig();
        // Camera 3 above the pair (y = -500), looking at the origin.
        let eye = Vector3::new(0.0, -500.0, 1000.0);
        let z = (-eye).normalize();
        let x = Vector3::new(0.0, 1.0, 0.0).cross(&z).normalize();
        let r = Matrix3::from_rows(&[x.transpose(), z.cross(&x).transpose(), z.transpose()]);
        rig.cameras.push((3, rig.cameras[0].1, CameraPose { r, t: -r * eye }));
        let mut est = Estimator::new(rig.clone());
        let mut ids: Vec<(u64, usize)> = Vec::new();
        for k in 0..10 {
            let t = f64::from(k) / 60.0;
            // 12 mm apart, inside each other's gate: assignment must pick the nearer track.
            let markers = [Vector3::new(300.0 * t, 0.0, 0.0), Vector3::new(300.0 * t, 12.0, 0.0)];
            let obs: Vec<Observation> = rig.cameras.iter().flat_map(|(id, intr, pose)| {
                markers.iter().map(move |m| Observation { camera_id: *id, pixel: project(intr, pose, m).unwrap(), t_offset_s: 0.0 })
            }).collect();
            let out = est.ingest(t, &obs);
            assert_eq!(out.len(), 2, "frame {k}: {out:?}");
            // Truth index of each id, by nearest marker.
            let now: Vec<(u64, usize)> = out.iter().map(|m| {
                let d: Vec<f64> = markers.iter().map(|g| (Vector3::from(m.position) - g).norm()).collect();
                assert!(d[0].min(d[1]) < 2.0, "frame {k}: {m:?}");
                (m.id, usize::from(d[1] < d[0]))
            }).collect();
            if !ids.is_empty() { assert_eq!(now, ids, "frame {k}: IDs must not churn"); }
            ids = now;
        }
        assert!(est.tracks.iter().all(|t| t.confirmed));
    }

    /// A one-off point is a tentative track that dies once it can no longer
    /// reach M of N; it never reports as confirmed.
    #[test]
    fn transient_point_stays_tentative_and_is_culled() {
        let rig = test_rig();
        let obs = observations(&rig);
        let mut est = Estimator::new(rig);
        assert_eq!(est.ingest(0.0, &obs)[0].state, "tentative");
        let mut states = Vec::new();
        for k in 1..6 {
            let t = f64::from(k) * 0.03;
            // Only camera 1 sees it now; camera 2 sends empty packets.
            states.extend(est.ingest_from(1, t, &obs[..1]).iter().map(|m| m.state));
            states.extend(est.ingest_from(2, t, &[]).iter().map(|m| m.state));
        }
        assert!(states.iter().all(|s| *s == "tentative"), "{states:?}");
        assert!(est.tracks.is_empty(), "ghost must be culled");
        // Knobs: partial JSON keeps defaults for the rest.
        let cfg: TrackingConfig = serde_json::from_str(r#"{"confirm_hits": 2}"#).unwrap();
        assert_eq!((cfg.confirm_hits, cfg.confirm_window), (2, 5));
    }

    /* A rectangle has four equally good fits (its 180 degree symmetries).
     * Under noise the lowest-rms one changes group to group; the previous
     * assignment must win so the published pose never flips. */
    #[test]
    fn symmetric_body_keeps_its_marker_assignment() {
        let mut est = Estimator::new(test_rig());
        let rect = [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 60.0, 0.0], [0.0, 60.0, 0.0]];
        est.set_bodies(vec![RigidBody { name: "rect".into(), points_mm: rect.to_vec(), enabled: true }]);
        let mut seed = 7u64;
        let mut noise = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5 };
        let mut first = None;
        for group in 0..50 {
            // Track order changes as tracks die and respawn; symmetric fits tie
            // exactly, so without the sticky prior the first-found one wins.
            let mut tracks: Vec<TrackedMarker> = rect.iter().enumerate().map(|(i, p)| TrackedMarker {
                id: 10 + i as u64, position: [p[0] + 200.0 + noise(), p[1] + noise(), p[2] + 500.0 + noise()],
                hits: 9, velocity: [0.0; 3], state: "confirmed", quality: 1.0, age_s: 1.0,
            }).collect();
            tracks.rotate_left(group % 4);
            est.solve_bodies(&tracks);
            let pose = est.body_poses().first().expect("rect fitted").clone();
            assert!(pose.rms_mm < 2.0 && pose.visible == 4, "{pose:?}");
            assert_eq!(first.get_or_insert(pose.marker_track_ids.clone()), &pose.marker_track_ids, "assignment flipped");
        }
    }
}
