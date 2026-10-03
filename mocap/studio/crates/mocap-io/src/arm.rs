//! Robot arm integration: one `Arm` trait (Dobot Magician over USB serial,
//! plus a simulator for development), the IR-feedback follow law, and the
//! arm <-> IR world calibration fit. Sync and pure: the server owns threads,
//! timing and persistence.
//!
//! Frames: "robot" = the arm's own base frame (mm, Dobot: x forward, y left,
//! z up). "world" = the IR tracker's frame (mm). `Calibration` maps between.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use nalgebra::{Matrix3, Quaternion, UnitQuaternion, Vector3, Vector4};
use serde::{Deserialize, Serialize};

pub type V3 = Vector3<f64>;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ArmPose {
    /// Tool point, robot frame, mm.
    pub xyz: [f64; 3],
    /// Degrees: base, rear arm, forearm, end effector.
    pub joints: [f64; 4],
}

/// The vendor-neutral surface the rest of Studio uses. Another arm (MG400,
/// a UR over RTDE, ...) is one more impl of this trait.
pub trait Arm: Send {
    fn pose(&mut self) -> Result<ArmPose>;
    /// Point-to-point move; returns once queued (poll `idle`).
    fn move_to(&mut self, xyz: [f64; 3]) -> Result<()>;
    /// Streaming setpoint for closed-loop following. Ok(false) = dropped
    /// because the arm is still working through earlier setpoints.
    fn stream_to(&mut self, xyz: [f64; 3]) -> Result<bool>;
    /// True once every queued motion has finished.
    fn idle(&mut self) -> Result<bool>;
    fn home(&mut self) -> Result<()>;
    /// Halt now and drop queued motion. Must be safe to call at any time.
    fn stop(&mut self) -> Result<()>;
    /// A latched controller alarm (joint limit, lost step, ...).
    fn alarm(&mut self) -> Result<bool> { Ok(false) }
    fn clear_alarms(&mut self) -> Result<()> { Ok(()) }
}

// ---------------------------------------------------------------- simulator

/// Point mass that slews toward its goal: lets the UI and the follow loop
/// run without hardware. Not a dynamics model.
pub struct SimArm { pos: V3, goal: V3, at: Instant, speed_mm_s: f64 }

const SIM_HOME: [f64; 3] = [200.0, 0.0, 50.0];

impl SimArm {
    pub fn new() -> Self {
        Self { pos: SIM_HOME.into(), goal: SIM_HOME.into(), at: Instant::now(), speed_mm_s: 200.0 }
    }
    fn advance(&mut self) {
        let step = self.speed_mm_s * self.at.elapsed().as_secs_f64();
        self.at = Instant::now();
        let d = self.goal - self.pos;
        self.pos = if d.norm() <= step { self.goal } else { self.pos + d.normalize() * step };
    }
}

impl Default for SimArm { fn default() -> Self { Self::new() } }

impl Arm for SimArm {
    fn pose(&mut self) -> Result<ArmPose> {
        self.advance();
        let p = self.pos;
        Ok(ArmPose { xyz: p.into(), joints: [p.y.atan2(p.x).to_degrees(), 0.0, 0.0, 0.0] })
    }
    fn move_to(&mut self, xyz: [f64; 3]) -> Result<()> { self.advance(); self.goal = xyz.into(); Ok(()) }
    fn stream_to(&mut self, xyz: [f64; 3]) -> Result<bool> { self.move_to(xyz).map(|_| true) }
    fn idle(&mut self) -> Result<bool> { self.advance(); Ok((self.goal - self.pos).norm() < 0.1) }
    fn home(&mut self) -> Result<()> { self.move_to(SIM_HOME) }
    fn stop(&mut self) -> Result<()> { self.advance(); self.goal = self.pos; Ok(()) }
}

// ------------------------------------------------------------ Dobot Magician

/// Dobot Magician Communication Protocol v1.1.5 over the USB serial port.
/// Every motion is a *queued* command; the controller reports how far
/// through the queue it is, which is how `idle`/`stream_to` pace themselves.
pub struct Dobot { port: Box<dyn serialport::SerialPort>, last_queued: u64, r: f64 }

const RW: u8 = 0x01;
const QUEUED: u8 = 0x02;
const GET_POSE: u8 = 10;
const GET_ALARMS: u8 = 20;
const CLEAR_ALARMS: u8 = 21;
const HOME: u8 = 31;
const PTP_COMMON: u8 = 83;
const PTP: u8 = 84;
const CP_PARAMS: u8 = 90;
const CP: u8 = 91;
const Q_START: u8 = 240;
const Q_FORCE_STOP: u8 = 242;
const Q_CLEAR: u8 = 245;
const Q_INDEX: u8 = 246;
const MOVJ_XYZ: u8 = 1;
const CP_ABSOLUTE: u8 = 1;

/// AA AA len id ctrl params.. checksum; len = 2 + params, checksum = two's
/// complement of the byte sum of id, ctrl and params.
pub fn dobot_frame(id: u8, ctrl: u8, params: &[u8]) -> Vec<u8> {
    let mut f = vec![0xAA, 0xAA, (params.len() + 2) as u8, id, ctrl];
    f.extend_from_slice(params);
    f.push(f[3..].iter().fold(0u8, |s, b| s.wrapping_add(*b)).wrapping_neg());
    f
}

/// One reply frame -> (id, params). Resyncs on the AA AA header and skips
/// frames with a bad checksum.
pub fn read_frame(r: &mut impl Read, deadline: Instant) -> Result<(u8, Vec<u8>)> {
    let mut byte = || -> Result<u8> {
        let mut b = [0u8];
        loop {
            match r.read(&mut b) {
                Ok(1) => return Ok(b[0]),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e.into()),
            }
            if Instant::now() >= deadline { bail!("dobot: no reply (powered on, right port?)") }
        }
    };
    loop {
        let mut prev = 0u8;
        loop { let b = byte()?; if prev == 0xAA && b == 0xAA { break } prev = b; }
        let len = byte()? as usize;
        if len < 2 { continue }
        let body = (0..len).map(|_| byte()).collect::<Result<Vec<u8>>>()?;
        let sum = body.iter().fold(0u8, |s, b| s.wrapping_add(*b));
        if sum.wrapping_add(byte()?) == 0 { return Ok((body[0], body[2..].to_vec())) }
    }
}

fn f32s(v: &[f64]) -> Vec<u8> { v.iter().flat_map(|x| (*x as f32).to_le_bytes()).collect() }
fn floats(b: &[u8]) -> Vec<f64> {
    b.chunks_exact(4).map(|c| f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect()
}

impl Dobot {
    /// `speed_pct` scales the controller's PTP velocity and acceleration.
    pub fn open(port: &str, speed_pct: f64) -> Result<Self> {
        let port = serialport::new(port, 115_200).timeout(Duration::from_millis(50)).open()?;
        let mut d = Self { port, last_queued: 0, r: 0.0 };
        d.request(Q_CLEAR, RW, &[])?;
        d.request(Q_START, RW, &[])?;
        d.request(PTP_COMMON, RW, &f32s(&[speed_pct, speed_pct]))?;
        // CP: planned acc, junction velocity, acc; non-real-time planner.
        // ponytail: vendor-default-ish numbers; tune on the arm if streaming is jerky.
        let mut cp = f32s(&[200.0, 200.0, 200.0]);
        cp.push(0);
        d.request(CP_PARAMS, RW, &cp)?;
        d.last_queued = d.queue_index()?;
        d.pose()?;
        Ok(d)
    }

    fn request(&mut self, id: u8, ctrl: u8, params: &[u8]) -> Result<Vec<u8>> {
        let _ = self.port.clear(serialport::ClearBuffer::Input);
        self.port.write_all(&dobot_frame(id, ctrl, params))?;
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let (rid, payload) = read_frame(&mut self.port, deadline)?;
            if rid == id { return Ok(payload) }
        }
    }

    fn queued(&mut self, id: u8, params: &[u8]) -> Result<()> {
        let r = self.request(id, RW | QUEUED, params)?;
        let idx = r.get(..8).ok_or_else(|| anyhow!("dobot: queued command {id} returned no index"))?;
        self.last_queued = u64::from_le_bytes(idx.try_into()?);
        Ok(())
    }

    fn queue_index(&mut self) -> Result<u64> {
        let r = self.request(Q_INDEX, 0, &[])?;
        Ok(u64::from_le_bytes(r.get(..8).ok_or_else(|| anyhow!("dobot: short queue index"))?.try_into()?))
    }
}

impl Arm for Dobot {
    fn pose(&mut self) -> Result<ArmPose> {
        let v = floats(&self.request(GET_POSE, 0, &[])?);
        if v.len() < 8 { bail!("dobot: short pose reply") }
        self.r = v[3];
        Ok(ArmPose { xyz: [v[0], v[1], v[2]], joints: [v[4], v[5], v[6], v[7]] })
    }
    fn move_to(&mut self, p: [f64; 3]) -> Result<()> {
        let mut params = vec![MOVJ_XYZ];
        params.extend(f32s(&[p[0], p[1], p[2], self.r]));
        self.queued(PTP, &params)
    }
    /// At most two setpoints in flight: enough for CP to blend between them,
    /// few enough that the arm never chases a stale target for long.
    fn stream_to(&mut self, p: [f64; 3]) -> Result<bool> {
        if self.last_queued > self.queue_index()? + 1 { return Ok(false) }
        let mut params = vec![CP_ABSOLUTE];
        params.extend(f32s(&[p[0], p[1], p[2], 0.0]));
        // ponytail: CP absolute; if this firmware stutters on it, PTP MOVL_XYZ (mode 2) is the drop-in.
        self.queued(CP, &params).map(|_| true)
    }
    fn idle(&mut self) -> Result<bool> { Ok(self.queue_index()? >= self.last_queued) }
    fn home(&mut self) -> Result<()> { self.queued(HOME, &[0; 4]) }
    fn stop(&mut self) -> Result<()> {
        self.request(Q_FORCE_STOP, RW, &[])?;
        self.request(Q_CLEAR, RW, &[])?;
        self.request(Q_START, RW, &[])?;
        self.last_queued = self.queue_index()?;
        Ok(())
    }
    fn alarm(&mut self) -> Result<bool> { Ok(self.request(GET_ALARMS, 0, &[])?.iter().any(|b| *b != 0)) }
    fn clear_alarms(&mut self) -> Result<()> { self.request(CLEAR_ALARMS, RW, &[]).map(|_| ()) }
}

#[derive(Debug, Clone, Serialize)]
pub struct ArmPort { pub name: String, pub vid: u16, pub pid: u16, pub product: Option<String>, pub likely_dobot: bool }

/// Every USB serial port. Magician bridges: CH340 (1A86:7523) on current
/// units, CP210x (10C4:EA60) on early ones.
pub fn list_ports() -> Vec<ArmPort> {
    serialport::available_ports().unwrap_or_default().into_iter().filter_map(|p| match p.port_type {
        serialport::SerialPortType::UsbPort(u) => Some(ArmPort {
            likely_dobot: matches!((u.vid, u.pid), (0x1A86, 0x7523) | (0x10C4, 0xEA60)),
            name: p.port_name, vid: u.vid, pid: u.pid, product: u.product,
        }),
        _ => None,
    }).collect()
}

// --------------------------------------------------------------- calibration

/// world = r * robot + t. The tool point sits at `tool_offset_mm` in the
/// end-effector rigid body's own frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Calibration {
    pub r: [[f64; 3]; 3],
    pub t: [f64; 3],
    pub tool_offset_mm: [f64; 3],
    /// Residual |IR tool point - mapped robot tool point| over the samples:
    /// the IR system's accuracy measured against the arm.
    pub rms_mm: f64,
    pub max_mm: f64,
    pub points: usize,
}

impl Calibration {
    pub fn rot(&self) -> Matrix3<f64> { Matrix3::from_fn(|i, j| self.r[i][j]) }
    pub fn to_world(&self, robot: V3) -> V3 { self.rot() * robot + V3::from(self.t) }
    pub fn to_robot(&self, world: V3) -> V3 { self.rot().transpose() * (world - V3::from(self.t)) }
    /// Tool point in world from the end-effector body's pose.
    pub fn tool(&self, body_r: &Matrix3<f64>, body_t: &V3) -> V3 { body_r * V3::from(self.tool_offset_mm) + body_t }
}

/// Where the arm said its tool was, and the end-effector body pose the
/// cameras saw there.
#[derive(Debug, Clone, Copy)]
pub struct CalSample { pub robot: V3, pub body_r: Matrix3<f64>, pub body_t: V3 }

/// Solve (robot -> world transform, tool offset) by alternating Kabsch with
/// the closed-form offset (each body_r is orthonormal, so the offset's least
/// squares solve is a mean). With a static wrist the body only yaws with J1,
/// so the offset along that axis is unobservable; it stays at the body
/// origin's height and the transform absorbs it, which leaves the mapped
/// tool point consistent.
pub fn fit_calibration(samples: &[CalSample]) -> Result<Calibration> {
    if samples.len() < 4 { bail!("calibration needs at least 4 poses with the end-effector body visible, got {}", samples.len()) }
    let n = samples.len() as f64;
    let robot: Vec<V3> = samples.iter().map(|s| s.robot).collect();
    let (mut r, mut t, mut o) = (Matrix3::identity(), V3::zeros(), V3::zeros());
    for _ in 0..2000 {
        let world: Vec<V3> = samples.iter().map(|s| s.body_r * o + s.body_t).collect();
        (r, t, _) = crate::tracking::kabsch(&robot, &world);
        let next = samples.iter().map(|s| s.body_r.transpose() * (r * s.robot + t - s.body_t)).sum::<V3>() / n;
        let done = (next - o).norm() < 1e-7;
        o = next;
        if done { break }
    }
    let res: Vec<f64> = samples.iter().map(|s| (r * s.robot + t - (s.body_r * o + s.body_t)).norm()).collect();
    Ok(Calibration {
        r: [[r[(0, 0)], r[(0, 1)], r[(0, 2)]], [r[(1, 0)], r[(1, 1)], r[(1, 2)]], [r[(2, 0)], r[(2, 1)], r[(2, 2)]]],
        t: t.into(), tool_offset_mm: o.into(),
        rms_mm: (res.iter().map(|e| e * e).sum::<f64>() / n).sqrt(),
        max_mm: res.iter().copied().fold(0.0, f64::max),
        points: samples.len(),
    })
}

/// Mean of several body poses (sign-aligned quaternion mean): one sample
/// per calibration stop, averaged over the settle window.
pub fn mean_pose(poses: &[(Matrix3<f64>, V3)]) -> Option<(Matrix3<f64>, V3)> {
    let first = UnitQuaternion::from_matrix(&poses.first()?.0).into_inner().coords;
    let (mut q, mut t) = (Vector4::zeros(), V3::zeros());
    for (r, p) in poses {
        let c = UnitQuaternion::from_matrix(r).into_inner().coords;
        q += if c.dot(&first) < 0.0 { -c } else { c };
        t += p;
    }
    let q = UnitQuaternion::from_quaternion(Quaternion::from(q));
    Some((q.to_rotation_matrix().into_inner(), t / poses.len() as f64))
}

/// 12 calibration stops spread through the workspace (3 yaws x 2 radii x 2
/// heights), all inside `ws` so the arm never faults on a limit.
pub fn calibration_grid(ws: &Workspace) -> Vec<[f64; 3]> {
    let yaw = ws.yaw_max_deg.min(35.0);
    let mut out = Vec::new();
    for z in [ws.z_min_mm + 25.0, ws.z_max_mm - 25.0] {
        for r in [ws.r_min_mm + 25.0, ws.r_max_mm - 25.0] {
            for a in [-yaw, 0.0, yaw] {
                let a = a.to_radians();
                out.push(ws.clamp(V3::new(r * a.cos(), r * a.sin(), z)).into());
            }
        }
    }
    out
}

// -------------------------------------------------------------------- follow

/// Reachable box in the robot frame. Defaults are conservative Magician
/// limits; widen per arm after checking the real envelope.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace { pub r_min_mm: f64, pub r_max_mm: f64, pub z_min_mm: f64, pub z_max_mm: f64, pub yaw_max_deg: f64 }

impl Default for Workspace {
    fn default() -> Self { Self { r_min_mm: 150.0, r_max_mm: 300.0, z_min_mm: -30.0, z_max_mm: 130.0, yaw_max_deg: 90.0 } }
}

impl Workspace {
    pub fn clamp(&self, p: V3) -> V3 {
        let yaw = p.y.atan2(p.x).clamp(-self.yaw_max_deg.to_radians(), self.yaw_max_deg.to_radians());
        let r = p.x.hypot(p.y).clamp(self.r_min_mm, self.r_max_mm);
        V3::new(r * yaw.cos(), r * yaw.sin(), p.z.clamp(self.z_min_mm, self.z_max_mm))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowParams {
    /// Distance to hold from the target, tool point to marker.
    pub distance_mm: f64,
    /// Fraction of the error corrected per tick (0..1].
    pub gain: f64,
    /// Largest commanded step per tick: the speed limit.
    pub max_step_mm: f64,
    /// No command while the error is below this (about 2x IR jitter).
    pub deadband_mm: f64,
    /// Fraction of the IR-measured drift absorbed per still tick (0..1].
    pub drift_gain: f64,
}

impl Default for FollowParams {
    fn default() -> Self { Self { distance_mm: 120.0, gain: 0.6, max_step_mm: 20.0, deadband_mm: 2.0, drift_gain: 0.1 } }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct FollowStep {
    pub desired_world: [f64; 3],
    pub desired_robot: [f64; 3],
    /// None = inside the deadband, nothing sent.
    pub command_robot: Option<[f64; 3]>,
    /// Current tool-to-target distance.
    pub distance_mm: f64,
    /// |desired - tool|.
    pub error_mm: f64,
    /// The workspace limited this command: the target is out of reach.
    pub clamped: bool,
}

/// Where the tool really is, by IR, minus where the arm says it is (world
/// frame, mm). Calibration error + lost steps + link sag in one vector.
///
/// Two loops: the follow law runs fast on the arm's own reported pose (no
/// latency); IR only trims this drift, and only while the arm is still,
/// because an IR fix lags the arm by the camera + Wi-Fi delay and would read
/// motion as error.
#[derive(Debug, Clone, Copy, Default)]
pub struct Drift(pub V3);

impl Drift {
    pub fn update(&mut self, ee_ir: V3, robot_xyz: V3, cal: &Calibration, gain: f64) {
        self.0 += (ee_ir - cal.to_world(robot_xyz) - self.0) * gain.clamp(0.0, 1.0);
    }
}

/// One control tick. Goal: the tool on the ray from the target through the
/// tool, `distance_mm` out. `dir` carries the last direction across ticks
/// where tool and target coincide.
pub fn follow_step(target: V3, robot_xyz: V3, drift: &Drift, cal: &Calibration, dir: &mut V3, p: &FollowParams, ws: &Workspace) -> FollowStep {
    let ee = cal.to_world(robot_xyz) + drift.0;
    let away = ee - target;
    if away.norm() > 1.0 { *dir = away.normalize() }
    let desired = target + *dir * p.distance_mm;
    let err = cal.rot().transpose() * (desired - ee);
    let mut step = err * p.gain.clamp(0.0, 1.0);
    if step.norm() > p.max_step_mm { step = step.normalize() * p.max_step_mm }
    let raw = robot_xyz + step;
    let cmd = ws.clamp(raw);
    FollowStep {
        desired_world: desired.into(),
        desired_robot: cal.to_robot(desired - drift.0).into(),
        command_robot: (err.norm() > p.deadband_mm).then_some(cmd.into()),
        distance_mm: away.norm(),
        error_mm: err.norm(),
        clamped: (cmd - raw).norm() > 1e-6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot(yaw_deg: f64, tilt_deg: f64) -> Matrix3<f64> {
        (UnitQuaternion::from_euler_angles(tilt_deg.to_radians(), 0.0, 0.0)
            * UnitQuaternion::from_euler_angles(0.0, 0.0, yaw_deg.to_radians())).to_rotation_matrix().into_inner()
    }

    fn cal(r: Matrix3<f64>, t: V3) -> Calibration {
        Calibration { r: [[r[(0, 0)], r[(0, 1)], r[(0, 2)]], [r[(1, 0)], r[(1, 1)], r[(1, 2)]], [r[(2, 0)], r[(2, 1)], r[(2, 2)]]],
            t: t.into(), tool_offset_mm: [0.0; 3], rms_mm: 0.0, max_mm: 0.0, points: 0 }
    }

    #[test]
    fn frames_match_the_protocol() {
        // GetPose, straight from the protocol document / pydobot.
        assert_eq!(dobot_frame(GET_POSE, 0, &[]), [0xAA, 0xAA, 0x02, 0x0A, 0x00, 0xF6]);
        let pose = f32s(&[200.0, -10.0, 50.0, 0.0, -2.9, 45.0, 45.0, 0.0]);
        let mut wire = vec![0x00, 0xAA, 0x13]; // noise before the header
        let mut bad = dobot_frame(GET_POSE, 0, &pose);
        *bad.last_mut().unwrap() ^= 0xFF; // corrupt checksum: must be skipped
        wire.extend(bad);
        wire.extend(dobot_frame(GET_POSE, 0, &pose));
        let (id, params) = read_frame(&mut std::io::Cursor::new(wire), Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(id, GET_POSE);
        assert_eq!(floats(&params)[..3], [200.0, -10.0, 50.0]);
    }

    #[test]
    fn calibration_recovers_transform_and_tool_offset() {
        let (r_true, t_true) = (rot(30.0, 4.0), V3::new(-400.0, 250.0, 80.0));
        let mount = rot(10.0, 0.0);
        let tool = V3::new(35.0, -12.0, 0.0); // body frame; z (yaw axis) unobservable by design
        let samples: Vec<CalSample> = calibration_grid(&Workspace::default()).iter().map(|&p| {
            let p = V3::from(p);
            // Static wrist: the end-effector body yaws with J1 only.
            let body_r = r_true * rot(p.y.atan2(p.x).to_degrees(), 0.0) * mount;
            CalSample { robot: p, body_r, body_t: r_true * p + t_true - body_r * tool }
        }).collect();
        let c = fit_calibration(&samples).unwrap();
        // Alternation converges linearly: micron-level is far below IR noise.
        assert!(c.rms_mm < 1e-3, "rms {}", c.rms_mm);
        assert!((c.rot() - r_true).norm() < 1e-5);
        // Along the yaw axis the offset is unobservable (absorbed by t); in-plane it is exact.
        assert!((c.tool_offset_mm[0] - tool.x).hypot(c.tool_offset_mm[1] - tool.y) < 1e-3, "{:?}", c.tool_offset_mm);
        let s = samples[4];
        assert!((c.to_world(s.robot) - c.tool(&s.body_r, &s.body_t)).norm() < 1e-3);
    }

    #[test]
    fn follow_holds_distance_despite_calibration_bias() {
        let (r, t) = (rot(-20.0, 0.0), V3::new(100.0, -50.0, 0.0));
        let truth = cal(r, t);
        let biased = cal(r, t + V3::new(15.0, -10.0, 5.0)); // 19 mm wrong
        let (p, ws) = (FollowParams::default(), Workspace::default());
        let target = truth.to_world(V3::new(210.0, 30.0, 40.0));
        let run = |use_ir: bool| {
            let (mut robot, mut dir, mut drift) = (V3::new(200.0, -80.0, 60.0), V3::x(), Drift::default());
            for _ in 0..150 {
                // Ideal arm: settles on each command within a tick, so every tick is "still".
                if use_ir { drift.update(truth.to_world(robot), robot, &biased, p.drift_gain) }
                if let Some(c) = follow_step(target, robot, &drift, &biased, &mut dir, &p, &ws).command_robot { robot = c.into() }
            }
            ((truth.to_world(robot) - target).norm(), drift.0.norm())
        };
        let (held, drift) = run(true);
        assert!((held - p.distance_mm).abs() <= p.deadband_mm + 0.5, "held {held:.2} mm");
        assert!((drift - V3::new(15.0, -10.0, 5.0).norm()).abs() < 0.5, "drift {drift:.2} mm");
        // Without IR the same biased calibration holds the wrong distance.
        let (open, _) = run(false);
        assert!((open - p.distance_mm).abs() > 5.0, "open loop {open:.2} mm");
    }

    #[test]
    fn commands_stay_inside_the_workspace() {
        let (id, ws) = (cal(Matrix3::identity(), V3::zeros()), Workspace::default());
        let p = FollowParams { max_step_mm: 1000.0, gain: 1.0, ..Default::default() };
        let mut dir = V3::x();
        // Target beside the base: the hold point falls inside r_min.
        let s = follow_step(V3::new(20.0, 0.0, 200.0), V3::new(200.0, 0.0, 50.0), &Drift::default(), &id, &mut dir, &p, &ws);
        let c = V3::from(s.command_robot.unwrap());
        assert!(s.clamped);
        assert!(c.x.hypot(c.y) >= ws.r_min_mm - 1e-9 && c.z <= ws.z_max_mm + 1e-9);
    }
}
