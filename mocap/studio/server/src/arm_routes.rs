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
use mocap_io::arm::{self, Arm, ArmModel, ArmPose, CalStop, Drift, FollowParams, FollowStep, IrFit, Joints, LedSpec, Link, SimLeds, Workspace, V3};
use mocap_io::tracking::{BodyPose, TrackedMarker};
use nalgebra::Matrix3;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ArmConfig {
    pub follow: FollowParams,
    pub workspace: Workspace,
    /// Controller PTP velocity/acceleration ratio, percent.
    pub speed_pct: f64,
    /// Base and link LEDs (STEP model frame, nominal). Link holders are
    /// still being designed: any count per link, 0 included. The pen marker
    /// T1-T4 is fixed (`arm::TOOL_MARKER`) and not listed here.
    pub leds: Vec<LedSpec>,
}

impl Default for ArmConfig {
    fn default() -> Self { Self { follow: FollowParams::default(), workspace: Workspace::default(), speed_pct: 50.0, leds: arm::default_leds() } }
}

impl ArmConfig {
    fn validate(&self) -> Result<(), String> {
        let (f, w) = (&self.follow, &self.workspace);
        let nums = [f.distance_mm, f.gain, f.max_step_mm, f.deadband_mm, f.drift_gain, w.r_min_mm, w.r_max_mm, w.z_min_mm, w.z_max_mm, w.yaw_max_deg, w.no_go_r_mm, w.no_go_z_mm, self.speed_pct];
        if nums.iter().any(|v| !v.is_finite()) { return Err("config values must be finite".into()) }
        if !(0.0..=1.0).contains(&f.gain) || !(0.0..=1.0).contains(&f.drift_gain) { return Err("gains must be 0..1".into()) }
        if f.distance_mm <= 0.0 || f.max_step_mm <= 0.0 || f.deadband_mm < 0.0 { return Err("distance and max step must be > 0, deadband >= 0".into()) }
        if w.r_min_mm >= w.r_max_mm || w.z_min_mm >= w.z_max_mm || !(0.0..=180.0).contains(&w.yaw_max_deg) { return Err("workspace bounds are inverted or out of range".into()) }
        // The base rim zone can be moved, not removed.
        if w.no_go_r_mm < 100.0 || w.no_go_z_mm < arm::TABLE_Z_MM + 50.0 { return Err("the base-rim no-go zone must cover r >= 100 mm and z >= 50 mm above the table".into()) }
        if !(1.0..=100.0).contains(&self.speed_pct) { return Err("speed must be 1..100 %".into()) }
        let names: std::collections::HashSet<&str> = self.leds.iter().map(|l| l.name.as_str()).chain(arm::TOOL_MARKER.iter().map(|t| t.0)).collect();
        if names.len() != self.leds.len() + arm::TOOL_MARKER.len() || self.leds.iter().any(|l| l.name.trim().is_empty()) { return Err("LED names must be unique, non-empty and not T1-T4 (the pen marker)".into()) }
        if self.leds.iter().any(|l| l.link == Link::Tool) { return Err("tool LEDs are the fixed pen marker T1-T4; list base, upper and fore LEDs only".into()) }
        if self.leds.iter().filter(|l| l.link == Link::Base).count() < 3 { return Err("the base needs at least 3 LEDs (it is registered as a rigid body)".into()) }
        if self.leds.iter().flat_map(|l| l.cad_mm).any(|v| !v.is_finite()) { return Err("LED positions must be finite".into()) }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct Saved { config: ArmConfig, calibration: Option<ArmModel> }

/// arm.json, field by field: a calibration from another LED layout (older
/// tool, different link holders) is dropped, not allowed to take the config
/// down with it.
fn load_saved() -> Saved {
    let v: serde_json::Value = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let config: ArmConfig = serde_json::from_value(v["config"].clone()).unwrap_or_default();
    let calibration = serde_json::from_value::<ArmModel>(v["calibration"].clone()).ok().filter(|c| c.layout_matches(&config.leds));
    Saved { config, calibration }
}

/// One of the 9 LEDs this tick.
#[derive(Debug, Clone, Serialize)]
pub struct LedStatus {
    pub name: String,
    pub link: Link,
    /// Seen and identified this tick.
    pub seen: bool,
    pub track_id: Option<u64>,
    /// World, mm (where it was seen).
    pub world: Option<[f64; 3]>,
    /// |model at the IR joints - seen|, mm.
    pub err_mm: Option<f64>,
    /// Residual from the frozen calibration, mm.
    pub cal_rms_mm: Option<f64>,
    /// Where the model puts it (IR joints, else reported), world mm: lets
    /// the UI mark a missing LED where it should be.
    pub expected: Option<[f64; 3]>,
}

/// Arm pose from IR alone vs what the controller reports.
#[derive(Debug, Clone, Serialize)]
pub struct IrStatus {
    pub joints: Joints,
    /// IR - reported, degrees.
    pub joint_err_deg: [f64; 3],
    pub rms_mm: f64,
    /// World, mm: table, shoulder, elbow, wrist, pen.
    pub skeleton: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArmStatus {
    /// "sim" | "dobot COM5"; None = no arm.
    pub connected: Option<String>,
    /// LEDs come from the simulator (sim arm), not the cameras.
    pub sim_leds: bool,
    /// "idle" | "calibrating" | "following"
    pub mode: &'static str,
    pub pose: Option<ArmPose>,
    pub alarm: bool,
    pub error: Option<String>,
    /// World frame (IR), mm.
    pub target: Option<[f64; 3]>,
    pub target_id: Option<u64>,
    /// Follow lost its dot and stopped the arm.
    pub target_lost: bool,
    /// The pen tip from the pen marker's pose (IR alone), world mm.
    pub pen_ir: Option<[f64; 3]>,
    /// Reported joints through the model, world mm (same points as `ir.skeleton`).
    pub skeleton_reported: Option<Vec<[f64; 3]>>,
    pub ir: Option<IrStatus>,
    pub leds: Vec<LedStatus>,
    /// Base frame from the live B1-B3 fit (before calibration) or the frozen calibration.
    pub base_source: &'static str,
    pub drift_mm: [f64; 3],
    pub follow: Option<FollowStep>,
    pub calibration: Option<ArmModel>,
    /// (stop reached, total stops, stops captured)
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
        let saved = load_saved();
        let (tx, rx) = channel();
        Self {
            tx: Mutex::new(tx), rx: Mutex::new(Some(rx)), frame: Mutex::new(None),
            status: Mutex::new(ArmStatus {
                connected: None, sim_leds: false, mode: "idle", pose: None, alarm: false, error: None, target: None, target_id: None, target_lost: false,
                pen_ir: None, skeleton_reported: None, ir: None, leds: Vec::new(), base_source: "none",
                drift_mm: [0.0; 3], follow: None, calibration: saved.calibration, calibration_progress: None, config: saved.config,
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
    /// `had_target`: a dot was held last tick (loss = transition, stop once).
    Following { dir: V3, target_id: Option<u64>, had_target: bool },
    Calibrating { stops: Vec<[f64; 3]>, i: usize, sent: bool, reached: Option<Instant>, frames: Vec<Vec<V3>>, done: Vec<CalStop> },
}

struct Worker {
    state: AppState, arm: Option<Box<dyn Arm>>, sim: Option<SimLeds>, mode: Mode, drift: Drift,
    last_xyz: Option<V3>, still_since: Instant, tick: u64, last_ir: Option<Joints>,
    /// Sim only: add the demo target dot when no real tracks arrive.
    sim_dot: bool,
}

fn e(err: impl std::fmt::Display) -> String { err.to_string() }

impl Worker {
    fn new(state: AppState) -> Self {
        Self { state, arm: None, sim: None, mode: Mode::Idle, drift: Drift::default(), last_xyz: None, still_since: Instant::now(), tick: 0, last_ir: None, sim_dot: true }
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

    /// The model IR runs on: the frozen calibration, else the CAD guess
    /// registered on the base triangle seen right now.
    fn model(&self, pts: &[V3], leds: &[LedSpec]) -> (Option<ArmModel>, &'static str) {
        if let Some(c) = self.state.arm.status.lock().calibration.clone() { return (Some(c), "calibration") }
        let m = ArmModel::nominal(Matrix3::identity(), V3::zeros(), leds).register_base(pts);
        let src = if m.is_some() { "live B1-B3" } else { "none" };
        (m, src)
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

    /// Pen target (robot frame) -> clamped -> the controller's xyz.
    fn pen_command(model: &ArmModel, ws: &Workspace, pen: V3, pose: &ArmPose) -> Result<[f64; 3], String> {
        model.command_xyz(ws.clamp(pen), pose).map(Into::into).ok_or_else(|| format!("pen target {pen:?} is out of the arm's reach"))
    }

    fn handle(&mut self, cmd: Cmd) {
        self.set(|s| s.error = None);
        let r: Result<(), String> = (|| {
            match cmd {
                Cmd::Stop => { self.mode = Mode::Idle; if let Some(a) = self.arm.as_mut() { a.stop().map_err(e)?; a.clear_alarms().map_err(e)?; } }
                Cmd::Connect { driver, port } => {
                    self.mode = Mode::Idle;
                    self.arm = None;
                    self.sim = None;
                    let speed = self.state.arm.status.lock().config.speed_pct;
                    let (arm, name): (Box<dyn Arm>, String) = match (driver.as_str(), port) {
                        ("sim", _) => (Box::new(arm::SimArm::new()), "sim".into()),
                        ("dobot", Some(p)) => (Box::new(arm::Dobot::open(&p, speed).map_err(e)?), format!("dobot {p}")),
                        ("dobot", None) => return Err("dobot needs a serial port".into()),
                        (d, _) => return Err(format!("unknown arm driver {d:?}")),
                    };
                    // The sim arm brings its own LEDs (as configured): 0.3 mm noise, 5% dropouts.
                    if driver == "sim" { self.sim = Some(SimLeds::new(1, 0.3, 0.05, &self.state.arm.status.lock().config.leds)) }
                    self.arm = Some(arm);
                    let sim = self.sim.is_some();
                    self.set(|s| { s.connected = Some(name); s.sim_leds = sim; });
                }
                Cmd::Disconnect => {
                    if let Some(mut a) = self.arm.take() { let _ = a.stop(); }
                    self.sim = None;
                    self.mode = Mode::Idle;
                    self.set(|s| { s.connected = None; s.pose = None; s.sim_leds = false; s.ir = None; s.leds.clear(); s.skeleton_reported = None; s.pen_ir = None; });
                }
                Cmd::Config(c) => {
                    // A calibration of another LED layout is meaningless: drop it.
                    self.set(|s| { if s.calibration.as_ref().is_some_and(|m| !m.layout_matches(&c.leds)) { s.calibration = None } s.config = c; });
                    self.save();
                }
                cmd => {
                    let arm = self.arm.as_mut().ok_or("no arm connected")?;
                    let (cfg, cal) = { let s = self.state.arm.status.lock(); (s.config.clone(), s.calibration.clone()) };
                    let model = cal.clone().unwrap_or_else(|| ArmModel::nominal(Matrix3::identity(), V3::zeros(), &cfg.leds));
                    match cmd {
                        Cmd::Home => { self.mode = Mode::Idle; arm.home().map_err(e)? }
                        Cmd::Move(p) => {
                            self.mode = Mode::Idle;
                            let pose = arm.pose().map_err(e)?;
                            arm.move_to(Self::pen_command(&model, &cfg.workspace, p.into(), &pose)?).map_err(e)?
                        }
                        Cmd::Follow(false) => { self.mode = Mode::Idle; arm.stop().map_err(e)? }
                        Cmd::Follow(true) => {
                            if cal.is_none() { return Err("calibrate the arm before following".into()) }
                            self.mode = Mode::Following { dir: V3::x(), target_id: None, had_target: false };
                        }
                        Cmd::Calibrate => {
                            let stops = arm::calibration_grid(&cfg.workspace);
                            self.mode = Mode::Calibrating { stops, i: 0, sent: false, reached: None, frames: Vec::new(), done: Vec::new() };
                        }
                        _ => unreachable!(),
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = r { self.fail(e) }
        // Reflect a stop at once, not on the next tick.
        if matches!(self.mode, Mode::Idle) { self.set(|s| { s.mode = "idle"; s.follow = None; s.calibration_progress = None; s.target_lost = false; }) }
    }

    fn step(&mut self) -> Result<(), String> {
        let Some(arm) = self.arm.as_mut() else { return Ok(()) };
        let pose = arm.pose().map_err(e)?;
        let alarm = self.tick % 10 == 0 && arm.alarm().map_err(e)?;
        self.step_with(pose, alarm)
    }

    fn step_with(&mut self, pose: ArmPose, alarm: bool) -> Result<(), String> {
        let reported: Joints = [pose.joints[0], pose.joints[1], pose.joints[2]];
        let xyz = V3::from(pose.xyz);
        if self.last_xyz.is_none_or(|l| (l - xyz).norm() > 0.5) { self.still_since = Instant::now() }
        self.last_xyz = Some(xyz);
        let still = self.still_since.elapsed() >= STILL;

        // Every point the rig sees (no ids for sim LEDs), plus rigid-body claims.
        let (tracks, bodies) = self.state.arm.frame.lock().as_ref()
            .filter(|f| f.at.elapsed() < STALE)
            .map(|f| (f.tracks.clone(), f.bodies.clone()))
            .unwrap_or_default();
        let mut tracks = tracks;
        let mut seen: Vec<(Option<u64>, V3)> = tracks.iter().filter(|t| t.state != "tentative").map(|t| (Some(t.id), V3::from(t.position))).collect();
        if let Some(sim) = self.sim.as_mut() {
            seen.extend(sim.render(reported).into_iter().map(|(_, p)| (None, p)));
            // Demo target for the sim arm with no cameras: a slow circling dot
            // (track 900) that hides 3 s of every 20 s, so follow's stop-on-loss
            // shows up live too.
            if self.sim_dot && tracks.is_empty() && self.tick % 400 < 340 {
                let a = self.tick as f64 * 0.01;
                let dot = sim.truth.to_world(V3::new(150.0 + 50.0 * a.cos(), 90.0 * a.sin(), 30.0 + 20.0 * (0.7 * a).sin()));
                tracks.push(TrackedMarker { id: 900, position: dot.into(), hits: 100, velocity: [0.0; 3], state: "confirmed", quality: 1.0, age_s: 1.0 });
            }
        }
        let pts: Vec<V3> = seen.iter().map(|s| s.1).collect();

        let cfg = self.state.arm.status.lock().config.clone();
        let (model, base_source) = self.model(&pts, &cfg.leds);
        let fit: Option<IrFit> = model.as_ref().and_then(|m| arm::ir_joints(m, &pts, Some(self.last_ir.unwrap_or(reported))));
        self.last_ir = fit.as_ref().map(|f| f.joints);
        // The pen tip from the marker's own pose (3+ of T1-T4 seen), or nothing.
        let pen_ir: Option<V3> = fit.as_ref().and_then(|f| f.pen_world).map(Into::into);
        if let (Some(m), Some(p), true) = (&model, pen_ir, still) {
            if self.state.arm.status.lock().calibration.is_some() { self.drift.update(p, m.pen_robot(reported), m, cfg.follow.drift_gain) }
        }
        // Single-dot targets: confirmed tracks that are neither an arm LED nor in a rigid body.
        let claimed: Vec<u64> = bodies.iter().flat_map(|b| b.marker_track_ids.iter().flatten().copied()).collect();
        let led_ids: Vec<u64> = fit.as_ref().map(|f| f.assign.iter().flatten().filter_map(|&k| seen[k].0).collect()).unwrap_or_default();
        let free: Vec<&TrackedMarker> = tracks.iter().filter(|t| t.state == "confirmed" && !claimed.contains(&t.id) && !led_ids.contains(&t.id)).collect();

        let arm = self.arm.as_mut().expect("step checked the arm");
        let mut follow = None;
        let mut target = None;
        let mut lost = false;
        let mut mode_name = "idle";
        let mut progress = None;
        let mut done_cal = None;
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Following { dir, target_id, had_target } => {
                mode_name = "following";
                let m = model.as_ref().ok_or("following without a calibrated arm model")?;
                let pen = m.pen_robot(reported);
                let pen_world = m.to_world(pen) + self.drift.0;
                // Keep the same dot while it lives; otherwise the one nearest the pen.
                let pick = free.iter().find(|t| Some(t.id) == *target_id)
                    .or_else(|| free.iter().min_by(|a, b| (V3::from(a.position) - pen_world).norm().total_cmp(&(V3::from(b.position) - pen_world).norm())));
                if let Some(t) = pick {
                    *target_id = Some(t.id);
                    *had_target = true;
                    target = Some((t.id, t.position));
                    let s = arm::follow_step(t.position.into(), pen, &self.drift, m, dir, &cfg.follow, &cfg.workspace);
                    if let Some(cmd) = s.command_robot {
                        let xyz = m.command_xyz(cmd.into(), &pose).ok_or("follow: pen command out of reach")?;
                        arm.stream_to(xyz.into()).map_err(e)?;
                    }
                    follow = Some(s);
                } else {
                    // Target lost: flush the queued setpoints so the arm stops now,
                    // not after finishing the motion it was streaming.
                    if *had_target { arm.stop().map_err(e)?; *had_target = false; }
                    lost = true;
                }
            }
            Mode::Calibrating { stops, i, sent, reached, frames, done } => {
                mode_name = "calibrating";
                if *i < stops.len() {
                    if !*sent {
                        let m = model.clone().unwrap_or_else(|| ArmModel::nominal(Matrix3::identity(), V3::zeros(), &cfg.leds));
                        arm.move_to(Self::pen_command(&m, &cfg.workspace, stops[*i].into(), &pose)?).map_err(e)?;
                        *sent = true;
                    }
                    else if reached.is_none() && arm.idle().map_err(e)? { *reached = Some(Instant::now()); frames.clear(); }
                    else if let Some(at) = *reached {
                        let age = at.elapsed();
                        if age >= SETTLE && !pts.is_empty() { frames.push(pts.clone()) }
                        if age >= SETTLE + COLLECT {
                            // ponytail: a stop where nothing was seen is skipped, not retried.
                            if frames.len() >= 3 { done.push(CalStop { joints: reported, xyz: pose.xyz, frames: std::mem::take(frames) }) }
                            *i += 1; *sent = false; *reached = None;
                        }
                    }
                    progress = Some((*i, stops.len(), done.len()));
                } else {
                    let guess = self.state.arm.status.lock().calibration.clone().unwrap_or_else(|| ArmModel::nominal(Matrix3::identity(), V3::zeros(), &cfg.leds));
                    done_cal = Some(arm::calibrate(&guess, done));
                }
            }
        }
        if let Some(fit) = done_cal {
            self.mode = Mode::Idle;
            mode_name = "idle";
            let c = fit.map_err(e)?;
            self.drift = Drift::default();
            self.last_ir = None;
            self.set(|s| s.calibration = Some(c));
            self.save();
        }

        let skeleton_reported = model.as_ref().map(|m| m.skeleton(reported));
        let ir = match (&model, &fit) {
            (Some(m), Some(f)) => Some(IrStatus {
                joints: f.joints, joint_err_deg: [0, 1, 2].map(|k| f.joints[k] - reported[k]), rms_mm: f.rms_mm, skeleton: m.skeleton(f.joints),
            }),
            _ => None,
        };
        let cal_rms = self.state.arm.status.lock().calibration.as_ref().map(|c| c.led_rms_mm.clone());
        let base = ArmModel::nominal(Matrix3::identity(), V3::zeros(), &cfg.leds);
        let at = fit.as_ref().map_or(reported, |f| f.joints);
        let leds: Vec<LedStatus> = model.as_ref().unwrap_or(&base).leds.iter().enumerate().map(|(i, l)| {
            let k = fit.as_ref().and_then(|f| f.assign[i]);
            LedStatus {
                name: l.name.clone(), link: l.link, seen: k.is_some(), track_id: k.and_then(|k| seen[k].0),
                world: k.map(|k| pts[k].into()), err_mm: fit.as_ref().and_then(|f| f.led_err_mm[i]),
                cal_rms_mm: cal_rms.as_ref().and_then(|r| r.get(i).copied().flatten()),
                expected: model.as_ref().map(|m| m.led_world(i, at).into()),
            }
        }).collect();

        if self.state.recorder.is_active() {
            let unix_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
            self.state.recorder.record_arm(crate::frame_recorder::RecordedArm {
                unix_us, joints_deg: reported, robot_xyz: pose.xyz,
                command_robot: follow.as_ref().and_then(|f| f.command_robot),
                reported_world: model.as_ref().map(|m| m.pen_world(reported).into()), ir_tool: pen_ir.map(Into::into),
                ir_joints_deg: ir.as_ref().map(|i| i.joints),
                skeleton_reported: skeleton_reported.clone(), skeleton_ir: ir.as_ref().map(|i| i.skeleton.clone()),
                leds: leds.iter().filter_map(|l| l.world.map(|w| (l.name.clone(), w))).collect(),
            });
        }
        let drift = self.drift.0;
        self.set(|s| {
            s.pose = Some(pose); s.alarm = alarm || (s.alarm && self.tick % 10 != 0); s.mode = mode_name; s.follow = follow;
            s.target = target.map(|t| t.1); s.target_id = target.map(|t| t.0); s.target_lost = lost; s.pen_ir = pen_ir.map(Into::into);
            s.drift_mm = drift.into(); s.calibration_progress = progress; s.ir = ir; s.leds = leds; s.skeleton_reported = skeleton_reported;
            s.base_source = base_source;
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

    /// The real worker + sim arm + its simulated LEDs (noise, dropouts, no
    /// ids): calibrate from the nominal guess -> IR joints track the
    /// reported ones -> follow a moving dot with the pen -> stop on loss.
    #[test]
    fn sim_arm_calibrates_tracks_and_follows_a_dot() {
        let dir = std::env::temp_dir().join(format!("arm-e2e-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("MOCAP_STUDIO_DIR", &dir);
        let state = crate::response_tests::test_state_for_arm();
        // studio_dir() is per process: an arm.json from an earlier run may have loaded.
        state.arm.status.lock().calibration = None;
        let mut w = Worker::new(state.clone());
        w.sim_dot = false; // this test drives the target itself, including its loss
        let tick = |w: &mut Worker, dot: Option<V3>| {
            state.arm.observe(&dot.map(|d| vec![marker(99, d)]).unwrap_or_default(), &[]);
            w.step().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        };
        w.handle(Cmd::Config(ArmConfig { speed_pct: 100.0, ..Default::default() }));
        w.handle(Cmd::Connect { driver: "sim".into(), port: None });
        w.handle(Cmd::Follow(true));
        assert!(state.arm.status.lock().error.as_deref().unwrap_or("").contains("calibrate"), "follow must refuse before calibration");
        // Before calibration: base from the live B1-B3 fit, nominal LEDs.
        tick(&mut w, None);
        assert_eq!(state.arm.status.lock().base_source, "live B1-B3");

        w.handle(Cmd::Calibrate);
        let started = Instant::now();
        while state.arm.status.lock().calibration.is_none() {
            assert!(started.elapsed() < Duration::from_secs(60), "calibration never finished: {:?}", state.arm.status.lock().calibration_progress);
            assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
            tick(&mut w, None);
        }
        let cal = state.arm.status.lock().calibration.clone().unwrap();
        // A stop that collected < 3 frames is skipped by design; a loaded debug
        // build can slow ticks enough to lose one, so not every stop is required.
        assert!(cal.rms_mm < 0.6 && cal.points >= 10, "calibration rms {} over {} stops", cal.rms_mm, cal.points);
        assert!(cal.led_rms_mm.iter().all(|r| r.is_some_and(|r| r < 1.0)), "{:?}", cal.led_rms_mm);
        // studio_dir() is fixed once per process (env may be set by the runner).
        assert!(path().is_file(), "calibration not persisted");
        let truth = w.sim.as_ref().unwrap().truth.clone();
        let pen_err = |m: &ArmModel| (m.pen_offset() - truth.pen_offset()).norm();
        assert!(pen_err(&cal) < 1.0, "pen offset off by {:.2} mm after calibration", pen_err(&cal));
        // The marker's mount on the pen (turned + shifted in the sim) is solved too.
        let marker_err = cal.leds.iter().zip(&truth.leds).filter(|(a, _)| a.link == Link::Tool).map(|(a, b)| (V3::from(a.local_mm) - V3::from(b.local_mm)).norm()).fold(0.0, f64::max);
        assert!(marker_err < 1.0, "pen marker LEDs off by {marker_err:.2} mm after calibration");

        // Frozen: IR joints vs reported, every LED identified most ticks.
        tick(&mut w, None);
        let st = state.arm.status.lock().clone();
        assert_eq!(st.base_source, "calibration");
        let ir = st.ir.expect("IR pose");
        assert!(ir.joint_err_deg.iter().all(|e| e.abs() < 0.5), "IR vs reported {:?}", ir.joint_err_deg);
        assert!(st.leds.iter().filter(|l| l.seen).count() >= 9, "{:?}", st.leds.iter().map(|l| (&l.name, l.seen)).collect::<Vec<_>>());
        // The pen tip by IR (marker pose) vs the TRUE pen tip.
        let p = st.pose.unwrap();
        let tip_err = (V3::from(st.pen_ir.expect("pen tip by IR")) - truth.pen_world([p.joints[0], p.joints[1], p.joints[2]])).norm();
        assert!(tip_err < 2.0, "IR pen tip off by {tip_err:.2} mm");

        w.handle(Cmd::Follow(true));
        state.recorder.start(&dir, "tracking").expect("start recording");
        let before = state.recorder.recorded();
        // Dot wanders through the reachable volume, in world coordinates.
        for i in 0..400 {
            let s = f64::from(i) * 0.02;
            tick(&mut w, Some(truth.to_world(V3::new(140.0 + 40.0 * s.sin(), 30.0 * s.cos(), 40.0))));
        }
        let recorded = state.recorder.recorded() - before;
        let rrd = state.recorder.stop().expect("stop recording");
        assert!(recorded >= 300, "arm ticks recorded: {recorded}");
        assert!(std::fs::metadata(&rrd).map_or(0, |m| m.len()) > 10_000, "rrd too small");
        let st = state.arm.status.lock().clone();
        assert_eq!(st.mode, "following");
        let f = st.follow.expect("following produced no step");
        assert_eq!(st.target_id, Some(99));
        // Distance measured the way the user would: the TRUE pen to the dot.
        let pose = st.pose.unwrap();
        let pen = truth.pen_world([pose.joints[0], pose.joints[1], pose.joints[2]]);
        let held = (pen - V3::from(st.target.unwrap())).norm();
        assert!((held - st.config.follow.distance_mm).abs() < 10.0, "holding {held:.1} mm (loop thinks {:.1})", f.distance_mm);

        // Mid-move target loss: the arm must stop where it is, not finish the stream.
        let s = 8.5;
        tick(&mut w, Some(truth.to_world(V3::new(140.0 + 40.0 * f64::sin(s), 30.0 * f64::cos(s), -10.0))));
        tick(&mut w, None);
        let at_loss = V3::from(state.arm.status.lock().pose.unwrap().xyz);
        for _ in 0..10 { tick(&mut w, None) }
        let st = state.arm.status.lock().clone();
        assert!(st.target_lost && st.follow.is_none() && st.mode == "following");
        let moved = (V3::from(st.pose.unwrap().xyz) - at_loss).norm();
        assert!(moved < 1.0, "arm kept moving {moved:.1} mm after the target was lost");
        w.handle(Cmd::Stop);
        assert_eq!(state.arm.status.lock().mode, "idle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A jog into the base-rim zone is clamped above the rim.
    #[test]
    fn move_into_the_base_rim_is_clamped() {
        let state = crate::response_tests::test_state_for_arm();
        // studio_dir() is per process: an arm.json from an earlier run may have loaded.
        state.arm.status.lock().calibration = None;
        let mut w = Worker::new(state.clone());
        // Straight into the status, not Cmd::Config: that would save arm.json.
        state.arm.status.lock().config = ArmConfig { speed_pct: 100.0, workspace: Workspace { r_min_mm: 60.0, z_min_mm: -130.0, ..Default::default() }, ..Default::default() };
        w.handle(Cmd::Connect { driver: "sim".into(), port: None });
        w.handle(Cmd::Move([100.0, 0.0, -120.0]));
        assert!(state.arm.status.lock().error.is_none(), "{:?}", state.arm.status.lock().error);
        let started = Instant::now();
        while !w.arm.as_mut().unwrap().idle().unwrap() { assert!(started.elapsed() < Duration::from_secs(5)); std::thread::sleep(Duration::from_millis(10)) }
        w.step().unwrap();
        let st = state.arm.status.lock().clone();
        let m = ArmModel::nominal(Matrix3::identity(), V3::zeros(), &arm::default_leds());
        let p = st.pose.unwrap();
        let pen = m.pen_robot([p.joints[0], p.joints[1], p.joints[2]]);
        assert!((pen - V3::new(100.0, 0.0, st.config.workspace.no_go_z_mm)).norm() < 0.5, "pen ended at {pen}");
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
        let mut c = ArmConfig::default();
        c.workspace.no_go_z_mm = arm::TABLE_Z_MM;
        assert!(c.validate().is_err(), "base-rim zone switched off");
        // Link holders: any count, 0 included; the base keeps 3; T1-T4 are the marker's.
        let mut c = ArmConfig::default();
        c.leds.retain(|l| l.link == Link::Base);
        assert!(c.validate().is_ok());
        c.leds.pop();
        assert!(c.validate().is_err(), "2-LED base");
        let mut c = ArmConfig::default();
        c.leds[3].name = "T2".into();
        assert!(c.validate().is_err(), "name clash with the marker");
    }
}
