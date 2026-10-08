//! Robot arm in Studio: one worker thread owns the arm (serial I/O is
//! blocking), runs the follow loop at 20 Hz on the newest tracking frame,
//! and publishes an `arm` event. Routes only enqueue commands, so STOP is
//! never stuck behind a slow request.
//!
//! IR sees the arm through ONE tracked rigid body on the end effector
//! (`ArmConfig::ee_body`, defined on the Tracking page). Calibration maps
//! the controller's tool point to that body: robot -> world transform +
//! the tool point in the body frame.
//!
//! - GET  /api/arm               status snapshot (also pushed as `arm`)
//! - GET  /api/arm/ports         USB serial ports, Dobot bridges flagged
//! - POST /api/arm/connect       {driver: "dobot"|"sim", port?}
//! - POST /api/arm/disconnect | stop | home | calibrate | clear-alarms
//! - POST /api/arm/move          {xyz, frame?: "robot"|"world"}  out of reach = snapped to the nearest reachable point
//! - POST /api/arm/follow        {enabled, target_id?}
//! - POST /api/arm/touch         {target_id}  tool tip resting on that dot: pins the tip height
//! - PUT  /api/arm/config        ArmConfig
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use axum::{extract::State, Json};
use mocap_io::arm::{self, Arm, ArmPose, CalSample, Calibration, Drift, FollowParams, FollowStep, SimEe, Workspace, V3};
use mocap_io::tracking::{BodyPose, TrackedMarker};
use nalgebra::{Matrix3, Quaternion, UnitQuaternion};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{publish, ApiError, ApiResult, AppState};

const TICK: Duration = Duration::from_millis(50);
/// Older tracking than this is "target lost": the arm stops.
const STALE: Duration = Duration::from_millis(250);
/// Arm motionless this long = its IR fix is no longer lagging it.
const STILL: Duration = Duration::from_millis(300);
const SETTLE: Duration = Duration::from_millis(600);
const COLLECT: Duration = Duration::from_millis(800);
/// The sim end effector's name (it is not on the Tracking page).
const SIM_EE: &str = "sim end effector";
/// While idle, ask the controller for a lost-step check this often.
const LOST_STEP_EVERY: Duration = Duration::from_secs(2);
/// Live residual history kept for the page's sparkline (20 Hz ticks: 10 s).
const RESIDUAL_HISTORY: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ArmConfig {
    pub follow: FollowParams,
    pub workspace: Workspace,
    /// Controller PTP velocity/acceleration ratio, percent.
    pub speed_pct: f64,
    /// Tracked rigid body on the end effector (Tracking page name).
    pub ee_body: String,
    pub trust: TrustParams,
}

/// When the arm's own pose stops being believed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct TrustParams {
    /// |IR tool - mapped reported tool| above this...
    pub residual_mm: f64,
    /// ...for this many ticks in a row (20 Hz) = the arm was moved or lost steps.
    pub frames: u32,
    /// Controller lost-step threshold: step count vs angle sensors, degrees.
    pub lost_step_deg: f64,
}

impl Default for TrustParams { fn default() -> Self { Self { residual_mm: 5.0, frames: 10, lost_step_deg: 5.0 } } }

impl Default for ArmConfig {
    fn default() -> Self { Self { follow: FollowParams::default(), workspace: Workspace::default(), speed_pct: 50.0, ee_body: "dobot-ee".into(), trust: TrustParams::default() } }
}

impl ArmConfig {
    fn validate(&self) -> Result<(), String> {
        let (f, w, t) = (&self.follow, &self.workspace, &self.trust);
        let nums = [f.distance_mm, f.gain, f.max_step_mm, f.deadband_mm, f.drift_gain, w.floor_z_mm, w.no_go_r_mm, w.no_go_z_mm, self.speed_pct, t.residual_mm, t.lost_step_deg];
        if nums.iter().chain(w.joint_limits.iter().flatten()).any(|v| !v.is_finite()) { return Err("config values must be finite".into()) }
        if !(0.0..=1.0).contains(&f.gain) || !(0.0..=1.0).contains(&f.drift_gain) { return Err("gains must be 0..1".into()) }
        if f.distance_mm <= 0.0 || f.max_step_mm <= 0.0 || f.deadband_mm < 0.0 { return Err("distance and max step must be > 0, deadband >= 0".into()) }
        // Per-arm joint limits may only tighten the manual's.
        for (k, ([lo, hi], [mlo, mhi])) in w.joint_limits.iter().zip(arm::JOINT_LIMITS).enumerate() {
            if lo >= hi || *lo < mlo || *hi > mhi { return Err(format!("J{} limits must lie inside {mlo}…{mhi}° and not be inverted", k + 1)) }
        }
        if w.floor_z_mm < arm::TABLE_Z_MM { return Err("the floor can't be below the table".into()) }
        if t.residual_mm <= 0.0 || t.frames == 0 || t.lost_step_deg <= 0.0 { return Err("trust thresholds must be > 0".into()) }
        // The base rim zone can be moved, not removed.
        if w.no_go_r_mm < 100.0 || w.no_go_z_mm < arm::TABLE_Z_MM + 50.0 { return Err("the base-rim no-go zone must cover r >= 100 mm and z >= 50 mm above the table".into()) }
        if !(1.0..=100.0).contains(&self.speed_pct) { return Err("speed must be 1..100 %".into()) }
        if self.ee_body.trim().is_empty() { return Err("name the end-effector rigid body".into()) }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct Saved { config: ArmConfig, calibration: Option<Calibration> }

/// arm.json, field by field: a calibration of another shape (the old LED
/// model) is dropped, not allowed to take the config down with it.
fn load_saved() -> Saved {
    let v: serde_json::Value = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Saved {
        config: serde_json::from_value(v["config"].clone()).unwrap_or_default(),
        calibration: serde_json::from_value(v["calibration"].clone()).ok(),
    }
}

/// A dot the arm could follow: a confirmed track no rigid body claimed.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate { pub id: u64, pub position: [f64; 3], pub distance_mm: Option<f64> }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Alarm { pub code: u8, pub kind: &'static str, pub name: &'static str }

fn decode(codes: &[u8]) -> Vec<Alarm> { codes.iter().map(|&code| { let (kind, name) = arm::alarm_name(code); Alarm { code, kind, name } }).collect() }

#[derive(Debug, Clone, Serialize)]
pub struct ArmStatus {
    /// "sim" | "dobot COM5"; None = no arm.
    pub connected: Option<String>,
    /// The end effector is simulated (sim arm), not seen by the cameras.
    pub sim_ee: bool,
    /// The arm has finished a Home on this connection. The Dobot has no
    /// absolute encoders: until it homes, its reported joint angles (and so
    /// every limit check made from them) can be off, and a "reachable" move
    /// drives a joint into its hard stop (gear grinding). Motion is refused
    /// until then.
    pub homed: bool,
    /// "idle" | "moving" | "calibrating" | "following"
    pub mode: &'static str,
    pub pose: Option<ArmPose>,
    /// Active controller alarms, decoded.
    pub alarms: Vec<Alarm>,
    /// The reported pose is believed. False once IR disagrees with it for
    /// `trust.frames` ticks or the controller raises a lost-step alarm;
    /// motion (but Home) is refused and follow paused until a re-home.
    pub trusted: bool,
    /// Why it isn't.
    pub untrusted_why: Option<String>,
    /// Recent |IR - mapped reported| (mm, oldest first; NaN = body not seen).
    pub residual_history: Vec<f64>,
    pub error: Option<String>,
    /// The last move was out of reach and went to the nearest reachable point instead.
    pub clamped_from: Option<[f64; 3]>,
    /// Tool point by IR (end-effector body + calibrated offset), world mm.
    pub ee_ir: Option<[f64; 3]>,
    /// The end-effector body is in view this tick.
    pub ee_seen: bool,
    /// Reported tool point mapped to world (no drift correction), mm.
    pub ee_reported_world: Option<[f64; 3]>,
    /// |IR - mapped reported|, mm: live check of the calibration.
    pub ee_error_mm: Option<f64>,
    /// Table, shoulder, elbow, wrist, tool from the reported joints; world
    /// mm when calibrated, robot frame otherwise.
    pub skeleton: Option<Vec<[f64; 3]>>,
    /// Followable dots right now (world mm, distance to the tool).
    pub candidates: Vec<Candidate>,
    /// World frame (IR), mm.
    pub target: Option<[f64; 3]>,
    pub target_id: Option<u64>,
    /// Follow lost its dot and stopped the arm.
    pub target_lost: bool,
    pub drift_mm: [f64; 3],
    pub follow: Option<FollowStep>,
    /// Where the current move is headed, robot frame...
    pub goal: Option<[f64; 3]>,
    /// ...and in the frame `skeleton` is drawn in.
    pub goal_view: Option<[f64; 3]>,
    pub calibration: Option<Calibration>,
    /// (stop reached, total stops, stops captured)
    pub calibration_progress: Option<(usize, usize, usize)>,
    pub config: ArmConfig,
}

enum Cmd { Connect { driver: String, port: Option<String> }, Disconnect, Stop, Home, ClearAlarms, Move { xyz: [f64; 3], world: bool }, Calibrate, Follow(bool, Option<u64>), Touch(u64), Config(ArmConfig) }

/// Newest tracking group, written by the pose pipeline.
struct Frame { at: Instant, tracks: Vec<TrackedMarker>, bodies: Vec<BodyPose> }

pub struct ArmHub { tx: Mutex<Sender<Cmd>>, rx: Mutex<Option<Receiver<Cmd>>>, frame: Mutex<Option<Frame>>, status: Mutex<ArmStatus> }

fn path() -> std::path::PathBuf { crate::studio_dir().join("arm.json") }

impl ArmHub {
    pub fn new() -> Self {
        let saved = load_saved();
        let (tx, rx) = channel();
        Self {
            tx: Mutex::new(tx), rx: Mutex::new(Some(rx)), frame: Mutex::new(None),
            status: Mutex::new(ArmStatus {
                connected: None, sim_ee: false, homed: false, mode: "idle", pose: None, alarms: Vec::new(), trusted: true, untrusted_why: None,
                residual_history: Vec::new(), error: None, clamped_from: None,
                ee_ir: None, ee_seen: false, ee_reported_world: None, ee_error_mm: None, skeleton: None, candidates: Vec::new(),
                target: None, target_id: None, target_lost: false, drift_mm: [0.0; 3], follow: None, goal: None, goal_view: None,
                calibration: saved.calibration, calibration_progress: None, config: saved.config,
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

fn body_pose(b: &BodyPose) -> (Matrix3<f64>, V3) {
    let q = UnitQuaternion::from_quaternion(Quaternion::new(b.rotation[3], b.rotation[0], b.rotation[1], b.rotation[2]));
    (q.to_rotation_matrix().into_inner(), V3::from(b.position))
}

/// Robot-frame target -> where to send the arm: the target itself when it
/// may go there, else the nearest allowed point on the way to it (and
/// `true`). Err only when not even the current pose is allowed.
fn snap(ws: &Workspace, p: V3, from: V3, tool: V3) -> Result<(V3, bool), String> {
    if ws.allows(p, tool).is_ok() { return Ok((p, false)) }
    let why = ws.allows(p, tool).unwrap_err();
    let n = ws.nearest(p, from, tool).ok_or_else(|| format!("({:.0}, {:.0}, {:.0}): {why}; and the arm is outside its workspace, so Home first", p.x, p.y, p.z))?;
    // Already on the limit: nothing to do, and that's the user's answer.
    if (n - from).norm() < 0.5 { return Err(format!("({:.0}, {:.0}, {:.0}): {why}", p.x, p.y, p.z)) }
    Ok((n, true))
}

enum Mode {
    Idle,
    /// A jog/PTP/home in flight, until the controller's queue drains.
    Moving,
    /// `pick`: the dot the user chose (None = nearest the tool, then keep
    /// it). `had_target`: a dot was held last tick (loss = transition, stop once).
    Following { dir: V3, target_id: Option<u64>, pick: Option<u64>, had_target: bool },
    Calibrating { stops: Vec<[f64; 3]>, i: usize, sent: bool, reached: Option<Instant>, buf: Vec<(Matrix3<f64>, V3)>, samples: Vec<CalSample> },
}

struct Worker {
    state: AppState, arm: Option<Box<dyn Arm>>, sim: Option<SimEe>, mode: Mode, drift: Drift,
    last_xyz: Option<V3>, still_since: Instant, tick: u64,
    /// A Home is the move in flight (homed is set when it drains).
    homing: bool,
    /// Consecutive ticks IR disagreed with the reported pose.
    over: u32,
    last_lost_step_check: Instant,
    /// Sim only: add the demo target dot when no real tracks arrive.
    sim_dot: bool,
}

fn e(err: impl std::fmt::Display) -> String { err.to_string() }

impl Worker {
    fn new(state: AppState) -> Self {
        Self { state, arm: None, sim: None, mode: Mode::Idle, drift: Drift::default(), last_xyz: None, still_since: Instant::now(), tick: 0, sim_dot: true, homing: false, over: 0, last_lost_step_check: Instant::now() }
    }

    fn set<F: FnOnce(&mut ArmStatus)>(&self, f: F) { f(&mut self.state.arm.status.lock()) }
    fn fail(&mut self, e: impl std::fmt::Display) {
        if let Some(a) = self.arm.as_mut() { let _ = a.stop(); }
        self.mode = Mode::Idle;
        let msg = e.to_string();
        tracing::warn!(error = %msg, "arm");
        self.set(|s| { s.error = Some(msg); s.mode = "idle"; s.calibration_progress = None; s.goal = None; });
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
                Cmd::Stop => { self.mode = Mode::Idle; self.homing = false; if let Some(a) = self.arm.as_mut() { a.stop().map_err(e)?; a.clear_alarms().map_err(e)?; } }
                // Clears the controller's alarms only: a lost trust needs a re-home.
                Cmd::ClearAlarms => { if let Some(a) = self.arm.as_mut() { a.clear_alarms().map_err(e)?; self.set(|s| s.alarms.clear()) } }
                Cmd::Connect { driver, port } => {
                    self.mode = Mode::Idle;
                    self.arm = None;
                    self.sim = None;
                    let (speed, lost_deg) = { let s = self.state.arm.status.lock(); (s.config.speed_pct, s.config.trust.lost_step_deg) };
                    let (arm, name): (Box<dyn Arm>, String) = match (driver.as_str(), port) {
                        ("sim", _) => (Box::new(arm::SimArm::new()), "sim".into()),
                        ("dobot", Some(p)) => (Box::new(arm::Dobot::open(&p, speed, lost_deg).map_err(e)?), format!("dobot {p}")),
                        ("dobot", None) => return Err("dobot needs a serial port".into()),
                        (d, _) => return Err(format!("unknown arm driver {d:?}")),
                    };
                    // The sim arm brings its own end-effector body: 0.3 mm noise, 5% dropouts.
                    if driver == "sim" { self.sim = Some(SimEe::new(1, 0.3, 0.05)) }
                    self.arm = Some(arm);
                    let sim = self.sim.is_some();
                    self.homing = false;
                    self.over = 0;
                    self.set(|s| { s.connected = Some(name); s.sim_ee = sim; s.homed = driver == "sim"; s.trusted = true; s.untrusted_why = None; s.residual_history.clear(); s.alarms.clear(); });
                }
                Cmd::Disconnect => {
                    if let Some(mut a) = self.arm.take() { let _ = a.stop(); }
                    self.sim = None;
                    self.mode = Mode::Idle;
                    self.set(|s| { s.connected = None; s.homed = false; s.pose = None; s.sim_ee = false; s.ee_ir = None; s.ee_seen = false; s.skeleton = None; s.candidates.clear(); });
                }
                Cmd::Config(c) => {
                    // A calibration belongs to the body it was solved for.
                    self.set(|s| { if s.calibration.as_ref().is_some_and(|k| k.body != c.ee_body && k.body != SIM_EE) { s.calibration = None } s.config = c; });
                    self.save();
                }
                cmd => {
                    let arm = self.arm.as_mut().ok_or("no arm connected")?;
                    let (cfg, cal, homed, trusted) = { let s = self.state.arm.status.lock(); (s.config.clone(), s.calibration.clone(), s.homed, s.trusted) };
                    if !homed && !matches!(cmd, Cmd::Home | Cmd::Follow(false, _)) {
                        return Err("home the arm first: until it homes, its joint angles are unknown and limits can't be enforced".into());
                    }
                    if !trusted && !matches!(cmd, Cmd::Home | Cmd::Follow(false, _)) {
                        return Err("the arm's position is no longer trusted: re-home it first".into());
                    }
                    match cmd {
                        // Home first clears a latched alarm: the controller ignores queued moves while one is set.
                        Cmd::Home => {
                            arm.clear_alarms().map_err(e)?;
                            // 0x00 "reset" is set by every controller boot and is harmless.
                            // A latched limit (the arm powers on folded past the parallelogram
                            // limit) blocks Home; jog off it in short slow steps (~3 deg each, <= ~36).
                            for _ in 0..12 {
                                let codes: Vec<u8> = arm.alarms().map_err(e)?.into_iter().filter(|c| *c != 0).collect();
                                let Some(jog) = codes.first().and_then(|&c| arm::jog_off(c)) else { break };
                                tracing::info!(alarm = codes[0], "arm: jogging off a latched limit before Home");
                                arm.jog_joint(jog, 400).map_err(e)?;
                                arm.clear_alarms().map_err(e)?;
                            }
                            // Still latched (lost steps, a refused plan): the controller won't
                            // home and won't clear it. Recover = centre J1, reset, then home.
                            let left: Vec<u8> = arm.alarms().map_err(e)?.into_iter().filter(|c| *c != 0).collect();
                            if !left.is_empty() {
                                tracing::warn!(alarms = ?left, "arm: latched alarm survives clear; centring J1 and resetting the controller");
                                arm.recover().map_err(e)?;
                                let still: Vec<&str> = arm.alarms().map_err(e)?.into_iter().filter(|c| *c != 0).map(|c| arm::alarm_name(c).1).collect();
                                if !still.is_empty() { return Err(format!("the controller still reports {} after a reset; power-cycle the arm, then Home", still.join(", "))) }
                            }
                            arm.home().map_err(e)?; self.mode = Mode::Moving; self.homing = true; self.set(|s| { s.goal = None; s.alarms.clear() }) }
                        Cmd::Move { xyz, world } => {
                            let pose = arm.pose().map_err(e)?;
                            let p = if world {
                                let c = cal.as_ref().ok_or("calibrate first: a world-frame move needs the arm <-> IR calibration")?;
                                c.to_robot(V3::from(xyz) - self.drift.0)
                            } else { V3::from(xyz) };
                            let asked = p;
                            let (p, clamped) = snap(&cfg.workspace, p, V3::from(pose.xyz), arm::tool_offset(&pose))?;
                            arm.clear_alarms().map_err(e)?;
                            arm.move_to(p.into()).map_err(e)?;
                            self.mode = Mode::Moving;
                            self.set(|s| { s.goal = Some(p.into()); s.clamped_from = clamped.then(|| asked.into()); });
                        }
                        Cmd::Follow(false, _) => { self.mode = Mode::Idle; arm.stop().map_err(e)? }
                        Cmd::Follow(true, pick) => {
                            if cal.is_none() { return Err("calibrate the arm before following".into()) }
                            self.mode = Mode::Following { dir: V3::x(), target_id: pick, pick, had_target: false };
                        }
                        Cmd::Touch(id) => {
                            let mut c = cal.ok_or("calibrate first, then touch the tip to a dot")?;
                            let pose = arm.pose().map_err(e)?;
                            let frame = self.state.arm.frame.lock().as_ref().filter(|f| f.at.elapsed() < STALE).map(|f| (f.tracks.clone(), f.bodies.clone()));
                            let (tracks, bodies) = frame.unwrap_or_default();
                            let dot = match self.sim.as_ref() {
                                // Sim: the dot is where the true tip is.
                                Some(sim) if id == 900 => sim.truth.to_world(V3::from(pose.xyz)),
                                _ => V3::from(tracks.iter().find(|t| t.id == id).ok_or(format!("dot #{id} is not tracked right now"))?.position),
                            };
                            let body_r = match self.sim.as_mut() {
                                Some(sim) => (0..20).find_map(|_| sim.body(&pose)).map(|b| b.0),
                                None => bodies.iter().find(|b| b.name == cfg.ee_body).map(|b| body_pose(b).0),
                            }.ok_or("the end-effector body is not in view")?;
                            let shift = c.set_tip(dot, V3::from(pose.xyz), &body_r).map_err(e)?;
                            tracing::info!(shift_mm = shift, "arm tip touch-off");
                            self.drift = Drift::default();
                            self.set(|s| s.calibration = Some(c));
                            self.save();
                        }
                        Cmd::Calibrate => {
                            let pose = arm.pose().map_err(e)?;
                            let stops = arm::calibration_grid(&cfg.workspace, arm::tool_offset(&pose));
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
        if matches!(self.mode, Mode::Idle) { self.set(|s| { s.mode = "idle"; s.follow = None; s.calibration_progress = None; s.target_lost = false; s.goal = None; }) }
    }

    fn step(&mut self) -> Result<(), String> {
        let homed = self.state.arm.status.lock().homed;
        let Some(arm) = self.arm.as_mut() else { return Ok(()) };
        let pose = arm.pose().map_err(e)?;
        // Lost-step check: when a move finishes and every 2 s while idle,
        // once homed (before a Home every joint reads as lost).
        let mut check = false;
        if matches!(self.mode, Mode::Moving) && arm.idle().map_err(e)? {
            self.mode = Mode::Idle;
            check = true;
            if std::mem::take(&mut self.homing) {
                // A finished Home is the re-home: the pose is believed again.
                self.over = 0;
                let mut s = self.state.arm.status.lock();
                s.homed = true; s.trusted = true; s.untrusted_why = None; s.alarms.clear();
            }
        }
        let homed = homed || self.state.arm.status.lock().homed;
        if homed && (check || (matches!(self.mode, Mode::Idle) && self.last_lost_step_check.elapsed() >= LOST_STEP_EVERY)) {
            arm.check_lost_steps().map_err(e)?;
            self.last_lost_step_check = Instant::now();
        }
        let alarms = if self.tick % 10 == 0 || check { Some(arm.alarms().map_err(e)?) } else { None };
        self.step_with(pose, alarms)
    }

    /// The arm's pose stops being believed: stop it and pause follow
    /// (streaming setpoints from a wrong pose drives the arm somewhere else).
    fn distrust(&mut self, why: String) -> Result<(), String> {
        if !self.state.arm.status.lock().trusted { return Ok(()) }
        tracing::warn!(why = %why, "arm position no longer trusted");
        if let Some(a) = self.arm.as_mut() { a.stop().map_err(e)? }
        if !matches!(self.mode, Mode::Idle) { self.mode = Mode::Idle }
        self.homing = false;
        self.set(|s| { s.trusted = false; s.untrusted_why = Some(why); s.goal = None; s.follow = None; });
        Ok(())
    }

    fn step_with(&mut self, pose: ArmPose, alarms: Option<Vec<u8>>) -> Result<(), String> {
        // The controller refused the queued move (a planner/limit alarm): its
        // queue stalls on it, so "moving" would never end and every control
        // stays locked. Stop and say why.
        if let (Mode::Moving | Mode::Following { .. }, Some(codes)) = (&self.mode, &alarms) {
            if let Some(c) = codes.iter().find(|c| matches!(**c, 0x10..=0x22 | 0x40..=0x49)) {
                self.homing = false;
                // Name the refused target: the controller's limit model differs from ours somewhere, and this is the data to find where.
                let goal = self.state.arm.status.lock().goal.map_or("Home".into(), |g| format!("({:.0}, {:.0}, {:.0})", g[0], g[1], g[2]));
                tracing::warn!(%goal, joints = ?pose.joints, alarm = c, "arm: controller refused a move");
                return Err(format!("the controller refused the move to {goal}: {}. Press Home to recover", arm::alarm_name(*c).1));
            }
        }
        if let Some(codes) = &alarms {
            let lost: Vec<&str> = codes.iter().map(|c| arm::alarm_name(*c)).filter(|a| a.0 == "lost_step").map(|a| a.1).collect();
            // Joints + goal in the message: the next trip shows what motion caused it.
            if !lost.is_empty() && self.state.arm.status.lock().homed {
                let goal = self.state.arm.status.lock().goal.map_or("none".into(), |g| format!("({:.0}, {:.0}, {:.0})", g[0], g[1], g[2]));
                let j = pose.joints;
                self.distrust(format!("controller: {} at J {:.0}/{:.0}/{:.0}, mode {}, goal {goal}", lost.join(", "), j[0], j[1], j[2], match self.mode { Mode::Idle => "idle", Mode::Moving => "moving", Mode::Following { .. } => "following", _ => "other" }))?
            }
        }
        let xyz = V3::from(pose.xyz);
        if self.last_xyz.is_none_or(|l| (l - xyz).norm() > 0.5) { self.still_since = Instant::now() }
        self.last_xyz = Some(xyz);
        let still = self.still_since.elapsed() >= STILL;

        let (mut tracks, bodies) = self.state.arm.frame.lock().as_ref()
            .filter(|f| f.at.elapsed() < STALE)
            .map(|f| (f.tracks.clone(), f.bodies.clone()))
            .unwrap_or_default();
        let (cfg, cal) = { let s = self.state.arm.status.lock(); (s.config.clone(), s.calibration.clone()) };
        // End effector: the configured body, or the sim's own.
        let ee_body: Option<(Matrix3<f64>, V3)> = match self.sim.as_mut() {
            Some(sim) => {
                // Demo target for the sim arm with no cameras: a slow circling dot
                // (track 900) that hides 3 s of every 20 s, so follow's stop-on-loss
                // shows up live too.
                if self.sim_dot && tracks.is_empty() && self.tick % 400 < 340 {
                    let a = self.tick as f64 * 0.01;
                    let dot = sim.truth.to_world(V3::new(150.0 + 50.0 * a.cos(), 90.0 * a.sin(), 30.0 + 20.0 * (0.7 * a).sin()));
                    tracks.push(TrackedMarker { id: 900, position: dot.into(), hits: 100, velocity: [0.0; 3], state: "confirmed", quality: 1.0, age_s: 1.0 });
                }
                sim.body(&pose)
            }
            None => bodies.iter().find(|b| b.name == cfg.ee_body).map(body_pose),
        };
        let ee_ir = cal.as_ref().zip(ee_body.as_ref()).map(|(c, (r, t))| c.tool(r, t));
        if let (Some(c), Some(p), true) = (&cal, ee_ir, still) { self.drift.update(p, xyz, c, cfg.follow.drift_gain) }
        let tool_world = cal.as_ref().map(|c| c.to_world(xyz) + self.drift.0);

        // Followable dots: confirmed tracks that no rigid body claimed.
        let claimed: Vec<u64> = bodies.iter().flat_map(|b| b.marker_track_ids.iter().flatten().copied()).collect();
        let free: Vec<&TrackedMarker> = tracks.iter().filter(|t| t.state == "confirmed" && !claimed.contains(&t.id)).collect();
        let candidates: Vec<Candidate> = free.iter().map(|t| Candidate { id: t.id, position: t.position, distance_mm: tool_world.map(|w| (V3::from(t.position) - w).norm()) }).collect();

        let arm = self.arm.as_mut().expect("step checked the arm");
        let mut follow = None;
        let mut target = None;
        let mut lost = false;
        let mut mode_name = "idle";
        let mut progress = None;
        let mut done_cal = None;
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Moving => mode_name = "moving",
            Mode::Following { dir, target_id, pick, had_target } => {
                mode_name = "following";
                let (c, w) = cal.as_ref().zip(tool_world).ok_or("following without a calibration")?;
                // A chosen dot is followed only while it lives (never swapped
                // for another); otherwise keep the same dot, else the nearest.
                let found = match pick {
                    Some(id) => free.iter().find(|t| t.id == *id),
                    None => free.iter().find(|t| Some(t.id) == *target_id)
                        .or_else(|| free.iter().min_by(|a, b| (V3::from(a.position) - w).norm().total_cmp(&(V3::from(b.position) - w).norm()))),
                };
                if let Some(t) = found {
                    *target_id = Some(t.id);
                    *had_target = true;
                    target = Some((t.id, t.position));
                    let s = arm::follow_step(t.position.into(), xyz, &self.drift, c, dir, &cfg.follow, &cfg.workspace, arm::tool_offset(&pose));
                    if let Some(cmd) = s.command_robot {
                        arm.stream_to(cmd).map_err(e)?;
                    }
                    follow = Some(s);
                } else {
                    // Target lost: flush the queued setpoints so the arm stops now,
                    // not after finishing the motion it was streaming.
                    if *had_target { arm.stop().map_err(e)?; *had_target = false; }
                    lost = true;
                }
            }
            Mode::Calibrating { stops, i, sent, reached, buf, samples } => {
                mode_name = "calibrating";
                if *i < stops.len() {
                    if !*sent { arm.move_to(stops[*i]).map_err(e)?; *sent = true; }
                    else if reached.is_none() && arm.idle().map_err(e)? { *reached = Some(Instant::now()); buf.clear(); }
                    else if let Some(at) = *reached {
                        let age = at.elapsed();
                        if age >= SETTLE { if let Some(b) = ee_body { buf.push(b) } }
                        if age >= SETTLE + COLLECT {
                            // ponytail: a stop where the body was hidden is skipped, not retried.
                            if buf.len() >= 3 { if let Some((r, t)) = arm::mean_pose(buf) { samples.push(CalSample { robot: xyz, body_r: r, body_t: t }) } }
                            *i += 1; *sent = false; *reached = None;
                        }
                    }
                    progress = Some((*i, stops.len(), samples.len()));
                } else {
                    let name = if self.sim.is_some() { SIM_EE } else { cfg.ee_body.as_str() };
                    done_cal = Some(arm::fit_calibration(samples, name));
                }
            }
        }
        let cal = match done_cal {
            Some(fit) => {
                self.mode = Mode::Idle;
                mode_name = "idle";
                let c = fit.map_err(e)?;
                self.drift = Drift::default();
                self.set(|s| s.calibration = Some(c.clone()));
                self.save();
                Some(c)
            }
            None => cal,
        };

        let reported_world = cal.as_ref().map(|c| c.to_world(xyz));
        let ee_ir = cal.as_ref().zip(ee_body.as_ref()).map(|(c, (r, t))| c.tool(r, t));
        // IR cross-check: the cameras see the tool somewhere the controller
        // doesn't think it is, for `frames` ticks in a row. Not while
        // calibrating (no calibration to compare through yet) and only once
        // the IR has caught up with a moving arm (its fix lags by the
        // camera + Wi-Fi delay, which reads as error mid-move).
        let residual = ee_ir.zip(reported_world).map(|(a, b)| (a - b).norm());
        let judging = still && !matches!(self.mode, Mode::Calibrating { .. }) && self.state.arm.status.lock().homed;
        match residual {
            Some(r) if judging && r > cfg.trust.residual_mm => self.over += 1,
            Some(_) if judging => self.over = 0,
            _ => {}
        }
        if self.over >= cfg.trust.frames {
            self.distrust(format!("IR sees the tool {:.1} mm from where the arm reports it", residual.unwrap_or(0.0)))?;
            mode_name = "idle";
            follow = None;
        }
        let skeleton: Vec<[f64; 3]> = arm::skeleton(&pose).into_iter().map(|p| cal.as_ref().map_or(p, |c| c.to_world(V3::from(p)).into())).collect();
        if self.state.recorder.is_active() {
            let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
            let st = self.state.arm.status.lock();
            let (trusted, alarm_codes) = (st.trusted, alarms.clone().unwrap_or_else(|| st.alarms.iter().map(|a| a.code).collect()));
            drop(st);
            self.state.recorder.record_arm(crate::frame_recorder::RecordedArm {
                residual_mm: residual, trusted, alarms: alarm_codes,
                unix_us, joints_deg: [pose.joints[0], pose.joints[1], pose.joints[2]], robot_xyz: pose.xyz,
                command_robot: follow.as_ref().and_then(|f| f.command_robot),
                reported_world: reported_world.map(Into::into), ir_tool: ee_ir.map(Into::into),
                target: target.map(|t| t.1), skeleton: cal.is_some().then(|| skeleton.clone()),
            });
        }
        let drift = self.drift.0;
        self.set(|s| {
            s.pose = Some(pose); if let Some(a) = &alarms { s.alarms = decode(a) } s.mode = mode_name; s.follow = follow;
            s.residual_history.push(residual.unwrap_or(f64::NAN));
            let n = s.residual_history.len();
            if n > RESIDUAL_HISTORY { s.residual_history.drain(..n - RESIDUAL_HISTORY); }
            s.target = target.map(|t| t.1); s.target_id = target.map(|t| t.0); s.target_lost = lost;
            s.ee_seen = ee_body.is_some(); s.ee_ir = ee_ir.map(Into::into); s.ee_reported_world = reported_world.map(Into::into);
            s.ee_error_mm = residual;
            s.drift_mm = drift.into(); s.calibration_progress = progress; s.skeleton = Some(skeleton); s.candidates = candidates;
            if mode_name != "moving" { s.goal = None }
            s.goal_view = s.goal.map(|g| cal.as_ref().map_or(g, |c| c.to_world(V3::from(g)).into()));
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
pub async fn clear_alarms(State(state): State<AppState>) -> &'static str { state.arm.send(Cmd::ClearAlarms); "ok" }

#[derive(Deserialize)]
pub struct MoveRequest { xyz: [f64; 3], #[serde(default)] frame: Option<String> }

pub async fn move_to(State(state): State<AppState>, Json(r): Json<MoveRequest>) -> ApiResult<&'static str> {
    if r.xyz.iter().any(|v| !v.is_finite()) { return Err(ApiError("xyz must be finite millimetres".into())) }
    let world = match r.frame.as_deref() { None | Some("robot") => false, Some("world") => true, Some(f) => return Err(ApiError(format!("frame must be \"robot\" or \"world\", got {f:?}"))) };
    state.arm.send(Cmd::Move { xyz: r.xyz, world });
    Ok("ok")
}

#[derive(Deserialize)]
pub struct FollowRequest { enabled: bool, #[serde(default)] target_id: Option<u64> }

pub async fn follow(State(state): State<AppState>, Json(r): Json<FollowRequest>) -> &'static str { state.arm.send(Cmd::Follow(r.enabled, r.target_id)); "ok" }

#[derive(Deserialize)]
pub struct TouchRequest { target_id: u64 }

pub async fn touch(State(state): State<AppState>, Json(r): Json<TouchRequest>) -> &'static str { state.arm.send(Cmd::Touch(r.target_id)); "ok" }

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

    fn sim_worker() -> (AppState, Worker) {
        let state = crate::response_tests::test_state_for_arm();
        // studio_dir() is per process: an arm.json from an earlier run may have loaded.
        state.arm.status.lock().calibration = None;
        // Straight into the status, not Cmd::Config: that would save arm.json.
        state.arm.status.lock().config.speed_pct = 100.0;
        let mut w = Worker::new(state.clone());
        w.handle(Cmd::Connect { driver: "sim".into(), port: None });
        (state, w)
    }

    /// A Dobot reports joint angles relative to wherever it powered on until
    /// it homes; a move checked against those angles ground a joint into its
    /// hard stop on the real arm. Motion must wait for a completed Home.
    #[test]
    fn real_arm_refuses_motion_until_homed() {
        let (state, mut w) = sim_worker();
        state.arm.status.lock().homed = false; // as a Dobot connection starts
        w.handle(Cmd::Move { xyz: [230.0, 60.0, 40.0], world: false });
        assert!(state.arm.status.lock().error.as_deref().is_some_and(|m| m.contains("home the arm first")));
        assert_eq!(w.state.arm.status.lock().goal, None);
        w.handle(Cmd::Home);
        settle(&mut w);
        assert!(state.arm.status.lock().homed, "a finished Home unlocks motion");
        w.handle(Cmd::Move { xyz: [230.0, 60.0, 40.0], world: false });
        assert_eq!(state.arm.status.lock().error, None);
    }

    /// Powers on folded past the parallelogram limit (0x49 latched, clear does
    /// nothing): Home must jog J3- off it, then home. Seen on every cold boot.
    #[test]
    fn home_jogs_off_a_latched_parallelogram_limit() {
        type R<T> = arm::ArmResult<T>;
        struct Latched { inner: arm::SimArm, latched: bool, jogs: Vec<u8> }
        impl Arm for Latched {
            fn pose(&mut self) -> R<arm::ArmPose> { self.inner.pose() }
            fn move_to(&mut self, p: [f64; 3]) -> R<()> { assert!(!self.latched, "queued move while latched"); self.inner.move_to(p) }
            fn stream_to(&mut self, p: [f64; 3]) -> R<bool> { self.inner.stream_to(p) }
            fn idle(&mut self) -> R<bool> { self.inner.idle() }
            fn home(&mut self) -> R<()> { assert!(!self.latched, "the controller ignores Home while latched"); self.inner.home() }
            fn stop(&mut self) -> R<()> { self.inner.stop() }
            fn alarms(&mut self) -> R<Vec<u8>> { Ok(if self.latched { vec![0x00, 0x49] } else { vec![0x00] }) }
            fn jog_joint(&mut self, cmd: u8, _ms: u64) -> R<()> { self.jogs.push(cmd); if self.jogs.len() >= 2 && cmd == 6 { self.latched = false } Ok(()) }
        }
        let (state, mut w) = sim_worker();
        w.arm = Some(Box::new(Latched { inner: arm::SimArm::new(), latched: true, jogs: Vec::new() }));
        state.arm.status.lock().homed = false;
        w.handle(Cmd::Home);
        assert_eq!(state.arm.status.lock().error, None);
        settle(&mut w);
        assert!(state.arm.status.lock().homed);
    }

    /// Lost steps latch an alarm that only homing clears, and the controller
    /// won't home while it is set: Home must recover (centre + reset) first.
    #[test]
    fn home_recovers_an_alarm_the_controller_wont_clear() {
        type R<T> = arm::ArmResult<T>;
        struct Stuck { inner: arm::SimArm, latched: bool, recovered: bool }
        impl Arm for Stuck {
            fn pose(&mut self) -> R<arm::ArmPose> { self.inner.pose() }
            fn move_to(&mut self, p: [f64; 3]) -> R<()> { self.inner.move_to(p) }
            fn stream_to(&mut self, p: [f64; 3]) -> R<bool> { self.inner.stream_to(p) }
            fn idle(&mut self) -> R<bool> { self.inner.idle() }
            fn home(&mut self) -> R<()> { assert!(!self.latched, "the controller ignores Home while latched"); self.inner.home() }
            fn stop(&mut self) -> R<()> { self.inner.stop() }
            fn alarms(&mut self) -> R<Vec<u8>> { Ok(if self.latched { vec![0x51] } else { vec![] }) }
            fn recover(&mut self) -> R<()> { self.latched = false; self.recovered = true; Ok(()) }
        }
        let (state, mut w) = sim_worker();
        w.arm = Some(Box::new(Stuck { inner: arm::SimArm::new(), latched: true, recovered: false }));
        state.arm.status.lock().homed = false;
        w.handle(Cmd::Home);
        assert_eq!(state.arm.status.lock().error, None);
        settle(&mut w);
        assert!(state.arm.status.lock().homed);
    }

    /// Someone pushes the arm: the steppers don't notice (GetPose unchanged),
    /// the cameras do. Past the residual threshold for N ticks the pose is
    /// no longer trusted: follow pauses, moves are refused, a re-home restores it.
    #[test]
    fn bumped_arm_loses_trust_and_follow_pauses_until_rehomed() {
        let (state, mut w) = sim_worker();
        w.sim_dot = false;
        let truth = w.sim.as_ref().unwrap().truth.clone();
        state.arm.status.lock().calibration = Some(truth.clone()); // perfect calibration: residual = noise
        let dot = truth.to_world(V3::new(200.0, 40.0, 30.0));
        let tick = |w: &mut Worker| { state.arm.observe(&[marker(5, dot)], &[]); w.step().unwrap(); std::thread::sleep(Duration::from_millis(20)); };
        w.handle(Cmd::Follow(true, Some(5)));
        for _ in 0..150 { tick(&mut w) }
        let st = state.arm.status.lock().clone();
        assert!(st.trusted && st.mode == "following" && st.follow.is_some(), "{:?}", (st.trusted, st.mode, &st.untrusted_why));
        // Hold still long enough for the IR check to judge, then shove the tool 12 mm.
        w.handle(Cmd::Follow(false, None));
        for _ in 0..20 { tick(&mut w) }
        w.handle(Cmd::Follow(true, Some(5)));
        w.sim.as_mut().unwrap().bump(V3::new(0.0, 12.0, 0.0));
        let mut ticks = 0;
        while state.arm.status.lock().trusted { tick(&mut w); ticks += 1; assert!(ticks < 100, "never tripped") }
        let st = state.arm.status.lock().clone();
        assert!(st.untrusted_why.as_deref().unwrap_or("").contains("IR sees the tool"), "{:?}", st.untrusted_why);
        assert!(st.mode == "idle" && st.follow.is_none(), "follow must pause: {}", st.mode);
        // NaN = body dropped that tick (the sim drops 5%).
        assert!(st.residual_history.iter().rev().take(5).all(|r| r.is_nan() || *r > 10.0), "{:?}", &st.residual_history[st.residual_history.len() - 5..]);
        // Follow and moves refused while untrusted; Home is allowed and restores trust.
        w.handle(Cmd::Follow(true, Some(5)));
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("re-home"));
        w.handle(Cmd::Move { xyz: [230.0, 60.0, 40.0], world: false });
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("re-home"));
        // The re-home (sim: the arm is put back where it believes it is).
        w.sim.as_mut().unwrap().bump(V3::new(0.0, -12.0, 0.0));
        w.handle(Cmd::Home);
        settle(&mut w);
        assert!(state.arm.status.lock().trusted && state.arm.status.lock().untrusted_why.is_none());
        // 4 mm of noise-level disagreement does not trip it.
        w.sim.as_mut().unwrap().bump(V3::new(0.0, 0.0, 3.0));
        for _ in 0..40 { tick(&mut w) }
        assert!(state.arm.status.lock().trusted, "3 mm tripped the 5 mm threshold");
    }

    fn settle(w: &mut Worker) {
        let started = Instant::now();
        while !w.arm.as_mut().unwrap().idle().unwrap() { assert!(started.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(10)) }
        w.step().unwrap();
    }

    /// The real worker + sim arm + its simulated end-effector body (noise,
    /// dropouts): calibrate -> IR tool point matches the reported one ->
    /// follow the CHOSEN dot at the set distance -> stop when it is lost,
    /// even with another dot still in view.
    #[test]
    fn sim_arm_calibrates_and_follows_a_chosen_dot() {
        let (state, mut w) = sim_worker();
        w.sim_dot = false; // this test drives the targets itself, including the loss
        let tick = |w: &mut Worker, dots: &[(u64, V3)]| {
            state.arm.observe(&dots.iter().map(|(i, d)| marker(*i, *d)).collect::<Vec<_>>(), &[]);
            w.step().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        };
        w.handle(Cmd::Follow(true, None));
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("calibrate"), "follow must refuse before calibration");

        w.handle(Cmd::Calibrate);
        let started = Instant::now();
        while state.arm.status.lock().calibration.is_none() {
            assert!(started.elapsed() < Duration::from_secs(60), "calibration never finished: {:?}", state.arm.status.lock().calibration_progress);
            assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
            tick(&mut w, &[]);
        }
        let cal = state.arm.status.lock().calibration.clone().unwrap();
        // A stop that saw the body < 3 times is skipped by design; a loaded
        // debug build can slow ticks enough to lose one.
        assert!(cal.rms_mm < 0.6 && cal.points >= 8, "calibration rms {} over {} stops", cal.rms_mm, cal.points);
        assert!(path().is_file(), "calibration not persisted");
        let truth = w.sim.as_ref().unwrap().truth.clone();
        // Live check: IR tool point vs the mapped reported one (5% of ticks drop the body).
        let mut errs = Vec::new();
        for _ in 0..20 { tick(&mut w, &[]); errs.extend(state.arm.status.lock().ee_error_mm) }
        assert!(errs.len() >= 15 && errs.iter().all(|e| *e < 2.0), "IR vs reported tool {errs:?}");
        let st = state.arm.status.lock().clone();
        assert!(!st.calibration.as_ref().unwrap().tip_set);
        // Touch-off: the tip rests on a dot (the sim's #900 is the true tip).
        w.handle(Cmd::Touch(900));
        assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
        assert!(state.arm.status.lock().calibration.as_ref().unwrap().tip_set);

        // Two dots: the user picks #7 although #99 sits right next to the tool.
        let wander = |s: f64| truth.to_world(V3::new(140.0 + 40.0 * s.sin(), 30.0 * s.cos(), 40.0));
        let near = truth.to_world(V3::from(st.pose.unwrap().xyz) + V3::new(0.0, 0.0, 30.0));
        w.handle(Cmd::Follow(true, Some(7)));
        state.recorder.start(&std::env::temp_dir(), "tracking").expect("start recording");
        let before = state.recorder.recorded();
        for i in 0..400 { tick(&mut w, &[(99, near), (7, wander(f64::from(i) * 0.02))]) }
        let recorded = state.recorder.recorded() - before;
        let rrd = state.recorder.stop().expect("stop recording");
        assert!(recorded >= 300, "arm ticks recorded: {recorded}");
        assert!(std::fs::metadata(&rrd).map_or(0, |m| m.len()) > 10_000, "rrd too small");
        let _ = std::fs::remove_file(rrd);
        let st = state.arm.status.lock().clone();
        assert_eq!((st.mode, st.target_id, st.candidates.len()), ("following", Some(7), 2));
        // Distance measured the way the user would: the TRUE tool to the dot.
        let held = (truth.to_world(V3::from(st.pose.unwrap().xyz)) - V3::from(st.target.unwrap())).norm();
        assert!((held - st.config.follow.distance_mm).abs() < 10.0, "holding {held:.1} mm");

        // The chosen dot vanishes mid-move while #99 stays: stop, don't switch.
        tick(&mut w, &[(99, near), (7, truth.to_world(V3::new(150.0, 0.0, -10.0)))]);
        tick(&mut w, &[(99, near)]);
        let at_loss = V3::from(state.arm.status.lock().pose.unwrap().xyz);
        for _ in 0..10 { tick(&mut w, &[(99, near)]) }
        let st = state.arm.status.lock().clone();
        assert!(st.target_lost && st.follow.is_none() && st.mode == "following" && st.target_id.is_none(), "{:?}", (st.target_lost, st.mode, st.target_id));
        let moved = (V3::from(st.pose.unwrap().xyz) - at_loss).norm();
        assert!(moved < 1.0, "arm kept moving {moved:.1} mm after the target was lost");
        w.handle(Cmd::Stop);
        assert_eq!(state.arm.status.lock().mode, "idle");
    }

    /// Moves: reachable ones run (robot or world frame); unreachable ones are
    /// refused with the reason and the arm stays put.
    #[test]
    fn moves_go_where_reachable_and_refuse_the_rest() {
        let (state, mut w) = sim_worker();
        w.handle(Cmd::Move { xyz: [230.0, 60.0, 40.0], world: false });
        assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
        w.step().unwrap();
        assert_eq!(state.arm.status.lock().mode, "moving");
        assert_eq!(state.arm.status.lock().goal, Some([230.0, 60.0, 40.0]));
        settle(&mut w);
        let p = V3::from(state.arm.status.lock().pose.unwrap().xyz);
        assert!((p - V3::new(230.0, 60.0, 40.0)).norm() < 0.5, "ended at {p}");
        assert_eq!(state.arm.status.lock().mode, "idle");

        // Out of reach: goes to the nearest reachable point toward it, says so.
        let tool = V3::from(arm::SIM_TOOL);
        for xyz in [[400.0, 0.0, 0.0], [175.0, 0.0, 105.0], [100.0, 0.0, -120.0]] {
            w.handle(Cmd::Move { xyz, world: false });
            let st = state.arm.status.lock().clone();
            assert!(st.error.is_none() && st.clamped_from == Some(xyz), "{xyz:?}: {:?} {:?}", st.error, st.clamped_from);
            let goal = V3::from(st.goal.unwrap());
            assert!(st.config.workspace.allows(goal, tool).is_ok() && st.config.workspace.allows(V3::from(xyz), tool).is_err());
            settle(&mut w);
            let at = V3::from(state.arm.status.lock().pose.unwrap().xyz);
            assert!((at - goal).norm() < 0.5, "{xyz:?}: ended at {at}, goal {goal}");
            // Back to the start for the next one.
            w.handle(Cmd::Move { xyz: p.into(), world: false });
            settle(&mut w);
        }
        // Already on the limit and pushing past it: refused, the arm stays.
        w.handle(Cmd::Move { xyz: [400.0, 0.0, 0.0], world: false });
        settle(&mut w);
        let edge = V3::from(state.arm.status.lock().pose.unwrap().xyz);
        w.handle(Cmd::Move { xyz: [450.0, 0.0, 0.0], world: false });
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("beyond the arm's length"), "{:?}", state.arm.status.lock().error);
        settle(&mut w);
        assert!((V3::from(state.arm.status.lock().pose.unwrap().xyz) - edge).norm() < 0.5);
        w.handle(Cmd::Move { xyz: p.into(), world: false });
        settle(&mut w);
        w.handle(Cmd::Move { xyz: [0.0; 3], world: true });
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("calibrate"));

        // World frame through a calibration lands on the same robot point.
        let c = Calibration { r: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], t: [500.0, 20.0, 100.0], tool_offset_mm: [0.0; 3], rms_mm: 0.0, max_mm: 0.0, points: 12, body: SIM_EE.into(), tip_set: true };
        let goal = V3::new(200.0, -50.0, 60.0);
        state.arm.status.lock().calibration = Some(c.clone());
        w.handle(Cmd::Move { xyz: c.to_world(goal).into(), world: true });
        assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
        settle(&mut w);
        assert!((V3::from(state.arm.status.lock().pose.unwrap().xyz) - goal).norm() < 0.5);
    }

    #[test]
    fn config_rejects_unsafe_values() {
        assert!(ArmConfig::default().validate().is_ok());
        let mut c = ArmConfig::default();
        c.follow.gain = 3.0;
        assert!(c.validate().is_err());
        let mut c = ArmConfig::default();
        c.workspace.joint_limits[2][1] = 95.0;
        assert!(c.validate().is_err(), "past the manual's J3 limit");
        let mut c = ArmConfig::default();
        c.workspace.joint_limits[0] = [-60.0, 70.0];
        assert!(c.validate().is_ok(), "tightening is fine");
        let mut c = ArmConfig::default();
        c.workspace.floor_z_mm = arm::TABLE_Z_MM - 1.0;
        assert!(c.validate().is_err(), "floor under the table");
        let mut c = ArmConfig::default();
        c.follow.distance_mm = f64::NAN;
        assert!(c.validate().is_err());
        let mut c = ArmConfig::default();
        c.workspace.no_go_z_mm = arm::TABLE_Z_MM;
        assert!(c.validate().is_err(), "base-rim zone switched off");
        let mut c = ArmConfig::default();
        c.ee_body = " ".into();
        assert!(c.validate().is_err());
    }
}
