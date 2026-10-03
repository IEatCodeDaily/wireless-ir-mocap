//! Robot arm in Studio: one worker thread owns the arm (serial I/O is
//! blocking), runs the follow loop at 20 Hz on the newest tracking frame,
//! and publishes an `arm` event. Routes only enqueue commands, so STOP is
//! never stuck behind a slow request.
//!
//! - GET  /api/arm               status snapshot (also pushed as `arm`)
//! - GET  /api/arm/ports         USB serial ports, Dobot bridges flagged
//! - POST /api/arm/connect       {driver: "dobot"|"sim", port?}
//! - POST /api/arm/disconnect | stop | home | calibrate
//! - POST /api/arm/move          {xyz}  robot frame, clamped to the workspace
//! - POST /api/arm/follow        {enabled}
//! - PUT  /api/arm/config        ArmConfig
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use axum::{extract::State, Json};
use mocap_io::arm::{self, Arm, ArmPose, CalSample, Calibration, Drift, FollowParams, FollowStep, Workspace, V3};
use mocap_io::tracking::{BodyPose, TrackedMarker};
use nalgebra::{Matrix3, Quaternion, UnitQuaternion};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{publish, ApiError, ApiResult, AppState};

const TICK: Duration = Duration::from_millis(50);
/// Older tracking than this is "target lost": the arm holds still.
const STALE: Duration = Duration::from_millis(250);
/// Arm motionless this long = its IR fix is no longer lagging it.
const STILL: Duration = Duration::from_millis(300);
const SETTLE: Duration = Duration::from_millis(600);
const COLLECT: Duration = Duration::from_millis(800);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ArmConfig {
    pub follow: FollowParams,
    pub workspace: Workspace,
    /// Rigid body (Tracking > Objects) mounted on the tool plate.
    pub ee_body: String,
    /// Controller PTP velocity/acceleration ratio, percent.
    pub speed_pct: f64,
}

impl Default for ArmConfig {
    fn default() -> Self {
        Self { follow: FollowParams::default(), workspace: Workspace::default(), ee_body: "dobot-ee".into(), speed_pct: 50.0 }
    }
}

impl ArmConfig {
    fn validate(&self) -> Result<(), String> {
        let (f, w) = (&self.follow, &self.workspace);
        let nums = [f.distance_mm, f.gain, f.max_step_mm, f.deadband_mm, f.drift_gain, w.r_min_mm, w.r_max_mm, w.z_min_mm, w.z_max_mm, w.yaw_max_deg, self.speed_pct];
        if nums.iter().any(|v| !v.is_finite()) { return Err("config values must be finite".into()) }
        if !(0.0..=1.0).contains(&f.gain) || !(0.0..=1.0).contains(&f.drift_gain) { return Err("gains must be 0..1".into()) }
        if f.distance_mm <= 0.0 || f.max_step_mm <= 0.0 || f.deadband_mm < 0.0 { return Err("distance and max step must be > 0, deadband >= 0".into()) }
        if w.r_min_mm >= w.r_max_mm || w.z_min_mm >= w.z_max_mm || !(0.0..=180.0).contains(&w.yaw_max_deg) { return Err("workspace bounds are inverted or out of range".into()) }
        if !(1.0..=100.0).contains(&self.speed_pct) { return Err("speed must be 1..100 %".into()) }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved { #[serde(default)] config: ArmConfig, calibration: Option<Calibration> }

#[derive(Debug, Clone, Serialize)]
pub struct ArmStatus {
    /// "sim" | "dobot COM5"; None = no arm.
    pub connected: Option<String>,
    /// "idle" | "calibrating" | "following"
    pub mode: &'static str,
    pub pose: Option<ArmPose>,
    pub alarm: bool,
    pub error: Option<String>,
    /// World frame (IR), mm.
    pub target: Option<[f64; 3]>,
    pub target_id: Option<u64>,
    pub ee_ir: Option<[f64; 3]>,
    pub drift_mm: [f64; 3],
    pub follow: Option<FollowStep>,
    pub calibration: Option<Calibration>,
    /// (stop reached, total stops, poses captured)
    pub calibration_progress: Option<(usize, usize, usize)>,
    pub config: ArmConfig,
}

enum Cmd { Connect { driver: String, port: Option<String> }, Disconnect, Stop, Home, Move([f64; 3]), Calibrate, Follow(bool), Config(ArmConfig) }

/// Newest tracking group, written by the pose pipeline.
struct Frame { at: Instant, tracks: Vec<TrackedMarker>, bodies: Vec<BodyPose> }

pub struct ArmHub { tx: Mutex<Sender<Cmd>>, rx: Mutex<Option<Receiver<Cmd>>>, frame: Mutex<Option<Frame>>, status: Mutex<ArmStatus> }

fn path() -> std::path::PathBuf { crate::studio_dir().join("arm.json") }

impl ArmHub {
    pub fn new() -> Self {
        let saved: Saved = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let (tx, rx) = channel();
        Self {
            tx: Mutex::new(tx), rx: Mutex::new(Some(rx)), frame: Mutex::new(None),
            status: Mutex::new(ArmStatus {
                connected: None, mode: "idle", pose: None, alarm: false, error: None, target: None, target_id: None,
                ee_ir: None, drift_mm: [0.0; 3], follow: None, calibration: saved.calibration, calibration_progress: None, config: saved.config,
            }),
        }
    }

    /// Called once per closed tracking group. Cheap: a clone of a few tracks.
    pub fn observe(&self, tracks: &[TrackedMarker], bodies: &[BodyPose]) {
        *self.frame.lock() = Some(Frame { at: Instant::now(), tracks: tracks.to_vec(), bodies: bodies.to_vec() });
    }

    fn send(&self, cmd: Cmd) { let _ = self.tx.lock().send(cmd); }
}

impl Default for ArmHub { fn default() -> Self { Self::new() } }

pub fn start(state: AppState) {
    let Some(rx) = state.arm.rx.lock().take() else { return };
    std::thread::Builder::new().name("arm".into()).spawn(move || Worker::new(state).run(rx)).expect("spawn arm worker");
}

enum Mode {
    Idle,
    Following { dir: V3, target_id: Option<u64> },
    Calibrating { stops: Vec<[f64; 3]>, i: usize, sent: bool, reached: Option<Instant>, buf: Vec<(Matrix3<f64>, V3)>, samples: Vec<CalSample> },
}

struct Worker { state: AppState, arm: Option<Box<dyn Arm>>, mode: Mode, drift: Drift, last_xyz: Option<V3>, still_since: Instant, tick: u64 }

fn e(err: impl std::fmt::Display) -> String { err.to_string() }

fn body_pose(b: &BodyPose) -> (Matrix3<f64>, V3) {
    let [x, y, z, w] = b.rotation;
    (UnitQuaternion::from_quaternion(Quaternion::new(w, x, y, z)).to_rotation_matrix().into_inner(), V3::from(b.position))
}

impl Worker {
    fn new(state: AppState) -> Self {
        Self { state, arm: None, mode: Mode::Idle, drift: Drift::default(), last_xyz: None, still_since: Instant::now(), tick: 0 }
    }

    fn set<F: FnOnce(&mut ArmStatus)>(&self, f: F) { f(&mut self.state.arm.status.lock()) }
    fn fail(&mut self, e: impl std::fmt::Display) {
        if let Some(a) = self.arm.as_mut() { let _ = a.stop(); }
        self.mode = Mode::Idle;
        let msg = e.to_string();
        tracing::warn!(error = %msg, "arm");
        self.set(|s| { s.error = Some(msg); s.mode = "idle"; s.calibration_progress = None; });
    }

    fn save(&self) {
        let s = self.state.arm.status.lock();
        let text = serde_json::to_string_pretty(&Saved { config: s.config.clone(), calibration: s.calibration.clone() }).unwrap_or_default();
        drop(s);
        let tmp = path().with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path())) { tracing::warn!(error = %e, "save arm.json"); }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let started = Instant::now();
            while let Ok(cmd) = rx.try_recv() { self.handle(cmd) }
            if let Err(e) = self.step() { self.fail(e) }
            self.tick += 1;
            if self.tick % 2 == 0 { publish(&self.state, "arm", &*self.state.arm.status.lock()); }
            std::thread::sleep(TICK.saturating_sub(started.elapsed()));
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        self.set(|s| s.error = None);
        let r: Result<(), String> = (|| {
            match cmd {
                Cmd::Stop => { self.mode = Mode::Idle; if let Some(a) = self.arm.as_mut() { a.stop().map_err(e)?; a.clear_alarms().map_err(e)?; } }
                Cmd::Connect { driver, port } => {
                    self.mode = Mode::Idle;
                    self.arm = None;
                    let speed = self.state.arm.status.lock().config.speed_pct;
                    let (arm, name): (Box<dyn Arm>, String) = match (driver.as_str(), port) {
                        ("sim", _) => (Box::new(arm::SimArm::new()), "sim".into()),
                        ("dobot", Some(p)) => (Box::new(arm::Dobot::open(&p, speed).map_err(e)?), format!("dobot {p}")),
                        ("dobot", None) => return Err("dobot needs a serial port".into()),
                        (d, _) => return Err(format!("unknown arm driver {d:?}")),
                    };
                    self.arm = Some(arm);
                    self.set(|s| s.connected = Some(name));
                }
                Cmd::Disconnect => { if let Some(mut a) = self.arm.take() { let _ = a.stop(); } self.mode = Mode::Idle; self.set(|s| { s.connected = None; s.pose = None; }); }
                Cmd::Config(c) => { self.set(|s| s.config = c); self.save(); }
                cmd => {
                    let arm = self.arm.as_mut().ok_or("no arm connected")?;
                    let cfg = self.state.arm.status.lock().config.clone();
                    match cmd {
                        Cmd::Home => { self.mode = Mode::Idle; arm.home().map_err(e)? }
                        Cmd::Move(p) => { self.mode = Mode::Idle; arm.move_to(cfg.workspace.clamp(p.into()).into()).map_err(e)? }
                        Cmd::Follow(false) => { self.mode = Mode::Idle; arm.stop().map_err(e)? }
                        Cmd::Follow(true) => {
                            if self.state.arm.status.lock().calibration.is_none() { return Err("calibrate the arm before following".into()) }
                            self.mode = Mode::Following { dir: V3::x(), target_id: None };
                        }
                        Cmd::Calibrate => {
                            let stops = arm::calibration_grid(&cfg.workspace);
                            self.mode = Mode::Calibrating { stops, i: 0, sent: false, reached: None, buf: Vec::new(), samples: Vec::new() };
                        }
                        _ => unreachable!(),
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = r { self.fail(e) }
        // Reflect a stop at once, not on the next tick.
        if matches!(self.mode, Mode::Idle) { self.set(|s| { s.mode = "idle"; s.follow = None; s.calibration_progress = None; }) }
    }

    fn step(&mut self) -> Result<(), String> {
        let Some(arm) = self.arm.as_mut() else { return Ok(()) };
        let pose = arm.pose().map_err(e)?;
        let alarm = self.tick % 10 == 0 && arm.alarm().map_err(e)?;
        let xyz = V3::from(pose.xyz);
        if self.last_xyz.is_none_or(|l| (l - xyz).norm() > 0.5) { self.still_since = Instant::now() }
        self.last_xyz = Some(xyz);
        let still = self.still_since.elapsed() >= STILL;

        let (cal, cfg) = { let s = self.state.arm.status.lock(); (s.calibration.clone(), s.config.clone()) };
        let (tracks, bodies) = self.state.arm.frame.lock().as_ref()
            .filter(|f| f.at.elapsed() < STALE)
            .map(|f| (f.tracks.clone(), f.bodies.clone()))
            .unwrap_or_default();
        let ee = bodies.iter().find(|b| b.name == cfg.ee_body).map(body_pose);
        let ee_tool = match (&cal, &ee) { (Some(c), Some((r, t))) => Some(c.tool(r, t)), _ => None };
        if let (Some(c), Some(tool), true) = (&cal, ee_tool, still) { self.drift.update(tool, xyz, c, cfg.follow.drift_gain) }
        // Single-dot targets: confirmed tracks that no rigid body claimed.
        let claimed: Vec<u64> = bodies.iter().flat_map(|b| b.marker_track_ids.iter().flatten().copied()).collect();
        let free: Vec<&TrackedMarker> = tracks.iter().filter(|t| t.state != "tentative" && !claimed.contains(&t.id)).collect();

        let mut follow = None;
        let mut target = None;
        let mut mode_name = "idle";
        let mut progress = None;
        let mut done_cal = None;
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Following { dir, target_id } => {
                mode_name = "following";
                let c = cal.as_ref().expect("follow requires calibration");
                let tool_world = c.to_world(xyz) + self.drift.0;
                // Keep the same dot while it lives; otherwise the one nearest the tool.
                let pick = free.iter().find(|t| Some(t.id) == *target_id)
                    .or_else(|| free.iter().min_by(|a, b| (V3::from(a.position) - tool_world).norm().total_cmp(&(V3::from(b.position) - tool_world).norm())));
                if let Some(t) = pick {
                    *target_id = Some(t.id);
                    target = Some((t.id, t.position));
                    let s = arm::follow_step(t.position.into(), xyz, &self.drift, c, dir, &cfg.follow, &cfg.workspace);
                    if let Some(cmd) = s.command_robot { arm.stream_to(cmd).map_err(e)?; }
                    follow = Some(s);
                }
            }
            Mode::Calibrating { stops, i, sent, reached, buf, samples } => {
                mode_name = "calibrating";
                if *i < stops.len() {
                    if !*sent { arm.move_to(stops[*i]).map_err(e)?; *sent = true; }
                    else if reached.is_none() && arm.idle().map_err(e)? { *reached = Some(Instant::now()); buf.clear(); }
                    else if let Some(at) = *reached {
                        let age = at.elapsed();
                        if age >= SETTLE { if let Some(p) = ee { buf.push(p) } }
                        if age >= SETTLE + COLLECT {
                            // ponytail: a stop where the body was hidden is skipped, not retried.
                            if buf.len() >= 3 { if let Some((r, t)) = arm::mean_pose(buf) { samples.push(CalSample { robot: xyz, body_r: r, body_t: t }) } }
                            *i += 1; *sent = false; *reached = None;
                        }
                    }
                    progress = Some((*i, stops.len(), samples.len()));
                } else {
                    done_cal = Some(arm::fit_calibration(samples));
                }
            }
        }
        if let Some(fit) = done_cal {
            self.mode = Mode::Idle;
            mode_name = "idle";
            let c = fit.map_err(e)?;
            self.drift = Drift::default();
            self.set(|s| s.calibration = Some(c));
            self.save();
        }
        if self.state.recorder.is_active() {
            let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
            self.state.recorder.record_arm(crate::frame_recorder::RecordedArm {
                unix_us, joints_deg: [pose.joints[0], pose.joints[1], pose.joints[2]], robot_xyz: pose.xyz,
                command_robot: follow.as_ref().and_then(|f| f.command_robot),
                reported_world: cal.as_ref().map(|c| c.to_world(xyz).into()), ir_tool: ee_tool.map(Into::into),
            });
        }
        let drift = self.drift.0;
        self.set(|s| {
            s.pose = Some(pose); s.alarm = alarm || (s.alarm && self.tick % 10 != 0); s.mode = mode_name; s.follow = follow;
            s.target = target.map(|t| t.1); s.target_id = target.map(|t| t.0); s.ee_ir = ee_tool.map(Into::into);
            s.drift_mm = drift.into(); s.calibration_progress = progress;
        });
        Ok(())
    }
}

// -------------------------------------------------------------------- routes

pub async fn status(State(state): State<AppState>) -> Json<ArmStatus> { Json(state.arm.status.lock().clone()) }

pub async fn ports() -> Json<Vec<arm::ArmPort>> { Json(tokio::task::spawn_blocking(arm::list_ports).await.unwrap_or_default()) }

#[derive(Deserialize)]
pub struct ConnectRequest { driver: String, #[serde(default)] port: Option<String> }

pub async fn connect(State(state): State<AppState>, Json(r): Json<ConnectRequest>) -> ApiResult<&'static str> {
    if !matches!(r.driver.as_str(), "sim" | "dobot") { return Err(ApiError("driver must be \"sim\" or \"dobot\"".into())) }
    state.arm.send(Cmd::Connect { driver: r.driver, port: r.port });
    Ok("connecting")
}

pub async fn disconnect(State(state): State<AppState>) -> &'static str { state.arm.send(Cmd::Disconnect); "ok" }
pub async fn stop(State(state): State<AppState>) -> &'static str { state.arm.send(Cmd::Stop); "ok" }
pub async fn home(State(state): State<AppState>) -> &'static str { state.arm.send(Cmd::Home); "ok" }
pub async fn calibrate(State(state): State<AppState>) -> &'static str { state.arm.send(Cmd::Calibrate); "ok" }

#[derive(Deserialize)]
pub struct MoveRequest { xyz: [f64; 3] }

pub async fn move_to(State(state): State<AppState>, Json(r): Json<MoveRequest>) -> ApiResult<&'static str> {
    if r.xyz.iter().any(|v| !v.is_finite()) { return Err(ApiError("xyz must be finite millimetres".into())) }
    state.arm.send(Cmd::Move(r.xyz));
    Ok("ok")
}

#[derive(Deserialize)]
pub struct FollowRequest { enabled: bool }

pub async fn follow(State(state): State<AppState>, Json(r): Json<FollowRequest>) -> &'static str { state.arm.send(Cmd::Follow(r.enabled)); "ok" }

pub async fn config(State(state): State<AppState>, Json(c): Json<ArmConfig>) -> ApiResult<Json<ArmConfig>> {
    c.validate().map_err(ApiError)?;
    state.arm.send(Cmd::Config(c.clone()));
    Ok(Json(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(id: u64, p: V3) -> TrackedMarker {
        TrackedMarker { id, position: p.into(), hits: 10, velocity: [0.0; 3], state: "confirmed", quality: 1.0, age_s: 1.0 }
    }

    /// The real worker + sim arm, fed through `observe` like the pose
    /// pipeline does: calibrate -> follow a moving dot -> hold the distance.
    #[test]
    fn sim_arm_calibrates_then_holds_distance_from_a_moving_dot() {
        let dir = std::env::temp_dir().join(format!("arm-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("MOCAP_STUDIO_DIR", &dir);
        let state = crate::response_tests::test_state_for_arm();
        // Robot -> world: rotated and offset, as a real rig would be.
        let (r, t) = (UnitQuaternion::from_euler_angles(0.0, 0.0, 0.6).to_rotation_matrix().into_inner(), V3::new(-300.0, 120.0, 40.0));
        let mount = UnitQuaternion::from_euler_angles(0.0, 0.0, 0.3);
        let tool = V3::new(20.0, 0.0, 0.0);
        let pts = vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0], [0.0, 30.0, 0.0]];
        let mut w = Worker::new(state.clone());
        let tick = |w: &mut Worker, dot: Option<V3>| {
            // Cameras see the end-effector body where the arm really is.
            if let Some(a) = w.arm.as_mut() {
                let p = V3::from(a.pose().unwrap().xyz);
                let q = UnitQuaternion::from_matrix(&r) * UnitQuaternion::from_euler_angles(0.0, 0.0, p.y.atan2(p.x)) * mount;
                let body_t = r * p + t - q * tool;
                let mut tracks = Vec::new();
                if let Some(d) = dot { tracks.push(marker(99, d)) }
                let body = BodyPose { name: "dobot-ee".into(), position: body_t.into(), rotation: [q.i, q.j, q.k, q.w], rms_mm: 0.1,
                    marker_track_ids: vec![Some(1), Some(2), Some(3)], visible: 3, points_mm: pts.clone() };
                state.arm.observe(&tracks, &[body]);
            }
            w.step().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        };
        w.handle(Cmd::Config(ArmConfig { speed_pct: 100.0, ..Default::default() }));
        w.handle(Cmd::Connect { driver: "sim".into(), port: None });
        w.handle(Cmd::Follow(true));
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("calibrate"), "follow must refuse before calibration");

        w.handle(Cmd::Calibrate);
        let started = Instant::now();
        while state.arm.status.lock().calibration.is_none() {
            assert!(started.elapsed() < Duration::from_secs(60), "calibration never finished: {:?}", state.arm.status.lock().calibration_progress);
            assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
            tick(&mut w, None);
        }
        let cal = state.arm.status.lock().calibration.clone().unwrap();
        assert!(cal.rms_mm < 0.5 && cal.points == 12, "calibration {cal:?}");
        assert!(dir.join("arm.json").is_file(), "calibration not persisted");

        w.handle(Cmd::Follow(true));
        // Arm pose lands in the session recording while one is running.
        state.recorder.start(&dir, "tracking").expect("start recording");
        let before = state.recorder.recorded();
        // Dot wanders through the reachable volume, in world coordinates.
        for i in 0..400 {
            let s = f64::from(i) * 0.02;
            let dot = r * V3::new(140.0 + 40.0 * s.sin(), 30.0 * s.cos(), 40.0) + t;
            tick(&mut w, Some(dot));
        }
        let recorded = state.recorder.recorded() - before;
        let rrd = state.recorder.stop().expect("stop recording");
        assert!(recorded >= 300, "arm ticks recorded: {recorded}");
        assert!(std::fs::metadata(&rrd).map_or(0, |m| m.len()) > 10_000, "rrd too small");
        let st = state.arm.status.lock().clone();
        assert_eq!(st.mode, "following");
        let f = st.follow.expect("following produced no step");
        assert_eq!(st.target_id, Some(99));
        assert!((f.distance_mm - st.config.follow.distance_mm).abs() < 10.0, "holding {:.1} mm", f.distance_mm);
        // Target lost -> no commands, arm holds.
        for _ in 0..10 { tick(&mut w, None) }
        assert!(state.arm.status.lock().follow.is_none());
        w.handle(Cmd::Stop);
        assert_eq!(state.arm.status.lock().mode, "idle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_rejects_unsafe_values() {
        assert!(ArmConfig::default().validate().is_ok());
        let mut c = ArmConfig::default();
        c.follow.gain = 3.0;
        assert!(c.validate().is_err());
        let mut c = ArmConfig::default();
        c.workspace.r_min_mm = 400.0;
        assert!(c.validate().is_err());
        let mut c = ArmConfig::default();
        c.follow.distance_mm = f64::NAN;
        assert!(c.validate().is_err());
    }
}
