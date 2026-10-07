//! Robot arm integration: one `Arm` trait (Dobot Magician over USB serial,
//! plus a simulator for development), the IR-feedback follow law, and the
//! arm <-> IR world calibration fit. Sync and pure: the server owns threads,
//! timing and persistence.
//!
//! Frames: "robot" = the arm's own base frame (mm, Dobot: x forward, y left,
//! z up). "world" = the IR tracker's frame (mm). `ArmModel` maps between
//! and carries the 9 LEDs on their links.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use nalgebra::{Matrix3, UnitQuaternion, Vector3};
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
/// run without hardware. Not a dynamics model. Reports Magician joints for
/// its xyz, with the controller's tool at the suction-cup offset like a
/// stock Magician, so the pen-vs-controller conversion is exercised.
pub struct SimArm { pos: V3, goal: V3, at: Instant, speed_mm_s: f64 }

const SIM_HOME: [f64; 3] = [200.0, 0.0, 50.0];
/// Stock suction cup: 59.7 mm ahead of the wrist (GetPose at J 0/45/45 = 259.1, 0, -8.5).
pub const SIM_TOOL: [f64; 3] = [59.7, 0.0, 0.0];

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
        let j = joints_for(p, SIM_TOOL.into()).ok_or_else(|| anyhow!("sim: {p:?} out of reach"))?;
        Ok(ArmPose { xyz: p.into(), joints: [j[0], j[1], j[2], 0.0] })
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

// ------------------------------------------------------- kinematics + LEDs

/// Joint angles, degrees, as GetPose reports them: J1 base yaw, J2 rear arm
/// from vertical, J3 forearm below horizontal (the parallelogram keeps the
/// wrist level, so there is no J4 in the chain).
pub type Joints = [f64; 3];

/// Rear arm and forearm, mm (docs/dobot/kin.json pivots: 135.00 / 147.00).
pub const L1: f64 = 135.0;
pub const L2: f64 = 147.0;

pub fn rz(deg: f64) -> Matrix3<f64> { let (s, c) = deg.to_radians().sin_cos(); Matrix3::new(c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0) }
fn ry(deg: f64) -> Matrix3<f64> { let (s, c) = deg.to_radians().sin_cos(); Matrix3::new(c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c) }

/// Elbow and wrist in the J1-yawed frame, origin at the J2 pivot (on the J1 axis).
pub fn elbow(j: Joints) -> V3 { let (s, c) = j[1].to_radians().sin_cos(); V3::new(L1 * s, 0.0, L1 * c) }
pub fn wrist(j: Joints) -> V3 { let (s, c) = j[2].to_radians().sin_cos(); elbow(j) + V3::new(L2 * c, 0.0, -L2 * s) }

/// Robot-frame position of a point fixed at `off` from the wrist (the static
/// wrist only yaws with J1): the tool point GetPose reports, or the pen.
pub fn dobot_xyz(j: Joints, off: V3) -> V3 { rz(j[0]) * (wrist(j) + off) }

/// Inverse of `dobot_xyz`, elbow up. None = out of reach.
pub fn joints_for(p: V3, off: V3) -> Option<Joints> {
    let r2 = p.x * p.x + p.y * p.y - off.y * off.y;
    if r2 < 0.0 { return None }
    let j1 = p.y.atan2(p.x) - off.y.atan2(r2.sqrt());
    let (wx, wz) = (r2.sqrt() - off.x, p.z - off.z);
    let d = wx.hypot(wz);
    let c = (L1 * L1 + d * d - L2 * L2) / (2.0 * L1 * d);
    if !(-1.0..=1.0).contains(&c) { return None }
    let j2 = wx.atan2(wz) - c.acos();
    let e = elbow([0.0, j2.to_degrees(), 0.0]);
    let j3 = -(wz - e.z).atan2(wx - e.x);
    Some([j1.to_degrees(), j2.to_degrees(), j3.to_degrees()])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Link { Base, Upper, Fore, Tool }

/// One IR LED and where it sits on its link. Link frames: Base = robot
/// frame; Upper = rear arm (rotates J1, then J2 about y, about the J2 pivot);
/// Fore = forearm (J1, then J3 about the elbow); Tool = J1-yawed frame at
/// the wrist (static wrist).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Led { pub name: String, pub link: Link, pub local_mm: [f64; 3] }

impl Led {
    pub fn robot(&self, j: Joints) -> V3 {
        let l = V3::from(self.local_mm);
        match self.link {
            Link::Base => l,
            Link::Upper => rz(j[0]) * ry(j[1]) * l,
            Link::Fore => rz(j[0]) * (elbow(j) + ry(j[2]) * l),
            Link::Tool => rz(j[0]) * (wrist(j) + l),
        }
    }
    /// The link-frame point that lands on robot-frame `p` at joints `j`.
    fn local_from(&self, j: Joints, p: V3) -> V3 {
        match self.link {
            Link::Base => p,
            Link::Upper => ry(-j[1]) * rz(-j[0]) * p,
            Link::Fore => ry(-j[2]) * (rz(-j[0]) * p - elbow(j)),
            Link::Tool => rz(-j[0]) * p - wrist(j),
        }
    }
}

/// Dobot STEP model frame (mm, z down, J1 axis x=69.03 y=69.0, J2 pivot
/// z=-87) -> robot frame.
pub fn cad_to_robot(p: [f64; 3]) -> V3 { V3::new(-(p[1] - 69.0), -(p[0] - 69.03), -(p[2] + 87.0)) }
/// The joints the STEP model is drawn at.
pub const CAD_JOINTS: Joints = [0.0, 50.0596, 26.7417];

/// One configured LED on the base or a link, at its nominal position in the
/// STEP model frame (where the holder is modelled). Calibration solves the
/// real position; this is only the starting guess.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedSpec { pub name: String, pub link: Link, pub cad_mm: [f64; 3] }

/// docs/dobot/led_nominal.json: B1-B3 on the base rim, the first upper-arm
/// and forearm holders. Link holders are not final: any count per link.
pub fn default_leds() -> Vec<LedSpec> {
    let s = |name: &str, link, cad_mm| LedSpec { name: name.into(), link, cad_mm };
    vec![
        s("B1", Link::Base, [158.7, 103.0, -12.1]), s("B2", Link::Base, [151.17, -13.17, -12.1]), s("B3", Link::Base, [15.0, -20.7, -12.1]),
        s("U1", Link::Upper, [109.1, 39.42, -140.46]), s("U2", Link::Upper, [109.1, 4.92, -169.35]),
        s("F1", Link::Fore, [104.1, -79.01, -175.32]), s("F2", Link::Fore, [104.1, -136.16, -146.52]),
    ]
}

/// The pen's rigid 4-LED marker (docs/dobot/UPDATE-1.md), marker frame: z up
/// the pen, origin on the pen axis at the marker's bottom face, LED tips
/// ~16 mm up. All six pairwise distances differ, so the shape alone says
/// which LED is which.
pub const TOOL_MARKER: [(&str, [f64; 3]); 4] = [("T1", [34.0, 0.0, 16.0]), ("T2", [17.94, 32.36, 16.0]), ("T3", [-32.89, 11.97, 16.0]), ("T4", [-16.22, -33.26, 16.0])];
/// Guess for the marker origin in the tool frame (the clip is placed by
/// hand; calibration solves it): pen axis 61 mm ahead of the wrist.
const MARKER_ORIGIN: [f64; 3] = [61.0, 0.0, -56.0];
/// Guess for the controller's tool point (Dobot pen end effector X = 61);
/// calibration replaces it with the offset the controller actually uses.
const NOMINAL_PEN: [f64; 3] = [61.0, 0.0, 0.0];

/// The arm as the IR rig sees it: robot base frame in world (world = r *
/// robot + t, mm), the configured LEDs on their links and the pen marker.
/// `nominal` is the CAD guess; `calibrate` replaces every number in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmModel {
    pub r: [[f64; 3]; 3],
    pub t: [f64; 3],
    pub leds: Vec<Led>,
    /// The pen tip in the tool frame: the controller's tool point (what
    /// GetPose xyz reports, so set its end effector to the pen).
    pub pen_mm: [f64; 3],
    /// Calibration residual |model LED - observed LED| over every stop: the
    /// IR system's accuracy measured against the arm. 0 for `nominal`.
    pub rms_mm: f64,
    pub max_mm: f64,
    /// Calibration stops used.
    pub points: usize,
    /// Per LED (same order as `leds`); None = never observed.
    pub led_rms_mm: Vec<Option<f64>>,
}

fn mat(r: &Matrix3<f64>) -> [[f64; 3]; 3] { [[r[(0, 0)], r[(0, 1)], r[(0, 2)]], [r[(1, 0)], r[(1, 1)], r[(1, 2)]], [r[(2, 0)], r[(2, 1)], r[(2, 2)]]] }

impl ArmModel {
    /// Configured LEDs (CAD frame, converted to their link frames at the
    /// model's pose) plus the pen marker at its guessed mount.
    pub fn nominal(r: Matrix3<f64>, t: V3, specs: &[LedSpec]) -> Self {
        let mut leds: Vec<Led> = specs.iter().map(|s| {
            let l = Led { name: s.name.clone(), link: s.link, local_mm: [0.0; 3] };
            Led { local_mm: l.local_from(CAD_JOINTS, cad_to_robot(s.cad_mm)).into(), ..l }
        }).collect();
        leds.extend(TOOL_MARKER.iter().map(|(n, p)| Led { name: (*n).into(), link: Link::Tool, local_mm: (V3::from(MARKER_ORIGIN) + V3::from(*p)).into() }));
        let n = leds.len();
        Self { r: mat(&r), t: t.into(), leds, pen_mm: NOMINAL_PEN, rms_mm: 0.0, max_mm: 0.0, points: 0, led_rms_mm: vec![None; n] }
    }
    /// Same LEDs (names and links) as `specs` + the marker: a calibration
    /// from another layout is useless.
    pub fn layout_matches(&self, specs: &[LedSpec]) -> bool {
        let want = Self::nominal(Matrix3::identity(), V3::zeros(), specs);
        self.leds.len() == want.leds.len() && self.leds.iter().zip(&want.leds).all(|(a, b)| a.name == b.name && a.link == b.link)
    }
    pub fn rot(&self) -> Matrix3<f64> { Matrix3::from_fn(|i, j| self.r[i][j]) }
    pub fn to_world(&self, robot: V3) -> V3 { self.rot() * robot + V3::from(self.t) }
    pub fn to_robot(&self, world: V3) -> V3 { self.rot().transpose() * (world - V3::from(self.t)) }
    pub fn led_world(&self, i: usize, j: Joints) -> V3 { self.to_world(self.leds[i].robot(j)) }
    /// The pen tip, tool frame.
    pub fn pen_offset(&self) -> V3 { V3::from(self.pen_mm) }
    pub fn pen_robot(&self, j: Joints) -> V3 { dobot_xyz(j, self.pen_offset()) }
    pub fn pen_world(&self, j: Joints) -> V3 { self.to_world(self.pen_robot(j)) }
    /// Table under the J1 axis, shoulder, elbow, wrist, pen: world, for drawing.
    pub fn skeleton(&self, j: Joints) -> Vec<[f64; 3]> {
        let y = rz(j[0]);
        [V3::new(0.0, 0.0, TABLE_Z_MM), V3::zeros(), y * elbow(j), y * wrist(j), self.pen_robot(j)].iter().map(|p| self.to_world(*p).into()).collect()
    }
    /// The controller's xyz that puts the pen at `pen` (robot frame). The
    /// controller's own tool offset is read off its current pose (reported
    /// xyz vs reported joints), so whatever end effector it is configured
    /// for, the pen lands where asked.
    pub fn command_xyz(&self, pen: V3, pose: &ArmPose) -> Option<V3> {
        let j = [pose.joints[0], pose.joints[1], pose.joints[2]];
        let own = rz(-j[0]) * V3::from(pose.xyz) - wrist(j);
        joints_for(pen, self.pen_offset()).map(|t| dobot_xyz(t, own))
    }
    /// Robot base frame from the B1-B3 triangle (registered constellation).
    pub fn register_base(&self, pts: &[V3]) -> Option<Self> {
        let base: Vec<V3> = self.leds.iter().filter(|l| l.link == Link::Base).map(|l| V3::from(l.local_mm)).collect();
        let tagged: Vec<(u64, V3)> = pts.iter().enumerate().map(|(i, p)| (i as u64, *p)).collect();
        let (assign, r, t, _) = crate::tracking::match_constellation(&base, &tagged, &[], 8.0, 5.0)?;
        if assign.iter().any(|a| a.is_none()) { return None }
        Some(Self { r: mat(&r), t: t.into(), ..self.clone() })
    }
    /// The pen marker as a registered rigid body: per LED the point seen as
    /// it (tool LEDs only) and the tool frame in world (world = r * tool + t).
    /// Needs 3 of the 4 LEDs; identity from the marker's shape alone.
    pub fn tool_pose(&self, pts: &[V3]) -> Option<(Vec<Option<usize>>, Matrix3<f64>, V3)> {
        let idx: Vec<usize> = (0..self.leds.len()).filter(|&i| self.leds[i].link == Link::Tool).collect();
        if idx.len() < 3 || pts.len() < 3 { return None }
        let model: Vec<V3> = idx.iter().map(|&i| V3::from(self.leds[i].local_mm)).collect();
        let tagged: Vec<(u64, V3)> = pts.iter().enumerate().map(|(i, p)| (i as u64, *p)).collect();
        let (a, r, t, _) = crate::tracking::match_constellation(&model, &tagged, &[], 5.0, 3.0)?;
        let mut assign = vec![None; self.leds.len()];
        for (k, &i) in idx.iter().enumerate() { assign[i] = a[k] }
        Some((assign, r, t))
    }
}

/// Table height in the robot frame (model: table z = +51, J2 pivot z = -87, z down).
pub const TABLE_Z_MM: f64 = -138.0;

/// Gate for "this dot is that LED", mm.
const LED_GATE_MM: f64 = 20.0;

/// Which point is which LED at joints `j`: the pen marker by its shape
/// (`tool`, from `tool_pose`) when it was found, every other LED unique,
/// nearest first, within `gate`.
fn label(m: &ArmModel, j: Joints, pts: &[V3], gate: f64, tool: Option<&Vec<Option<usize>>>) -> Vec<Option<usize>> {
    let skip_tool = tool.is_some();
    let mut pairs: Vec<(f64, usize, usize)> = (0..m.leds.len()).filter(|&i| !(skip_tool && m.leds[i].link == Link::Tool))
        .flat_map(|i| { let p = m.led_world(i, j); pts.iter().enumerate().map(move |(k, q)| ((p - q).norm(), i, k)) })
        .filter(|(d, _, _)| *d < gate).collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut assign = tool.cloned().unwrap_or_else(|| vec![None; m.leds.len()]);
    let mut used = vec![false; pts.len()];
    for k in assign.iter().flatten() { used[*k] = true }
    for (_, i, k) in pairs { if assign[i].is_none() && !used[k] { assign[i] = Some(k); used[k] = true } }
    assign
}

/// Arm pose from IR alone.
#[derive(Debug, Clone, Serialize)]
pub struct IrFit {
    pub joints: Joints,
    /// Per LED: index of the point seen as it.
    pub assign: Vec<Option<usize>>,
    /// Per LED: |model - seen|, mm.
    pub led_err_mm: Vec<Option<f64>>,
    /// Over the moving LEDs used for the fit.
    pub rms_mm: f64,
    /// The pen tip from the marker's own 6-DoF pose (no joints involved),
    /// world mm. None = fewer than 3 marker LEDs seen.
    pub pen_world: Option<[f64; 3]>,
}

/// J1-J3 by least squares of the model's moving LEDs against the seen points
/// (base frame and LED offsets fixed, from calibration). The pen marker is
/// identified by its shape; every other LED is the dot nearest where the
/// model puts it, so track ids, dropouts and stray dots don't matter. Seeds,
/// first that fits: `prior`; the marker's pose -> pen tip -> IK (marker +
/// base alone give the arm); a coarse 5-degree sweep (marker hidden).
pub fn ir_joints(m: &ArmModel, pts: &[V3], prior: Option<Joints>) -> Option<IrFit> {
    // Fewer than 2 points can't place a link: skip the sweep (tracking off).
    if pts.len() < 2 { return None }
    let moving: Vec<usize> = (0..m.leds.len()).filter(|&i| m.leds[i].link != Link::Base).collect();
    let tool = m.tool_pose(pts);
    let tool_assign = tool.as_ref().map(|t| &t.0);
    let pen_world = tool.as_ref().map(|(_, r, t)| r * m.pen_offset() + t);
    let refine = |mut j: Joints| -> Option<(Joints, Vec<Option<usize>>, f64)> {
        for _ in 0..30 {
            let assign = label(m, j, pts, LED_GATE_MM * 2.0, tool_assign);
            let obs: Vec<(usize, V3)> = moving.iter().filter_map(|&i| assign[i].map(|k| (i, pts[k]))).collect();
            if obs.len() < 2 { return None }
            let res = |j: Joints| obs.iter().flat_map(|(i, p)| { let e = m.led_world(*i, j) - p; [e.x, e.y, e.z] }).collect::<Vec<f64>>();
            let r0 = res(j);
            // Gauss-Newton, numeric Jacobian (3 columns).
            let cols: Vec<Vec<f64>> = (0..3).map(|k| { let mut jj = j; jj[k] += 1e-4; res(jj).iter().zip(&r0).map(|(a, b)| (a - b) / 1e-4).collect() }).collect();
            let h = Matrix3::from_fn(|a, b| cols[a].iter().zip(&cols[b]).map(|(x, y)| x * y).sum::<f64>() + if a == b { 1e-9 } else { 0.0 });
            let g = V3::from_fn(|a, _| cols[a].iter().zip(&r0).map(|(x, y)| x * y).sum::<f64>());
            let step = h.try_inverse()? * -g;
            for k in 0..3 { j[k] += step[k].clamp(-10.0, 10.0) }
            if step.norm() < 1e-7 { break }
        }
        let assign = label(m, j, pts, LED_GATE_MM, tool_assign);
        let errs: Vec<f64> = moving.iter().filter_map(|&i| assign[i].map(|k| (m.led_world(i, j) - pts[k]).norm())).collect();
        if errs.len() < 2 { return None }
        Some((j, assign, (errs.iter().map(|e| e * e).sum::<f64>() / errs.len() as f64).sqrt()))
    };
    let coarse = || {
        // Sum of clipped squared distances: a missing LED or a stray dot costs a bounded amount.
        let cost = |j: Joints| moving.iter().map(|&i| { let p = m.led_world(i, j); pts.iter().map(|q| (p - q).norm_squared()).fold(1600.0, f64::min) }).sum::<f64>();
        let mut best = ([0.0; 3], f64::INFINITY);
        for a in (-27..=27).map(|k| k as f64 * 5.0) { for b in (-2..=18).map(|k| k as f64 * 5.0) { for c in (-4..=18).map(|k| k as f64 * 5.0) {
            let v = cost([a, b, c]);
            if v < best.1 { best = ([a, b, c], v) }
        } } }
        best.0
    };
    // A prior that still explains the LEDs within the gate wins; the sweep
    // (~26k poses) only runs without one or after a jump (lost / re-acquired).
    let fits = |f: &(Joints, Vec<Option<usize>>, f64)| f.2 < LED_GATE_MM / 2.0;
    let seed = pen_world.and_then(|p| joints_for(m.to_robot(p), m.pen_offset()));
    // The marker seed is absolute (its shape, not the chain), so it is taken
    // even when the LEDs fit loosely (uncalibrated mounts). Marker hidden: a
    // loose prior beats a sweep; the ~26k-pose sweep only runs when nothing
    // near the prior fits (lost / re-acquired).
    let from_prior = prior.and_then(|p| refine(p));
    let fit = from_prior.clone().filter(fits)
        .or_else(|| seed.and_then(|s| refine(s)))
        .or_else(|| from_prior.filter(|f| f.2 < LED_GATE_MM))
        .or_else(|| refine(coarse()))?;
    let led_err_mm = (0..m.leds.len()).map(|i| fit.1[i].map(|k| (m.led_world(i, fit.0) - pts[k]).norm())).collect();
    Some(IrFit { joints: fit.0, assign: fit.1, led_err_mm, rms_mm: fit.2, pen_world: pen_world.map(Into::into) })
}

/// One calibration stop: the joints and tool xyz the arm reported, and every
/// frame of unlabelled IR points seen while it held still there.
#[derive(Debug, Clone)]
pub struct CalStop { pub joints: Joints, pub xyz: [f64; 3], pub frames: Vec<Vec<V3>> }

/// Solve the base transform, every LED offset and the pen tip from stops, starting at
/// `guess` (nominal is fine: the base comes from the B1-B3 triangle, the
/// rest from alternating least squares). Points are labelled against the
/// current model, then the fit re-labels with its own result.
pub fn calibrate(guess: &ArmModel, stops: &[CalStop]) -> Result<ArmModel> {
    // Base: registered on every frame; the transform most frames agree with
    // (within 5 mm) wins, so a decoy triangle formed by three other LEDs in
    // one frame can't anchor the solve.
    let bases: Vec<ArmModel> = stops.iter().flat_map(|s| s.frames.iter()).filter_map(|f| guess.register_base(f)).collect();
    let near = |a: &ArmModel| bases.iter().filter(|b| (V3::from(a.t) - V3::from(b.t)).norm() < 5.0).count();
    let mut m = bases.iter().max_by_key(|a| near(a)).cloned()
        .ok_or_else(|| anyhow!("calibration: the base triangle B1-B3 was never seen ({} stops, {} frames)", stops.len(), stops.iter().map(|s| s.frames.len()).sum::<usize>()))?;
    let n = m.leds.len();
    let mut obs: Vec<(usize, usize, V3)> = Vec::new(); // (stop, led, mean world point)
    for (round, gate) in [40.0, LED_GATE_MM, LED_GATE_MM].into_iter().enumerate() {
        obs.clear();
        for (s, stop) in stops.iter().enumerate() {
            let mut sum = vec![(V3::zeros(), 0usize); n];
            for f in &stop.frames {
                let tool = m.tool_pose(f).map(|t| t.0);
                for (i, a) in label(&m, stop.joints, f, gate, tool.as_ref()).into_iter().enumerate() {
                    if let Some(k) = a { sum[i].0 += f[k]; sum[i].1 += 1 }
                }
            }
            // An LED counts at a stop only if seen in at least a third of its frames.
            for (i, (p, c)) in sum.into_iter().enumerate() { if c > 0 && c * 3 >= stop.frames.len() { obs.push((s, i, p / c as f64)) } }
        }
        let moving_stops = stops.iter().enumerate().filter(|(s, _)| obs.iter().filter(|o| o.0 == *s && m.leds[o.1].link != Link::Base).count() >= 2).count();
        if moving_stops < 4 { bail!("calibration needs at least 4 stops with 2+ arm LEDs seen, got {moving_stops} (round {round})") }
        // Alternate: offsets given the base frame (closed form: each link
        // transform is rigid, so the least-squares offset is a mean), then
        // the base frame given the offsets (Kabsch).
        for _ in 0..20000 {
            let (r, t) = (m.rot(), V3::from(m.t));
            let mut acc = vec![(V3::zeros(), 0usize); n];
            for &(s, i, p) in &obs { acc[i].0 += m.leds[i].local_from(stops[s].joints, r.transpose() * (p - t)); acc[i].1 += 1 }
            let mut moved = 0.0f64;
            for (i, (sum, c)) in acc.into_iter().enumerate() {
                if c == 0 { continue }
                let next = sum / c as f64;
                moved = moved.max((next - V3::from(m.leds[i].local_mm)).norm());
                m.leds[i].local_mm = next.into();
            }
            let model: Vec<V3> = obs.iter().map(|&(s, i, _)| m.leds[i].robot(stops[s].joints)).collect();
            let world: Vec<V3> = obs.iter().map(|o| o.2).collect();
            let (r, t, _) = crate::tracking::kabsch(&model, &world);
            moved = moved.max((t - V3::from(m.t)).norm()).max((r - m.rot()).norm() * 1000.0);
            m.r = mat(&r); m.t = t.into();
            if moved < 1e-9 { break }
        }
    }
    // The pen tip is the controller's tool point: its offset from the wrist,
    // read off every stop (reported xyz vs reported joints).
    m.pen_mm = (stops.iter().map(|s| rz(-s.joints[0]) * V3::from(s.xyz) - wrist(s.joints)).sum::<V3>() / stops.len() as f64).into();
    let res: Vec<(usize, f64)> = obs.iter().map(|&(s, i, p)| (i, (m.led_world(i, stops[s].joints) - p).norm())).collect();
    m.rms_mm = (res.iter().map(|r| r.1 * r.1).sum::<f64>() / res.len() as f64).sqrt();
    m.max_mm = res.iter().map(|r| r.1).fold(0.0, f64::max);
    m.points = stops.len();
    m.led_rms_mm = (0..n).map(|i| {
        let e: Vec<f64> = res.iter().filter(|r| r.0 == i).map(|r| r.1).collect();
        (!e.is_empty()).then(|| (e.iter().map(|x| x * x).sum::<f64>() / e.len() as f64).sqrt())
    }).collect();
    Ok(m)
}

/// 12 calibration stops for the pen spread through the workspace (3 yaws x
/// 2 radii x 2 heights), all inside `ws` so the arm never faults on a limit.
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

// --------------------------------------------------------- simulated LEDs

/// Tiny deterministic RNG (xorshift64*): sim noise and tests, no new crate.
#[derive(Debug, Clone)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller).
    pub fn gauss(&mut self) -> f64 { (-2.0 * self.next().max(1e-12).ln()).sqrt() * (std::f64::consts::TAU * self.next()).cos() }
}

/// The LEDs as the IR rig would report them for a `SimArm`: a "true" arm
/// (link LEDs moved a few mm, the pen marker turned up to 60 degrees about
/// the pen and shifted ~10 mm as a rigid body, base placed and turned in
/// the world, pen tip = the sim controller's tool point), plus per-axis
/// noise and random dropouts, in a shuffled order with no ids, like real tracks.
pub struct SimLeds { pub truth: ArmModel, rng: Rng, noise_mm: f64, dropout: f64 }

impl SimLeds {
    pub fn new(seed: u64, noise_mm: f64, dropout: f64, specs: &[LedSpec]) -> Self {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let r = UnitQuaternion::from_euler_angles(0.02, -0.015, 0.45).to_rotation_matrix().into_inner();
        let mut truth = ArmModel::nominal(r, V3::new(420.0, -260.0, -TABLE_Z_MM), specs);
        let turn = rz(60.0 * (2.0 * rng.next() - 1.0));
        let shift = V3::from_fn(|_, _| 10.0 * (2.0 * rng.next() - 1.0));
        for l in &mut truth.leds {
            if l.link == Link::Tool {
                l.local_mm = (V3::from(MARKER_ORIGIN) + shift + turn * (V3::from(l.local_mm) - V3::from(MARKER_ORIGIN))).into();
                continue;
            }
            let s = if l.link == Link::Base { 2.0 } else { 4.0 };
            for v in &mut l.local_mm { *v += s * (2.0 * rng.next() - 1.0) }
        }
        truth.pen_mm = SIM_TOOL;
        Self { truth, rng, noise_mm, dropout }
    }
    pub fn render(&mut self, j: Joints) -> Vec<(usize, V3)> {
        let mut out = Vec::new();
        for i in 0..self.truth.leds.len() {
            if self.rng.next() < self.dropout { continue }
            let n = V3::new(self.rng.gauss(), self.rng.gauss(), self.rng.gauss()) * self.noise_mm;
            out.push((i, self.truth.led_world(i, j) + n));
        }
        for k in (1..out.len()).rev() { out.swap(k, (self.rng.next() * (k + 1) as f64) as usize % (k + 1)) }
        out
    }
}

// -------------------------------------------------------------------- follow

/// Reachable region for the pen, robot frame. Defaults are conservative
/// Magician limits; widen per arm after checking the real envelope. The
/// no-go zone is the printed base rim: within `no_go_r_mm` of the J1 axis
/// the pen never goes below `no_go_z_mm`, whatever the other limits say.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace { pub r_min_mm: f64, pub r_max_mm: f64, pub z_min_mm: f64, pub z_max_mm: f64, pub yaw_max_deg: f64, pub no_go_r_mm: f64, pub no_go_z_mm: f64 }

impl Default for Workspace {
    fn default() -> Self {
        Self { r_min_mm: 150.0, r_max_mm: 300.0, z_min_mm: -30.0, z_max_mm: 130.0, yaw_max_deg: 90.0, no_go_r_mm: 120.0, no_go_z_mm: TABLE_Z_MM + 55.0 }
    }
}

impl Workspace {
    /// ponytail: clamps the target, not the path; PTP (MOVJ) and CP paths
    /// between two allowed points can still dip. Fine while both ends are
    /// outside the rim radius or above rim height (the defaults); a path
    /// check is the upgrade if the floor is ever opened up near the base.
    pub fn clamp(&self, p: V3) -> V3 {
        let yaw = p.y.atan2(p.x).clamp(-self.yaw_max_deg.to_radians(), self.yaw_max_deg.to_radians());
        let r = p.x.hypot(p.y).clamp(self.r_min_mm, self.r_max_mm);
        let mut z = p.z.clamp(self.z_min_mm, self.z_max_mm);
        if r <= self.no_go_r_mm { z = z.max(self.no_go_z_mm) }
        V3::new(r * yaw.cos(), r * yaw.sin(), z)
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
    pub fn update(&mut self, ee_ir: V3, robot_xyz: V3, cal: &ArmModel, gain: f64) {
        self.0 += (ee_ir - cal.to_world(robot_xyz) - self.0) * gain.clamp(0.0, 1.0);
    }
}

/// One control tick on the pen (robot frame: where the reported joints put
/// it). Goal: the pen on the ray from the target through the pen,
/// `distance_mm` out. `dir` carries the last direction across ticks where
/// pen and target coincide. The command is a pen position; the caller turns
/// it into the controller's xyz (`ArmModel::command_xyz`).
pub fn follow_step(target: V3, robot_xyz: V3, drift: &Drift, cal: &ArmModel, dir: &mut V3, p: &FollowParams, ws: &Workspace) -> FollowStep {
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

    fn frame(r: Matrix3<f64>, t: V3) -> ArmModel { ArmModel::nominal(r, t, &default_leds()) }

    /// Joint sets spread over the Magician's envelope, off the coarse
    /// search's 5-degree grid so the refinement has to do the work.
    fn poses() -> Vec<Joints> {
        let mut out = Vec::new();
        for j1 in [-61.3, -18.7, 16.2, 53.9] { for j2 in [1.7, 26.4, 48.1] { for j3 in [-6.2, 21.3, 43.8] { out.push([j1, j2, j3]) } } }
        out
    }

    #[test]
    fn kinematics_match_the_magician() {
        // GetPose at J = (0, 45, 45) with the suction cup reads (259.1, 0, -8.5): wrist + 59.7 mm.
        let p = dobot_xyz([0.0, 45.0, 45.0], V3::new(59.7, 0.0, 0.0));
        assert!((p - V3::new(259.1, 0.0, -8.5)).norm() < 0.1, "{p}");
        // The CAD model's pose: J2 = 50.06 deg from vertical, J3 = 26.74 deg below horizontal,
        // and every nominal LED lands back on its CAD position (led_nominal.json, robot frame).
        let j = [0.0, 50.0596, 26.7417];
        let cad = [("U1", [29.581, -40.07, 53.46]), ("U2", [64.081, -40.07, 82.35]), ("F2", [205.161, -35.07, 59.52])];
        let m = frame(Matrix3::identity(), V3::zeros());
        for (name, want) in cad {
            let i = m.leds.iter().position(|l| l.name == name).unwrap();
            assert!((m.leds[i].robot(j) - V3::from(want)).norm() < 0.05, "{name}: {} vs {want:?}", m.leds[i].robot(j));
        }
        // IK inverts FK (elbow up) for any offset.
        for j in poses() {
            let off = V3::new(61.0, -8.0, -30.0);
            let back = joints_for(rz(j[0]) * (wrist(j) + off), off).unwrap();
            assert!((0..3).all(|k| (back[k] - j[k]).abs() < 1e-6), "{j:?} -> {back:?}");
        }
    }

    /// (a) IR alone recovers the joints from the moving LEDs (4 link + 4 pen
    /// marker), and from the pen marker alone (no link holders configured).
    #[test]
    fn joints_from_leds() {
        check_joints_from_leds(&default_leds(), 8);
        let base_only: Vec<LedSpec> = default_leds().into_iter().filter(|l| l.link == Link::Base).collect();
        check_joints_from_leds(&base_only, 4);
    }

    fn check_joints_from_leds(specs: &[LedSpec], n_moving: usize) {
        let m = ArmModel::nominal(rot(30.0, 3.0), V3::new(-300.0, 120.0, 40.0), specs);
        let moving: Vec<usize> = (0..m.leds.len()).filter(|&i| m.leds[i].link != Link::Base).collect();
        assert_eq!(moving.len(), n_moving);
        let mut noise = Rng(7);
        let (mut worst_exact, mut sq, mut worst_noisy, mut n) = (0.0f64, 0.0, 0.0f64, 0.0);
        for j in poses() {
            let truth: Vec<V3> = moving.iter().map(|&i| m.led_world(i, j)).collect();
            // No prior: the coarse search has to find the arm on its own.
            let fit = ir_joints(&m, &truth, None).expect("exact fit");
            worst_exact = (0..3).map(|k| (fit.joints[k] - j[k]).abs()).fold(worst_exact, f64::max);
            for _ in 0..10 {
                let noisy: Vec<V3> = truth.iter().map(|p| p + V3::new(noise.gauss(), noise.gauss(), noise.gauss())).collect();
                let fit = ir_joints(&m, &noisy, Some(j)).expect("noisy fit");
                for k in 0..3 { let e = fit.joints[k] - j[k]; sq += e * e; n += 1.0; worst_noisy = worst_noisy.max(e.abs()) }
            }
        }
        let rms = (sq / n).sqrt();
        eprintln!("IK from {n_moving} moving LEDs: exact worst {worst_exact:.2e} deg; 1 mm noise rms {rms:.2} deg, worst {worst_noisy:.2} deg");
        assert!(worst_exact < 0.5, "noise-free worst {worst_exact} deg");
        assert!(rms < 0.6 && worst_noisy < 2.0, "1 mm noise: rms {rms:.2}, worst {worst_noisy:.2} deg");
    }

    /// (a') With a second marker cluttering the scene and LEDs dropping out,
    /// identity still comes from the chain, not from track ids.
    #[test]
    fn joints_from_leds_with_dropouts_and_a_stray_dot() {
        let m = frame(rot(-15.0, 0.0), V3::new(80.0, -40.0, 0.0));
        let j = [25.0, 30.0, 10.0];
        let mut pts: Vec<V3> = (0..m.leds.len()).filter(|&i| !matches!(m.leds[i].name.as_str(), "U1" | "F2" | "B2")).map(|i| m.led_world(i, j)).collect();
        pts.push(m.to_world(V3::new(250.0, 90.0, 30.0)));
        let fit = ir_joints(&m, &pts, None).unwrap();
        assert!((0..3).all(|k| (fit.joints[k] - j[k]).abs() < 0.01), "{:?}", fit.joints);
        // B1, B3, U2, F1, T1-T4 labelled; the stray dot (last point) is nobody's.
        assert_eq!(fit.assign.iter().filter(|a| a.is_some()).count(), 8);
        assert!(!fit.assign.contains(&Some(pts.len() - 1)));
    }

    /// The pen marker is a rigid body: its 4 LEDs are told apart by shape
    /// alone (any order, one missing, a stray dot), and the pen tip follows
    /// from its pose without any joints.
    #[test]
    fn pen_marker_identity_and_tip() {
        let m = frame(rot(10.0, 2.0), V3::new(50.0, 20.0, 0.0));
        let j = [-35.0, 22.0, 31.0];
        let tool: Vec<usize> = (0..m.leds.len()).filter(|&i| m.leds[i].link == Link::Tool).collect();
        assert_eq!(tool.iter().map(|&i| m.leds[i].name.as_str()).collect::<Vec<_>>(), ["T1", "T2", "T3", "T4"]);
        // T3 hidden, reversed order, a stray dot 40 mm from the marker.
        let mut pts: Vec<V3> = tool.iter().rev().filter(|&&i| m.leds[i].name != "T3").map(|&i| m.led_world(i, j)).collect();
        pts.push(m.led_world(tool[0], j) + V3::new(0.0, 40.0, 0.0));
        let (assign, r, t) = m.tool_pose(&pts).expect("marker from 3 LEDs");
        for &i in &tool { assert_eq!(assign[i].map(|k| (m.led_world(i, j) - pts[k]).norm() < 1e-6), (m.leds[i].name != "T3").then_some(true), "{}", m.leds[i].name) }
        assert!((r * m.pen_offset() + t - m.pen_world(j)).norm() < 1e-6, "pen tip from the marker pose");
    }

    /// (b) Calibration recovers the base transform, every LED offset and the
    /// pen tip from a nominal guess (pen marker turned up to 60 degrees and
    /// shifted ~10 mm on the pen: its identity comes from its shape).
    #[test]
    fn calibration_recovers_offsets_and_base() {
        let mut sim = SimLeds::new(3, 0.0, 0.0, &default_leds());
        let truth = sim.truth.clone();
        let stops: Vec<CalStop> = calibration_grid(&Workspace::default()).iter().map(|&p| {
            let j = joints_for(V3::from(p), V3::new(59.7, 0.0, 0.0)).unwrap();
            CalStop { joints: j, xyz: p, frames: (0..5).map(|_| sim.render(j).into_iter().map(|(_, p)| p).collect()).collect() }
        }).collect();
        let fit = calibrate(&frame(Matrix3::identity(), V3::zeros()), &stops).unwrap();
        assert!((fit.pen_offset() - truth.pen_offset()).norm() < 1e-6, "pen tip {:?}", fit.pen_mm);
        assert!(fit.rms_mm < 1e-3, "rms {}", fit.rms_mm);
        assert!((fit.rot() - truth.rot()).norm() < 1e-5 && (V3::from(fit.t) - V3::from(truth.t)).norm() < 1e-3, "base {:?}", fit.t);
        for (a, b) in fit.leds.iter().zip(&truth.leds) {
            assert!((V3::from(a.local_mm) - V3::from(b.local_mm)).norm() < 1e-2, "{}: {:?} vs {:?}", a.name, a.local_mm, b.local_mm);
        }
        // With noise and dropouts: residual near the noise, offsets within a millimetre.
        let mut sim = SimLeds::new(3, 0.5, 0.1, &default_leds());
        let stops: Vec<CalStop> = stops.iter().map(|s| CalStop { joints: s.joints, xyz: s.xyz, frames: (0..16).map(|_| sim.render(s.joints).into_iter().map(|(_, p)| p).collect()).collect() }).collect();
        let fit = calibrate(&frame(Matrix3::identity(), V3::zeros()), &stops).unwrap();
        let worst = fit.leds.iter().zip(&truth.leds).map(|(a, b)| (V3::from(a.local_mm) - V3::from(b.local_mm)).norm()).fold(0.0, f64::max);
        eprintln!("calibration, 0.5 mm noise + 10% dropout: rms {:.3} mm, worst LED offset error {worst:.2} mm", fit.rms_mm);
        assert!(fit.rms_mm < 0.5 && worst < 1.0, "rms {} worst {worst}", fit.rms_mm);
        assert!(fit.led_rms_mm.iter().all(|r| r.is_some()), "every LED gets a residual");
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

    /// Follow holds the distance from the pen tip, and IR
    /// drift absorbs a biased base registration.
    #[test]
    fn follow_holds_distance_despite_calibration_bias() {
        let truth = frame(rot(-20.0, 0.0), V3::new(100.0, -50.0, 0.0));
        let mut biased = truth.clone();
        biased.t = (V3::from(truth.t) + V3::new(15.0, -10.0, 5.0)).into(); // 19 mm wrong
        let (p, ws) = (FollowParams::default(), Workspace::default());
        let target = truth.to_world(V3::new(210.0, 30.0, 40.0));
        let pen = |m: &ArmModel, robot: V3| m.pen_world(joints_for(robot, m.pen_offset()).unwrap());
        let run = |use_ir: bool| {
            let (mut robot, mut dir, mut drift) = (V3::new(200.0, -80.0, 60.0), V3::x(), Drift::default());
            for _ in 0..150 {
                // Ideal arm: settles on each command within a tick, so every tick is "still".
                if use_ir { drift.update(pen(&truth, robot), robot, &biased, p.drift_gain) }
                if let Some(c) = follow_step(target, robot, &drift, &biased, &mut dir, &p, &ws).command_robot { robot = c.into() }
            }
            ((pen(&truth, robot) - target).norm(), drift.0.norm())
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
        let (id, ws) = (frame(Matrix3::identity(), V3::zeros()), Workspace::default());
        let p = FollowParams { max_step_mm: 1000.0, gain: 1.0, ..Default::default() };
        let mut dir = V3::x();
        // Target beside the base: the hold point falls inside r_min.
        let s = follow_step(V3::new(20.0, 0.0, 200.0), V3::new(200.0, 0.0, 50.0), &Drift::default(), &id, &mut dir, &p, &ws);
        let c = V3::from(s.command_robot.unwrap());
        assert!(s.clamped);
        assert!(c.x.hypot(c.y) >= ws.r_min_mm - 1e-9 && c.z <= ws.z_max_mm + 1e-9);
    }

    /// (c) The printed base rim: never below rim height within its radius,
    /// whatever the radial limits are set to; outside the radius the floor
    /// is the normal z_min.
    #[test]
    fn no_go_zone_keeps_the_pen_off_the_base_rim() {
        // Limits opened up so only the zone stands between the pen and the rim.
        let ws = Workspace { r_min_mm: 60.0, z_min_mm: -130.0, ..Default::default() };
        let rim_z = ws.no_go_z_mm;
        for p in [V3::new(90.0, 20.0, -100.0), V3::new(0.0, 0.0, -200.0), V3::new(-50.0, 70.0, -30.0 + rim_z), V3::new(60.0, 0.0, rim_z - 0.1)] {
            let c = ws.clamp(p);
            assert!(c.x.hypot(c.y) > ws.no_go_r_mm || c.z >= rim_z - 1e-9, "{p} -> {c}: inside the rim zone below rim height");
        }
        // Outside the zone: only the workspace floor applies.
        for p in [V3::new(200.0, 0.0, -25.0), V3::new(200.0, 0.0, -120.0)] {
            assert!((ws.clamp(p) - p).norm() < 1e-9, "{p} moved");
        }
    }

    /// Three other LEDs can fit the base triangle in a single frame (seen
    /// live: 3 of 240 frames); calibration must not anchor on such a frame.
    /// Here the very first frame is only a decoy triangle 80 mm off.
    #[test]
    fn calibration_ignores_a_decoy_base_triangle() {
        let mut sim = SimLeds::new(3, 0.3, 0.05, &default_leds());
        let mut stops: Vec<CalStop> = calibration_grid(&Workspace::default()).iter().map(|&p| {
            let j = joints_for(V3::from(p), V3::from(SIM_TOOL)).unwrap();
            CalStop { joints: j, xyz: p, frames: (0..10).map(|_| sim.render(j).into_iter().map(|(_, p)| p).collect()).collect() }
        }).collect();
        let t = &sim.truth;
        let decoy: Vec<V3> = (0..3).map(|i| t.led_world(i, [0.0; 3]) + V3::new(80.0, 0.0, 0.0)).collect();
        stops[0].frames.insert(0, decoy);
        let fit = calibrate(&frame(Matrix3::identity(), V3::zeros()), &stops).unwrap();
        let off = (V3::from(fit.t) - V3::from(t.t)).norm();
        assert!(off < 1.0 && fit.rms_mm < 0.5, "base off by {off:.1} mm, rms {:.2}", fit.rms_mm);
    }
}
