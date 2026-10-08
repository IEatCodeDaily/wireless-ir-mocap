//! Robot arm integration: one `Arm` trait (Dobot Magician over USB serial,
//! plus a simulator for development), the IR-feedback follow law, and the
//! arm <-> IR world calibration fit. Sync and pure: the server owns threads,
//! timing and persistence.
//!
//! Frames: "robot" = the arm's own base frame (mm, Dobot: x forward, y left,
//! z up). "world" = the IR tracker's frame (mm). The tool point is the
//! controller's own (GetPose xyz); IR sees it through one tracked rigid body
//! on the end effector, and `Calibration` maps between the two.

use std::io::{BufRead, Read, Write};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
/// The arm trait's error type, for implementors outside this crate.
pub type ArmResult<T> = Result<T>;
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
    /// One servo cycle: read the pose and, when the controller has room,
    /// queue `setpoint`; returns (pose, setpoint taken). The Dobot does this
    /// in ONE serial exchange (requests pipelined): ~15 ms, so the follow
    /// loop runs at ~65 Hz instead of the ~20 Hz of separate round trips.
    fn servo(&mut self, setpoint: Option<[f64; 3]>) -> Result<(ArmPose, bool)> {
        let taken = match setpoint { Some(p) => self.stream_to(p)?, None => false };
        Ok((self.pose()?, taken))
    }
    /// True once every queued motion has finished.
    fn idle(&mut self) -> Result<bool>;
    fn home(&mut self) -> Result<()>;
    /// Halt now and drop queued motion. Must be safe to call at any time.
    fn stop(&mut self) -> Result<()>;
    /// A latched controller alarm (joint limit, lost step, ...).
    /// Active controller alarm codes (protocol bit indices, see `alarm_name`).
    fn alarms(&mut self) -> Result<Vec<u8>> { Ok(Vec::new()) }
    fn clear_alarms(&mut self) -> Result<()> { Ok(()) }
    /// Ask the controller to compare its step count with the joint angle
    /// sensors now; a mismatch over the threshold raises a lost-step alarm.
    fn check_lost_steps(&mut self) -> Result<()> { Ok(()) }
}



// ---------------------------------------------------------------- simulator

/// Point mass that slews toward its goal: lets the UI and the follow loop
/// run without hardware. Not a dynamics model. Reports Magician joints for
/// its xyz, with the controller's tool at the suction-cup offset like a
/// stock Magician, so the pen-vs-controller conversion is exercised.
pub struct SimArm { pos: V3, goal: V3, at: Instant, speed_mm_s: f64, stream: std::collections::VecDeque<(Instant, V3)> }
/// Streamed setpoints start executing this late, like the Dobot's CP queue
/// (bench: ~130 ms with 3 queued at the servo rate). Follow assumes it.
const SIM_STREAM_DELAY: Duration = Duration::from_millis(100);

const SIM_HOME: [f64; 3] = [200.0, 0.0, 50.0];
/// Stock suction cup: 59.7 mm ahead of the wrist (GetPose at J 0/45/45 = 259.1, 0, -8.5).
pub const SIM_TOOL: [f64; 3] = [59.7, 0.0, 0.0];

impl SimArm {
    pub fn new() -> Self {
        Self { pos: SIM_HOME.into(), goal: SIM_HOME.into(), at: Instant::now(), speed_mm_s: 400.0, stream: Default::default() }
    }
    fn advance(&mut self) {
        while self.stream.front().is_some_and(|(at, _)| at.elapsed() >= SIM_STREAM_DELAY) { self.goal = self.stream.pop_front().unwrap().1 }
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
    fn move_to(&mut self, xyz: [f64; 3]) -> Result<()> { self.advance(); self.stream.clear(); self.goal = xyz.into(); Ok(()) }
    fn stream_to(&mut self, xyz: [f64; 3]) -> Result<bool> { self.advance(); self.stream.push_back((Instant::now(), xyz.into())); Ok(true) }
    fn idle(&mut self) -> Result<bool> { self.advance(); Ok(self.stream.is_empty() && (self.goal - self.pos).norm() < 0.1) }
    fn home(&mut self) -> Result<()> { self.move_to(SIM_HOME) }
    fn stop(&mut self) -> Result<()> { self.advance(); self.stream.clear(); self.goal = self.pos; Ok(()) }
}

// ------------------------------------------------------------ Dobot Magician

/// Dobot Magician Communication Protocol v1.1.5 over the USB serial port.
/// Every motion is a *queued* command; the controller reports how far
/// through the queue it is, which is how `idle`/`stream_to` pace themselves.
pub struct Dobot { port: std::io::BufReader<Box<dyn serialport::SerialPort>>, last_queued: u64, seen_index: u64, r: f64, speed_pct: f64, lost_step_deg: f64 }
/// Setpoints the follow loop keeps queued ahead of the arm (see `servo`).
const SERVO_DEPTH: u64 = 3;

const RW: u8 = 0x01;
const QUEUED: u8 = 0x02;
const GET_POSE: u8 = 10;
const GET_ALARMS: u8 = 20;
/// ClearAllAlarmsState is ID 20 with the write bit (DobotDll ProtocolAlarmsState,
/// rw=1). The protocol PDFs print 21: that ID is acknowledged and clears
/// nothing, which is why every alarm looked "latched". Verified on the arm:
/// 0x22 survived ID 21 and cleared at once with ID 20 + write.
const CLEAR_ALARMS: u8 = 20;
const LOST_STEP_PARAMS: u8 = 170;
const LOST_STEP_CMD: u8 = 171;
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
    /// `lost_step_deg`: step count vs angle sensor disagreement that raises
    /// a lost-step alarm (checked by `check_lost_steps`).
    pub fn open(port: &str, speed_pct: f64, lost_step_deg: f64) -> Result<Self> {
        // Replies are read through a buffer, whatever has arrived per driver
        // call, not a byte per call. (The timeout also bounds writes: 1 ms
        // failed Home with "failed to write whole buffer".)
        let port = std::io::BufReader::with_capacity(256, serialport::new(port, 115_200).timeout(Duration::from_millis(50)).open()?);
        let mut d = Self { port, last_queued: 0, seen_index: 0, r: 0.0, speed_pct, lost_step_deg };
        d.init()?;
        Ok(d)
    }

    fn init(&mut self) -> Result<()> {
        let (speed_pct, lost_step_deg, d) = (self.speed_pct, self.lost_step_deg, self);
        d.request(Q_CLEAR, RW, &[])?;
        d.request(Q_START, RW, &[])?;
        d.request(PTP_COMMON, RW, &f32s(&[speed_pct, speed_pct]))?;
        // CP: planned acc, junction velocity, acc; non-real-time planner.
        // Measured on the arm (30 mm step at Home, to 90%): 200 -> 630-955 ms,
        // 400 -> 460-680 ms, 800 -> 495-511 ms, no alarms; realtime mode no better.
        let mut cp = f32s(&[800.0, 800.0, 800.0]);
        cp.push(0);
        d.request(CP_PARAMS, RW, &cp)?;
        d.request(LOST_STEP_PARAMS, RW, &f32s(&[lost_step_deg]))?;
        d.last_queued = d.queue_index()?;
        d.seen_index = d.last_queued;
        d.pose()?;
        Ok(())
    }

    /// Discard stale replies: the driver's input queue and our read buffer.
    fn drop_input(&mut self) {
        let _ = self.port.get_ref().clear(serialport::ClearBuffer::Input);
        let n = self.port.buffer().len();
        self.port.consume(n);
    }

    fn request(&mut self, id: u8, ctrl: u8, params: &[u8]) -> Result<Vec<u8>> {
        self.drop_input();
        self.port.get_mut().write_all(&dobot_frame(id, ctrl, params))?;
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
        // Up to 2 setpoints waiting (measured streaming a sine: 1 waiting =
        // 400 ms lag and half the ticks dropped; 2 = 180 ms, 1 mm rms).
        if self.last_queued > self.queue_index()? + 2 { return Ok(false) }
        let mut params = vec![CP_ABSOLUTE];
        params.extend(f32s(&[p[0], p[1], p[2], 0.0]));
        // ponytail: CP absolute; if this firmware stutters on it, PTP MOVL_XYZ (mode 2) is the drop-in.
        self.queued(CP, &params).map(|_| true)
    }
    /// GetPose + QueueIndex (+ a CP setpoint when the queue has room by the
    /// last index seen) written back-to-back, replies read in order: one
    /// ~15 ms exchange (bench: sequential pose+index 31 ms, pipelined 15).
    /// Queue depth 3 measured best streaming at this rate (ramp: depth 2
    /// 200 ms lag, 3: 130 ms, 4: 160, 6: 190; no overshoot at any).
    fn servo(&mut self, setpoint: Option<[f64; 3]>) -> Result<(ArmPose, bool)> {
        let send = setpoint.filter(|_| self.last_queued <= self.seen_index + SERVO_DEPTH);
        self.drop_input();
        let mut out = dobot_frame(GET_POSE, 0, &[]);
        out.extend(dobot_frame(Q_INDEX, 0, &[]));
        if let Some(p) = send {
            let mut params = vec![CP_ABSOLUTE];
            params.extend(f32s(&[p[0], p[1], p[2], 0.0]));
            out.extend(dobot_frame(CP, RW | QUEUED, &params));
        }
        self.port.get_mut().write_all(&out)?;
        let deadline = Instant::now() + Duration::from_millis(500);
        let (mut pose, mut taken, mut index) = (None, false, false);
        let want = 2 + usize::from(send.is_some());
        for _ in 0..want + 4 {
            let (id, payload) = read_frame(&mut self.port, deadline)?;
            match id {
                GET_POSE => {
                    let v = floats(&payload);
                    if v.len() < 8 { bail!("dobot: short pose reply") }
                    self.r = v[3];
                    pose = Some(ArmPose { xyz: [v[0], v[1], v[2]], joints: [v[4], v[5], v[6], v[7]] });
                }
                Q_INDEX => { self.seen_index = u64::from_le_bytes(payload.get(..8).ok_or_else(|| anyhow!("dobot: short queue index"))?.try_into()?); index = true }
                CP => { self.last_queued = u64::from_le_bytes(payload.get(..8).ok_or_else(|| anyhow!("dobot: CP returned no index"))?.try_into()?); taken = true }
                _ => continue,
            }
            // Every reply asked for, this exchange's own: stopping at the pose
            // left the queue index unread, so `seen_index` went stale and
            // streaming stalled (the next exchange's input flush dropped it).
            if pose.is_some() && index && (taken || send.is_none()) { break }
        }
        Ok((pose.ok_or_else(|| anyhow!("dobot: no pose in servo reply"))?, taken))
    }
    fn idle(&mut self) -> Result<bool> { Ok(self.queue_index()? >= self.last_queued) }
    /// After a lost-step alarm the controller's queue stays halted: a Home
    /// queued behind it never runs (bench: queued, index never advanced, 30 s;
    /// "disconnect + reconnect" only worked because connecting restarts the
    /// queue). So Home restarts the queue first, like `stop`.
    fn home(&mut self) -> Result<()> { self.stop()?; self.queued(HOME, &[0; 4]) }
    fn stop(&mut self) -> Result<()> {
        self.request(Q_FORCE_STOP, RW, &[])?;
        self.request(Q_CLEAR, RW, &[])?;
        self.request(Q_START, RW, &[])?;
        self.last_queued = self.queue_index()?;
        self.seen_index = self.last_queued;
        Ok(())
    }
    fn alarms(&mut self) -> Result<Vec<u8>> { Ok(alarm_bits(&self.request(GET_ALARMS, 0, &[])?)) }
    fn clear_alarms(&mut self) -> Result<()> { self.request(CLEAR_ALARMS, RW, &[]).map(|_| ()) }
    /// Immediate (not queued): on this firmware it answers at once. Only
    /// meaningful after a Home: before one, the step count starts from the
    /// power-on pose and every joint reads as lost (seen on the bench).
    fn check_lost_steps(&mut self) -> Result<()> { self.request(LOST_STEP_CMD, RW, &[]).map(|_| ()) }
}

/// GetAlarmsState payload: 16 bytes, bit i of byte i/8 = alarm code i.
pub fn alarm_bits(b: &[u8]) -> Vec<u8> { (0..b.len().min(32) * 8).filter(|i| b[i / 8] >> (i % 8) & 1 == 1).map(|i| i as u8).collect() }

/// "limit" | "lost_step" | "other", and a name, per the Magician ALARM
/// Description (V1.0.1).
pub fn alarm_name(code: u8) -> (&'static str, &'static str) {
    match code {
        0x00 => ("other", "reset"),
        0x01 => ("other", "undefined instruction"),
        0x02 => ("other", "file system"),
        0x03 => ("other", "MCU-FPGA communication"),
        0x04 => ("other", "angle sensor value"),
        0x10 => ("other", "plan: target is abnormal"),
        0x11 => ("other", "plan: target out of workspace"),
        0x12 => ("limit", "plan: target past a joint limit"),
        0x13 => ("other", "plan: repeated points"),
        0x15 => ("other", "plan: bad JUMP parameter"),
        0x20 => ("other", "motion: singularity"),
        0x21 => ("other", "motion: left the workspace"),
        0x22 => ("limit", "motion: past a joint limit"),
        0x30..=0x33 => ("other", ["J1 overspeed", "J2 overspeed", "J3 overspeed", "J4 overspeed"][(code - 0x30) as usize]),
        0x40..=0x47 => ("limit", ["J1 at its upper limit", "J1 at its lower limit", "J2 at its upper limit", "J2 at its lower limit", "J3 at its upper limit", "J3 at its lower limit", "J4 at its upper limit", "J4 at its lower limit"][(code - 0x40) as usize]),
        0x48 => ("limit", "parallelogram stretched to its upper limit"),
        0x49 => ("limit", "parallelogram stretched to its lower limit"),
        0x50..=0x53 => ("lost_step", ["J1 lost steps", "J2 lost steps", "J3 lost steps", "J4 lost steps"][(code - 0x50) as usize]),
        _ => ("other", "unknown alarm")
    }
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

// ------------------------------------------------------------- kinematics

/// Joint angles, degrees, as GetPose reports them: J1 base yaw, J2 rear arm
/// from vertical, J3 forearm below horizontal (the parallelogram keeps the
/// wrist level, so there is no J4 in the chain).
pub type Joints = [f64; 3];

/// Rear arm and forearm, mm (docs/dobot/kin.json pivots: 135.00 / 147.00).
pub const L1: f64 = 135.0;
pub const L2: f64 = 147.0;
/// Joint ranges, Magician V2 user guide spec table (J1 base, J2 rear arm,
/// J3 forearm); `Workspace::joint_limits` can only tighten them.
pub const JOINT_LIMITS: [[f64; 2]; 3] = [[-90.0, 90.0], [0.0, 85.0], [-10.0, 90.0]];
/// The parallelogram's J2/J3 coupling: the elbow angle J3 - J2 (forearm
/// below horizontal minus rear arm from vertical) may not exceed this, or
/// the controller refuses the move / latches "parallelogram stretched to
/// its lower limit" (0x49). Measured on our arm: accepted at 53 and 59,
/// refused at 68.2, alarm at 78.7. (J2 + J3, the earlier guess, never bound.)
/// ponytail: upper side only, the side we hit; add a lower bound if 0x48 shows up.
pub const ELBOW_MAX_DEG: f64 = 59.0;
/// ...and not below this (forearm tilted up past the rear arm). Measured:
/// accepted at -12.9 (260,80,60); refused at -27.0 (245,-157,66, "plan:
/// target past a joint limit"); follow stopped with "motion: past a joint
/// limit" at -54.7. -15 keeps a margin above the refusal.
/// ponytail: the true edge lies in (-27, -12.9); bisect it on the bench if reach matters.
pub const ELBOW_MIN_DEG: f64 = -15.0;
/// Commands stay this far inside every joint limit. The controller runs its
/// own IK (its own link lengths and rounding): a target snapped exactly onto
/// our limit can land a hair past its limit, and it refuses the move and
/// latches "plan: target past a joint limit" (seen on the arm at J3 ~85-90).
pub const LIMIT_MARGIN_DEG: f64 = 2.0;

pub fn rz(deg: f64) -> Matrix3<f64> { let (s, c) = deg.to_radians().sin_cos(); Matrix3::new(c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0) }

/// Elbow and wrist in the J1-yawed frame, origin at the J2 pivot (on the J1 axis).
pub fn elbow(j: Joints) -> V3 { let (s, c) = j[1].to_radians().sin_cos(); V3::new(L1 * s, 0.0, L1 * c) }
pub fn wrist(j: Joints) -> V3 { let (s, c) = j[2].to_radians().sin_cos(); elbow(j) + V3::new(L2 * c, 0.0, -L2 * s) }

/// Robot-frame position of a point fixed at `off` from the wrist (the static
/// wrist only yaws with J1): the controller's tool point.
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

/// The controller's tool offset from the wrist, read off one pose (reported
/// xyz vs reported joints): whatever end effector it is configured for.
pub fn tool_offset(pose: &ArmPose) -> V3 {
    let j = [pose.joints[0], pose.joints[1], pose.joints[2]];
    rz(-j[0]) * V3::from(pose.xyz) - wrist(j)
}

/// Joints that put the tool at `p` (robot frame) inside `limits` and the
/// J2 + J3 coupling, else why not (same words as the page's reach.ts).
pub fn reach_within(p: V3, tool: V3, limits: &[[f64; 2]; 3]) -> Result<Joints, String> {
    let j = joints_for(p, tool).ok_or("beyond the arm's length")?;
    if let Some(k) = (0..3).find(|&k| !(limits[k][0] - 1e-9..=limits[k][1] + 1e-9).contains(&j[k])) {
        return Err(format!("J{} would be {:.0}° (limit {}…{}°)", k + 1, j[k], limits[k][0], limits[k][1]));
    }
    let elbow = j[2] - j[1];
    if elbow > ELBOW_MAX_DEG + 1e-9 || elbow < ELBOW_MIN_DEG - 1e-9 { return Err(format!("J3 − J2 would be {elbow:.0}° (parallelogram limit {ELBOW_MIN_DEG}…{ELBOW_MAX_DEG}°)")) }
    Ok(j)
}

/// `reach_within` the manual's limits.
pub fn reach(p: V3, tool: V3) -> Option<Joints> { reach_within(p, tool, &JOINT_LIMITS).ok() }

/// Table under the J1 axis, shoulder, elbow, wrist, tool, robot frame: for drawing.
pub fn skeleton(pose: &ArmPose) -> Vec<[f64; 3]> {
    let j = [pose.joints[0], pose.joints[1], pose.joints[2]];
    let y = rz(j[0]);
    [V3::new(0.0, 0.0, TABLE_Z_MM), V3::zeros(), y * elbow(j), y * wrist(j), V3::from(pose.xyz)].iter().map(|p| (*p).into()).collect()
}

/// Table height in the robot frame (model: table z = +51, J2 pivot z = -87, z down).
pub const TABLE_Z_MM: f64 = -138.0;

// --------------------------------------------------------------- calibration

/// world = r * robot + t. The tool point sits at `tool_offset_mm` in the
/// end-effector rigid body's own frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Calibration {
    pub r: [[f64; 3]; 3],
    pub t: [f64; 3],
    pub tool_offset_mm: [f64; 3],
    /// Residual |IR tool point - mapped robot tool point| over the stops:
    /// the IR system's accuracy measured against the arm.
    pub rms_mm: f64,
    pub max_mm: f64,
    pub points: usize,
    /// The tracked rigid body it was solved for.
    #[serde(default)]
    pub body: String,
}

fn mat(r: &Matrix3<f64>) -> [[f64; 3]; 3] { [[r[(0, 0)], r[(0, 1)], r[(0, 2)]], [r[(1, 0)], r[(1, 1)], r[(1, 2)]], [r[(2, 0)], r[(2, 1)], r[(2, 2)]]] }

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
/// so the offset along that axis is unobservable: it stays at the body
/// origin's height and the transform absorbs it: the controlled point sits
/// at the height of the body frame's z = 0. That is what follow levels with
/// a target, and both are IR-measured, so no touch-off is needed (a tip
/// resting on a marker would hide it).
pub fn fit_calibration(samples: &[CalSample], body: &str) -> Result<Calibration> {
    if samples.len() < 4 { bail!("calibration needs at least 4 stops with the end-effector body \"{body}\" seen, got {}", samples.len()) }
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
        r: mat(&r), t: t.into(), tool_offset_mm: o.into(),
        rms_mm: (res.iter().map(|e| e * e).sum::<f64>() / n).sqrt(),
        max_mm: res.iter().copied().fold(0.0, f64::max),
        points: samples.len(), body: body.into(),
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

/// Up to 12 calibration stops spread through the workspace (3 yaws x 2
/// radii x 2 heights), each pulled down toward the floor until the arm can
/// reach it, so the arm never faults on a limit.
pub fn calibration_grid(ws: &Workspace, tool: V3) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    for z in [-5.0, 105.0] {
        for r in [175.0, 275.0] {
            for a in [-35.0f64, 0.0, 35.0] {
                let a = a.to_radians();
                let reachable = (0..20).map(|k| V3::new(r * a.cos(), r * a.sin(), z - 10.0 * k as f64))
                    .find(|p| ws.allows(*p, tool).is_ok());
                if let Some(p) = reachable { if !out.contains(&p.into()) { out.push(p.into()) } }
            }
        }
    }
    out
}

// ------------------------------------------------------ simulated end effector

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

/// The end-effector body as the IR rig would report it for a `SimArm`: a
/// "true" placement of the arm in the world and of the body on the end
/// effector (it yaws with J1 only), plus position noise and dropouts.
pub struct SimEe { pub truth: Calibration, tilt: Matrix3<f64>, rng: Rng, noise_mm: f64, dropout: f64, moved: V3 }

impl SimEe {
    pub fn new(seed: u64, noise_mm: f64, dropout: f64) -> Self {
        let r = UnitQuaternion::from_euler_angles(0.02, -0.015, 0.45).to_rotation_matrix().into_inner();
        let tilt = UnitQuaternion::from_euler_angles(0.3, -0.2, 1.1).to_rotation_matrix().into_inner();
        let truth = Calibration { r: mat(&r), t: [420.0, -260.0, -TABLE_Z_MM], tool_offset_mm: [12.0, -30.0, -45.0], rms_mm: 0.0, max_mm: 0.0, points: 0, body: String::new() };
        Self { truth, tilt, rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1), noise_mm, dropout, moved: V3::zeros() }
    }
    /// Test hook: someone pushes the arm by `d` (robot frame, mm). The real
    /// tool moves, the controller's GetPose doesn't (open-loop steppers), so
    /// only the IR sees it.
    pub fn bump(&mut self, d: V3) { self.moved += d }
    /// Body pose (world) with the tool at `pose`; None = dropped this frame.
    pub fn body(&mut self, pose: &ArmPose) -> Option<(Matrix3<f64>, V3)> {
        if self.rng.next() < self.dropout { return None }
        let br = self.truth.rot() * rz(pose.joints[0]) * self.tilt;
        let n = V3::new(self.rng.gauss(), self.rng.gauss(), self.rng.gauss()) * self.noise_mm;
        Some((br, self.truth.to_world(V3::from(pose.xyz) + self.moved) - br * V3::from(self.truth.tool_offset_mm) + n))
    }
}

// -------------------------------------------------------------------- follow

/// Where the tool may go, robot frame: anywhere `reach_within` its joint
/// limits, above the table, and off the printed base rim (within
/// `no_go_r_mm` of the J1 axis never below `no_go_z_mm`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// Lowest the tool tip may go: the table plus clearance. The tool length
    /// is in `p` already (the controller's xyz is the tip, its offset read
    /// off the pose by `tool_offset`). Named apart from the old box's `z_min_mm`
    /// so a saved box floor doesn't carry over.
    pub floor_z_mm: f64,
    pub no_go_r_mm: f64,
    pub no_go_z_mm: f64,
    /// Per-arm limits, inside `JOINT_LIMITS`: tighten after a jog test.
    pub joint_limits: [[f64; 2]; 3],
    /// Extra margin inside the parallelogram's J3 - J2 limits, degrees.
    #[serde(skip)]
    pub elbow_inset_deg: f64,
}

/// The forearm angle the fitted end effector allows. The marker plate on the
/// wrist closes on the forearm as J3 rises (mesh sweep, independent of J2:
/// 7.7 mm clear at J3 40, 2.4 at 80, 1.4 at 85, 0.5 at 90), and every J3
/// lost-step alarm so far came at J3 80-88: the plate pressing the forearm,
/// not the joint limit. Different end effector, re-run
/// docs/dobot/ee_collision_sweep.py and set its own limit here / per arm.
pub const EE_J3_MAX_DEG: f64 = 80.0;

impl Default for Workspace {
    fn default() -> Self {
        let mut joint_limits = JOINT_LIMITS;
        joint_limits[2][1] = EE_J3_MAX_DEG;
        Self { floor_z_mm: TABLE_Z_MM + 10.0, no_go_r_mm: 120.0, no_go_z_mm: TABLE_Z_MM + 55.0, joint_limits, elbow_inset_deg: 0.0 }
    }
}

impl Workspace {
    /// The same envelope shrunk by `deg` more on every joint limit and the
    /// parallelogram, and `mm` more above the floor: what follow streams
    /// into. A streamed path overshoots its setpoints a little and its
    /// speed is set by a moving dot, so it keeps clear of the edges that
    /// one-off moves may use.
    pub fn inset(&self, deg: f64, mm: f64) -> Self {
        Self { floor_z_mm: self.floor_z_mm + mm, no_go_r_mm: self.no_go_r_mm + mm, no_go_z_mm: self.no_go_z_mm + mm, joint_limits: self.joint_limits.map(|[lo, hi]| [lo + deg, hi - deg]), elbow_inset_deg: self.elbow_inset_deg + deg }
    }

    /// The joints for `p`, or why the tool may not go there.
    /// ponytail: checks the target, not the path; PTP (MOVJ) and CP paths
    /// between two allowed points can still dip near the rim. A path check
    /// is the upgrade if that ever bites.
    pub fn allows(&self, p: V3, tool: V3) -> Result<Joints, String> {
        if p.z < self.floor_z_mm - 1e-9 { return Err(format!("{:.0} mm above the table is below the floor ({:.0} mm)", p.z - TABLE_Z_MM, self.floor_z_mm - TABLE_Z_MM)) }
        if p.x.hypot(p.y) <= self.no_go_r_mm && p.z < self.no_go_z_mm - 1e-9 { return Err("inside the base-rim no-go zone".into()) }
        let m = LIMIT_MARGIN_DEG;
        let j = reach_within(p, tool, &self.joint_limits.map(|[lo, hi]| [lo + m, hi - m]))?;
        let elbow = j[2] - j[1];
        if self.elbow_inset_deg > 0.0 && (elbow > ELBOW_MAX_DEG - self.elbow_inset_deg || elbow < ELBOW_MIN_DEG + self.elbow_inset_deg) {
            return Err(format!("J3 − J2 would be {elbow:.0}°, within {:.0}° of the parallelogram limit", self.elbow_inset_deg));
        }
        Ok(j)
    }

    /// `p` if allowed, else the allowed point nearest it on the straight
    /// line from `from` (which must be allowed): bisected to 0.1 mm.
    pub fn nearest(&self, p: V3, from: V3, tool: V3) -> Option<V3> {
        if self.allows(p, tool).is_ok() { return Some(p) }
        self.allows(from, tool).ok()?;
        let (mut ok, mut bad) = (0.0, 1.0);
        while (bad - ok) * (p - from).norm() > 0.1 {
            let m = 0.5 * (ok + bad);
            if self.allows(from + (p - from) * m, tool).is_ok() { ok = m } else { bad = m }
        }
        Some(from + (p - from) * ok)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowParams {
    /// Horizontal distance to hold from the target (tool level with it).
    pub distance_mm: f64,
    /// Speed limit, mm/s.
    pub max_speed_mm_s: f64,
    /// Braking: the setpoint slows to stop on the goal at this, mm/s².
    pub max_accel_mm_s2: f64,
    /// No new setpoint while the tool is within this of the goal.
    pub deadband_mm: f64,
    /// Fraction of the IR-measured drift absorbed per still tick (0..1].
    pub drift_gain: f64,
    /// PID on the tool's measured error from the hold point, per channel
    /// (xy and z, each its own I and D): setpoint offset = kp e + ki ∫e dt
    /// + kd de/dt. kp is unitless, ki 1/s, kd s.
    pub kp: f64,
    pub ki: f64,
    pub kd: f64,
    /// How far ahead to predict the target: when a setpoint sent now
    /// executes. Bench (3 queued CP setpoints at 65 Hz): ~0.13 s lag.
    pub arm_delay_s: f64,
    /// How old an IR fix is when it arrives (capture -> Wi-Fi -> grouping ->
    /// triangulation). Measured: the IR-seen tool trails the arm's own
    /// reported pose by 78-84 ms. Added to the prediction only: the PID's
    /// reference delay is the arm's alone.
    pub ir_delay_s: f64,
    /// Send a new setpoint every Nth servo cycle (~10 ms each): 1 = ~98 Hz.
    pub send_every: u32,
}

impl Default for FollowParams {
    fn default() -> Self { Self { distance_mm: 60.0, max_speed_mm_s: 400.0, max_accel_mm_s2: 1500.0, deadband_mm: 1.0, drift_gain: 0.1, kp: 0.2, ki: 0.5, kd: 0.02, arm_delay_s: 0.13, ir_delay_s: 0.08, send_every: 1 } }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct FollowStep {
    pub desired_world: [f64; 3],
    pub desired_robot: [f64; 3],
    /// None = inside the deadband, nothing sent.
    pub command_robot: Option<[f64; 3]>,
    /// The setpoint velocity to keep if the command is taken.
    #[serde(skip)]
    pub next_vel: [f64; 3],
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

/// Where to hold (robot frame), the two channels solved apart:
/// - z: the target's height, clamped into the heights the arm can reach
///   at this horizontal spot;
/// - xy: `d` out from the target on the bearing `dir`; if that ring is out
///   of reach at that height, the reachable spot nearest it (searched
///   inward along the ray tool -> target, then around the ring).
/// Never None: an unreachable target gives the closest point the arm can be.
pub fn hold_point(t: V3, dir: V3, d: f64, ws: &Workspace, tool: V3, from: V3) -> V3 {
    let ok = |p: V3| ws.allows(p, tool).is_ok();
    let ideal = t + dir * d;
    if ok(ideal) { return ideal }
    // Heights reachable at a horizontal spot: bisect from a reachable z.
    let z_at = |xy: V3, want: f64| -> Option<f64> {
        let at = |z: f64| V3::new(xy.x, xy.y, z);
        if ok(at(want)) { return Some(want) }
        // The reachable heights at one spot can be two bands (elbow up / J2
        // at its limit): scan 2 mm steps for the nearest, then refine its
        // edge toward `want`.
        let near = (-80..=110).map(|k| 2.0 * k as f64).filter(|z| ok(at(*z))).min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()))?;
        let (mut good, mut bad) = (near, if want > near { (near + 2.0).min(want) } else { (near - 2.0).max(want) });
        while (bad - good).abs() > 0.2 { let m = 0.5 * (good + bad); if ok(at(m)) { good = m } else { bad = m } }
        Some(good)
    };
    // Same ring, nearest bearing first, at the target's height (or the nearest reachable height there).
    let a0 = dir.y.atan2(dir.x);
    let ring = (0..=180).flat_map(|k| if k == 0 { vec![0.0] } else { vec![k as f64, -(k as f64)] })
        .map(|deg| { let a = a0 + f64::to_radians(deg); t + V3::new(a.cos() * d, a.sin() * d, 0.0) });
    for p in ring.step_by(1) {
        if let Some(z) = z_at(p, t.z) { if (z - t.z).abs() < 0.5 { return V3::new(p.x, p.y, z) } }
    }
    // Nothing level with it. Height first (the two channels are separate
    // and z is matched before xy): the target's height, else the nearest
    // height the arm reaches anywhere on this bearing; then, at that height,
    // the horizontal spot closest to the ideal. (Stretching for xy first
    // pinned the tool at z ~0, where full stretch is, whatever the dot's
    // height: recorded run, dot at z -75..225, tool -11..9.)
    let bearing = V3::new(ideal.x, ideal.y, 0.0);
    let (r_want, u) = (bearing.norm(), if bearing.norm() > 1e-6 { bearing / bearing.norm() } else { V3::x() });
    let radii: Vec<f64> = (0..=80).map(|k| 5.0 * k as f64).collect();
    let z_best = radii.iter().filter_map(|r| z_at(u * *r, t.z)).min_by(|a, b| (a - t.z).abs().total_cmp(&(b - t.z).abs()));
    let Some(z) = z_best else { return from };
    let at_z = |r: f64| ok(V3::new(u.x * r, u.y * r, z));
    let Some(&r0) = radii.iter().filter(|r| at_z(**r)).min_by(|a, b| (*a - r_want).abs().total_cmp(&(*b - r_want).abs())) else { return from };
    // Refine the band edge toward r_want to 0.2 mm.
    let (mut good, mut bad) = (r0, if r_want > r0 { (r0 + 5.0).min(r_want) } else { (r0 - 5.0).max(r_want) });
    if at_z(bad) { good = bad } else { while (bad - good).abs() > 0.2 { let m = 0.5 * (good + bad); if at_z(m) { good = m } else { bad = m } } }
    V3::new(u.x * good, u.y * good, z)
}

/// Follow's state across servo cycles.
#[derive(Debug, Clone)]
pub struct FollowState {
    /// Unit horizontal vector target -> tool: the bearing the tool holds.
    pub dir: V3,
    /// Last setpoint the controller took (robot frame); None = use the pose.
    pub sp: Option<V3>,
    /// Integral of the tool's error from the hold point, robot frame (mm*s).
    integral: V3,
    /// Last error and its filtered derivative (the D term).
    last_e: Option<V3>,
    de: V3,
    /// Goals (time, robot frame, before the PID correction): the one
    /// `arm_delay_s` old is where the arm should be now.
    sent: std::collections::VecDeque<(f64, V3)>,
    clock: f64,
    /// The last setpoint went where the PID asked (no limiter cut it), per channel (xy, z).
    unlimited: (bool, bool),
    /// Low-passed tracking error (the PID's input).
    ef: V3,
    /// The uncorrected, rate-limited path toward the goal (the PID's reference).
    reference: Option<V3>,
    /// Last hold-point search: (predicted target, bearing, goal). Reused
    /// while the target moves < 0.5 mm: the search is up to ~10k IK checks.
    cache: Option<(V3, V3, V3)>,
    /// The target's state, estimated on the arm's side: a constant-velocity
    /// Kalman filter updated on each IR fix (~35 Hz), extrapolated to every
    /// servo cycle (~100 Hz) in between. Without it the goal was a 35 Hz
    /// staircase. (filter, servo clock at the last fix)
    est: Option<(crate::tracking::KalmanMarker3D, f64)>,
}
impl FollowState {
    /// Fresh loop (target lost, re-acquired), same side of the target.
    pub fn keeping_bearing(dir: V3) -> Self { Self { dir, ..Self::default() } }

    /// The followed dot changed: drop its estimate (the arm's own state stays).
    pub fn reset_target(&mut self) { self.est = None; self.cache = None }

    /// Target position and velocity now (world): fold in a new fix if there
    /// is one, then extrapolate to the current servo cycle. A fix more than
    /// RESET_MM off the prediction is a different dot: start over on it.
    fn estimate(&mut self, fix: Option<V3>) -> Option<(V3, V3)> {
        const RESET_MM: f64 = 60.0;
        if let Some(z) = fix {
            match &mut self.est {
                Some((kf, at)) if (kf.position() + kf.velocity() * (self.clock - *at) - z).norm() < RESET_MM => {
                    kf.predict((self.clock - *at).max(1e-3));
                    kf.update(&z);
                    *at = self.clock;
                }
                _ => self.est = Some((crate::tracking::KalmanMarker3D::new(z, EST_ACCEL_STD, EST_MEAS_STD), self.clock)),
            }
        }
        let (kf, at) = self.est.as_ref()?;
        // Extrapolate with the faded velocity: on a still dot the filter's
        // velocity is noise, and coasting on it would saw-tooth the goal.
        let v = fade_noise(kf.velocity());
        // Between fixes (~28 ms) and through a short dropout: carry the
        // dot on its velocity, but no further than 0.25 s ahead.
        Some((kf.position() + v * (self.clock - at).min(0.25), v))
    }
}

/// The target estimator's tuning: acceleration noise (mm/s², how hard a hand
/// can swerve) and fix noise (mm; the tracker's own output, already smoothed).
/// Sim sweep 100..3000: still-dot wander 0.59 mm at <=300, 1.2 mm at 3000;
/// tracking (moving, height, slow bob) the same throughout.
const EST_ACCEL_STD: f64 = 300.0;
/// Smallest CP point-to-point move follow sends (see `follow_step`).
pub const MIN_CP_STEP_MM: f64 = 0.3;
const EST_MEAS_STD: f64 = 0.3;

/// Tracker velocity is noise below ~30 mm/s on a still dot (live: median
/// 6-8, max 27): shrink it toward zero there, per channel (sideways motion
/// never switches on the vertical velocity, and the reverse). A soft
/// deadzone, v·s²/(s²+V0²): smooth in v, so a sine whose speed sweeps
/// through the band isn't switched in and out (a hard 30-60 mm/s ramp put
/// 1.9 mm bumps on a 25 mm, 0.4 Hz bob; this keeps ~0.3).
fn fade_noise(v: V3) -> V3 {
    const V0: f64 = 20.0; // sim, 80 ms IR delay: V0 15 -> still-dot wander 0.37 mm rms, 25 -> slow-bob bumps 1.04
    let soft = |s: f64| s * s / (s * s + V0 * V0);
    let (fxy, fz) = (soft(V3::new(v.x, v.y, 0.0).norm()), soft(v.z.abs()));
    V3::new(v.x * fxy, v.y * fxy, v.z * fz)
}
impl Default for FollowState {
    fn default() -> Self { Self { dir: V3::x(), sp: None, integral: V3::zeros(), last_e: None, de: V3::zeros(), sent: Default::default(), clock: 0.0, unlimited: (false, false), ef: V3::zeros(), reference: None, cache: None, est: None } }
}

/// Follow's control period at the Dobot's servo rate (~65 Hz measured); the
/// real period is passed in each cycle.
pub const FOLLOW_DT: f64 = 1.0 / 65.0;

/// One servo cycle, robot frame (z = the arm's vertical).
///
/// The target comes from the IR tracker's Kalman filter (position +
/// velocity), predicted forward by `arm_delay_s` to where it will be when
/// this setpoint executes. The hold point is then, per channel:
/// - z: the predicted target height.
/// - xy: `distance_mm` out from the predicted target, on the tool's bearing.
///   Out of reach: the nearest reachable spot at that distance (`hold_point`).
///
/// The setpoint = hold point + a PID correction on the tool's measured
/// error from the hold point (the arm's own pose, which the controller
/// reports with its queue + lag: P and D are small, I removes any standing
/// offset the controller leaves). The Dobot's CP planner does the motion
/// profile; benched against a ramped setpoint (the previous loop) streaming
/// the target straight cut the lag from 200 ms to ~130 ms with no overshoot.
/// Capped per cycle by the speed limit, kept inside the workspace.
/// One servo cycle. `fix`: a new IR position of the target (world), or None
/// between camera frames (the estimator carries the target forward).
/// None out = no target estimate yet.
pub fn follow_step(fix: Option<V3>, robot_xyz: V3, dt: f64, st: &mut FollowState, drift: &Drift, cal: &Calibration, p: &FollowParams, ws: &Workspace, tool: V3) -> Option<FollowStep> {
    let dt = dt.clamp(0.005, 0.1);
    st.clock += dt;
    let (target, v_w) = st.estimate(fix)?;
    let ee = cal.to_world(robot_xyz) + drift.0;
    // Predict the target to when this setpoint runs.
    let v_r = cal.rot().transpose() * v_w;
    let t_r = cal.to_robot(target - drift.0) + v_r * (p.arm_delay_s + p.ir_delay_s);
    // The bearing (which side of the target to hold on) comes from the
    // commanded setpoint, not the reported pose: the pose trails by the
    // arm's delay, and a bearing that follows a lagging pose has no
    // restoring force, so the PID's delayed error set it swinging (sim:
    // +-8 mm around a still dot).
    let base = st.sp.unwrap_or(robot_xyz);
    let side = V3::new(base.x - t_r.x, base.y - t_r.y, 0.0);
    if side.norm() > 1.0 { st.dir = side.normalize() }
    let h_r = t_r + st.dir * p.distance_mm;
    let desired = cal.to_world(h_r) + drift.0;
    let goal = match st.cache {
        Some((ct, cd, g)) if (ct - t_r).norm() < 0.5 && (cd - st.dir).norm() < 0.01 => g,
        _ => { let g = hold_point(t_r, st.dir, p.distance_mm, ws, tool, base); st.cache = Some((t_r, st.dir, g)); g }
    };
    // Only as far as a straight line from the setpoint stays reachable: the
    // envelope has thin islands (J2 at its limit) the arm can't step into,
    // and a goal inside one parks the setpoint short of it with the PID
    // winding against the edge.
    let goal = ws.nearest(goal, base, tool).unwrap_or(goal);
    // PID on the arm's own tracking error, each channel (xy, z) on its own:
    // setpoint = goal + kp e + ki ∫e + kd de/dt, where e = where the arm
    // should be by now (the goal sent `arm_delay_s` ago) - where it is.
    // e is low-passed over ~0.1 s first: the reported pose comes back in
    // steps and around the delay estimate, and a PID on that raw edge rang
    // (sim: +-5 mm around a still dot). Anti-windup: I integrates only while
    // no limiter holds the setpoint back and e < 20 mm, capped at 20 mm.
    let due = st.clock - p.arm_delay_s;
    while st.sent.len() > 1 && st.sent[1].0 <= due { st.sent.pop_front(); }
    let expected = st.sent.front().filter(|s| s.0 <= due).map_or(robot_xyz, |s| s.1);
    let raw_e = expected - robot_xyz;
    st.ef += (raw_e - st.ef) * (dt / 0.1).min(1.0);
    let e = st.ef;
    let mut pid = |e: V3, integral: &mut V3, de: &mut V3, last: Option<V3>, settled_sp: bool| {
        if settled_sp && e.norm() < 20.0 { *integral += e * dt } else if e.norm() >= 20.0 { *integral *= 0.95 }
        if p.ki > 0.0 && integral.norm() * p.ki > 20.0 { *integral = integral.normalize() * (20.0 / p.ki) }
        if let Some(l) = last { *de += ((e - l) / dt - *de) * 0.3 }
        e * p.kp + *integral * p.ki + *de * p.kd
    };
    let mask = |v: V3, z: bool| if z { V3::new(0.0, 0.0, v.z) } else { V3::new(v.x, v.y, 0.0) };
    let (mut ixy, mut iz) = (mask(st.integral, false), mask(st.integral, true));
    let (mut dxy, mut dz) = (mask(st.de, false), mask(st.de, true));
    let cxy = pid(mask(e, false), &mut ixy, &mut dxy, st.last_e.map(|l| mask(l, false)), st.unlimited.0);
    let cz = pid(mask(e, true), &mut iz, &mut dz, st.last_e.map(|l| mask(l, true)), st.unlimited.1);
    st.integral = ixy + iz; st.de = dxy + dz; st.last_e = Some(e);
    let raw = goal + cxy + cz;
    // Speed limit per cycle, and a braking limit: the setpoint may only
    // run as fast as it can still stop on the goal at max_accel (the arm
    // trails the setpoint by ~130 ms, so a setpoint arriving at full speed
    // makes the arm overrun it). Then the workspace (sliding along its edge).
    // Each channel limited on its own: a big horizontal move never slows
    // the height (and the reverse).
    let limit = |s: V3, vt: f64| { let d = s.norm(); let max = p.max_speed_mm_s.min((2.0 * p.max_accel_mm_s2 * d).sqrt() + vt) * dt; (if d > max { s / d * max } else { s }, d <= max) };
    let (vxy, vz) = (V3::new(v_r.x, v_r.y, 0.0).norm(), v_r.z.abs());
    let s = raw - base;
    let ((sxy, oxy), (sz, oz)) = (limit(V3::new(s.x, s.y, 0.0), vxy), limit(V3::new(0.0, 0.0, s.z), vz));
    let step = sxy + sz;
    st.unlimited = (oxy, oz);
    // Outside the envelope (follow's is inset: after a manual move to the
    // edge): step straight back toward the goal, which is inside it, checked
    // only against the hard joint limits. Inside: never leave it.
    let next = if ws.allows(base, tool).is_err() {
        Some(base + step).filter(|n| reach(*n, tool).is_some()).unwrap_or(base)
    } else {
        [step, V3::new(step.x, step.y, 0.0), V3::new(0.0, 0.0, step.z)].iter()
            .filter_map(|s| ws.nearest(base + s, base, tool))
            .find(|c| (c - base).norm() > 0.05)
            .unwrap_or(base)
    };
    // Never a CP point closer than MIN_CP_STEP_MM to the last one: on a tiny
    // move (~0.02-0.04 mm, every direction reversal) the controller's planner
    // can hang 0.4-3 s, then jump to catch up (bench: 2/10 runs of a z sine
    // froze > 150 ms; 0/10 with this floor). Until the step grows past it,
    // nothing is sent and the arm finishes the points it has. Not when the
    // envelope is what shrank the step (sliding along the reach edge).
    let cmd = ((next - base).norm() > p.deadband_mm.min(0.3) || (goal - robot_xyz).norm() > p.deadband_mm).then_some(next).filter(|n| (n - base).norm() > 0.05 && (step.norm() >= MIN_CP_STEP_MM || (n - base).norm() >= MIN_CP_STEP_MM));
    // The PID's reference: where the arm was sent WITHOUT the PID's own
    // correction, after the same speed/brake limit. Storing the corrected
    // setpoint fed the correction back into its own error (a 4 mm sag wound
    // up to 17 mm); storing the raw goal counted the speed ramp toward a far
    // goal as error (the PID pushed past it: +-40 mm swings on a step).
    // Its own track: `base` already carries the correction.
    let rb = st.reference.unwrap_or(base);
    let ref_step = { let s = goal - rb; limit(V3::new(s.x, s.y, 0.0), vxy).0 + limit(V3::new(0.0, 0.0, s.z), vz).0 };
    let r = if ws.allows(rb, tool).is_err() { rb + ref_step } else {
        [ref_step, V3::new(ref_step.x, ref_step.y, 0.0), V3::new(0.0, 0.0, ref_step.z)].iter()
            .filter_map(|s| ws.nearest(rb + s, rb, tool)).find(|c| (c - rb).norm() > 0.05).unwrap_or(rb)
    };
    st.reference = Some(r);
    st.sent.push_back((st.clock, r));
    Some(FollowStep {
        desired_world: desired.into(),
        desired_robot: goal.into(),
        command_robot: cmd.map(Into::into),
        next_vel: [0.0; 3],
        distance_mm: (ee - target).norm(),
        error_mm: (desired - ee).norm(),
        clamped: (goal - h_r).norm() > p.deadband_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rot(yaw_deg: f64, tilt_deg: f64) -> Matrix3<f64> {
        (UnitQuaternion::from_euler_angles(tilt_deg.to_radians(), 0.0, 0.0)
            * UnitQuaternion::from_euler_angles(0.0, 0.0, yaw_deg.to_radians())).to_rotation_matrix().into_inner()
    }

    fn cal(r: Matrix3<f64>, t: V3) -> Calibration {
        Calibration { r: mat(&r), t: t.into(), tool_offset_mm: [0.0; 3], rms_mm: 0.0, max_mm: 0.0, points: 0, body: String::new() }
    }

    fn pose(xyz: V3) -> ArmPose {
        let j = joints_for(xyz, V3::from(SIM_TOOL)).unwrap();
        ArmPose { xyz: xyz.into(), joints: [j[0], j[1], j[2], 0.0] }
    }

    #[test]
    fn kinematics_match_the_magician() {
        // GetPose at J = (0, 45, 45) with the suction cup reads (259.1, 0, -8.5): wrist + 59.7 mm.
        let p = dobot_xyz([0.0, 45.0, 45.0], V3::new(59.7, 0.0, 0.0));
        assert!((p - V3::new(259.1, 0.0, -8.5)).norm() < 0.1, "{p}");
        // IK inverts FK (elbow up), and the tool offset reads back off a pose.
        for j1 in [-61.3, 16.2, 53.9] { for j2 in [1.7, 26.4, 48.1] { for j3 in [-6.2, 21.3, 43.8] {
            let off = V3::new(61.0, -8.0, -30.0);
            let p = dobot_xyz([j1, j2, j3], off);
            let back = joints_for(p, off).unwrap();
            assert!((0..3).all(|k| (back[k] - [j1, j2, j3][k]).abs() < 1e-6), "{back:?}");
            let pose = ArmPose { xyz: p.into(), joints: [j1, j2, j3, 0.0] };
            assert!((tool_offset(&pose) - off).norm() < 1e-9);
        } } }
    }

    /// Reach = IK inside the joint limits: each joint reaches right up to
    /// its limit and not past it; the calibration stops are all reachable.
    #[test]
    fn reach_stops_exactly_at_each_joint_limit() {
        let tool = V3::from(SIM_TOOL);
        // The manual's envelope (bare arm), joints only.
        let ws = Workspace { floor_z_mm: -1e9, no_go_r_mm: 0.0, joint_limits: JOINT_LIMITS, ..Default::default() };
        let mid = [0.0, 40.0, 45.0];
        for k in 0..3 { for side in 0..2 {
            // The manual's numbers, literally: a test reading JOINT_LIMITS would pass whatever it holds.
            // ...minus the margin commands keep from them.
            let m = if side == 0 { 2.0 } else { -2.0 };
            let lim = [[-90.0, 90.0], [0.0, 85.0], [-10.0, 90.0]][k][side] + m;
            let inward = if side == 0 { 0.2 } else { -0.2 };
            // Partner joint picked so the parallelogram (J3 - J2 in -15..59) stays satisfied.
            let mut mid = mid;
            if k == 1 && side == 1 { mid[2] = 75.0 }
            if k == 2 && side == 0 { mid[1] = 5.0 }
            let at = |d: f64| { let mut j = mid; j[k] = lim + d; dobot_xyz(j, tool) };
            assert!(ws.allows(at(inward), tool).is_ok(), "J{} just inside {lim}", k + 1);
            assert!(ws.allows(at(-inward), tool).is_err(), "J{} just outside {lim}", k + 1);
        } }
        assert!(reach(V3::new(400.0, 0.0, 0.0), tool).is_none(), "beyond L1 + L2 + tool");
        let grid = calibration_grid(&Workspace::default(), tool);
        assert!(grid.len() >= 10, "{} stops", grid.len());
        for p in &grid { assert!(Workspace::default().allows(V3::from(*p), tool).is_ok(), "{p:?}") }
    }

    /// The parallelogram limit as measured on the arm: poses it accepted
    /// pass, the ones it refused or alarmed on (J3 - J2 = 68.2, 78.7) don't.
    #[test]
    fn parallelogram_limit_matches_the_arm() {
        let tool = V3::from(SIM_TOOL);
        let ws = Workspace { floor_z_mm: -1e9, no_go_r_mm: 0.0, joint_limits: JOINT_LIMITS, ..Default::default() }; // bare arm, joints only
        for (j2, j3, accepted) in [(20.0, 79.0, true), (5.0, 64.0, true), (35.0, 88.0, false), (16.7, 84.9, false), (5.8, 84.5, false),
            (33.7, 20.8, true), (41.1, 14.1, false), (50.1, -4.6 + 10.0, false)] {
            // (35, 88) was accepted at J3 - J2 = 53 but sits past our 2-degree J3 margin; checked separately.
            if (j2, j3) == (35.0, 88.0) { continue }
            assert_eq!(ws.allows(dobot_xyz([0.0, j2, j3], tool), tool).is_ok(), accepted, "J2 {j2} J3 {j3}: {:?}", ws.allows(dobot_xyz([0.0, j2, j3], tool), tool));
        }
    }

    /// The old r 150..300 / z -30..130 / yaw ±90 box cut off reachable
    /// space; whatever of it the joints reach now passes, and reach goes
    /// beyond it (closer in, higher). Nothing goes below the table.
    #[test]
    fn workspace_is_the_joint_envelope_above_the_table() {
        let (ws, tool) = (Workspace { joint_limits: JOINT_LIMITS, ..Default::default() }, V3::from(SIM_TOOL));
        let mut passed = 0;
        let inside = JOINT_LIMITS.map(|[lo, hi]| [lo + LIMIT_MARGIN_DEG, hi - LIMIT_MARGIN_DEG]);
        for r in [150.0, 300.0] { for z in [-30.0, 130.0] { for yaw in [-85.0f64, 0.0, 85.0] {
            let p = V3::new(r * yaw.to_radians().cos(), r * yaw.to_radians().sin(), z);
            assert_eq!(ws.allows(p, tool).is_ok(), reach_within(p, tool, &inside).is_ok(), "{p}: the box no longer gates");
            passed += ws.allows(p, tool).is_ok() as usize;
        } } }
        // The parallelogram's lower limit (forearm can't tilt far above the rear
        // arm) takes the far-high corners: 3 of 12 remain.
        assert!(passed >= 3, "{passed} of the 12 old box corners reachable");
        // Past the old box (envelope at y = 0): in at r 140 (z 0; closer in
        // the parallelogram stops it), up at z 150 (r 220), out at r 280
        // (z 0), down to z -120 (r 220).
        for p in [V3::new(140.0, 0.0, 0.0), V3::new(220.0, 0.0, 150.0), V3::new(280.0, 0.0, 0.0), V3::new(220.0, 0.0, -120.0)] { assert!(ws.allows(p, tool).is_ok(), "{p}: {:?}", ws.allows(p, tool)) }
        // The table: with a tip hanging 60 mm below the wrist (a pen), the
        // joints reach under the table top; the floor refuses it.
        let pen = V3::new(59.7, 0.0, -60.0);
        let low = V3::new(260.0, 0.0, TABLE_Z_MM - 5.0);
        assert!(reach(low, pen).is_some() && ws.allows(low, pen).unwrap_err().contains("floor"), "{:?} {:?}", reach(low, pen), ws.allows(low, pen));
        assert!(ws.allows(V3::new(260.0, 0.0, ws.floor_z_mm + 1.0), pen).is_ok());
    }

    /// Out-of-reach targets snap to the reachable point nearest them on the
    /// way from the current pose, right on the limit.
    #[test]
    fn nearest_lands_on_the_limit() {
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let from = V3::new(250.0, 0.0, 0.0);
        for p in [V3::new(450.0, 0.0, 0.0), V3::new(250.0, 0.0, -300.0), V3::new(-200.0, 50.0, 0.0), V3::new(250.0, 0.0, 30.0)] {
            let n = ws.nearest(p, from, tool).unwrap();
            assert!(ws.allows(n, tool).is_ok(), "{p} -> {n} not allowed");
            let beyond = n + (p - from).normalize() * 0.5;
            assert!((n - p).norm() < 1e-9 || ws.allows(beyond, tool).is_err(), "{p} -> {n}: stopped short of the limit");
        }
        assert_eq!(ws.nearest(V3::new(450.0, 0.0, 0.0), V3::new(500.0, 0.0, 0.0), tool), None, "from must be allowed");
    }

    /// Golden reach table for the page's client-side check
    /// (frontend app/arm/reach.check.ts asserts the same answers).
    /// Exact wire bytes, from DobotDll (the PDFs are wrong about clear).
    #[test]
    fn clear_alarms_and_home_packets_match_the_sdk() {
        assert_eq!(dobot_frame(CLEAR_ALARMS, RW, &[]), [0xAA, 0xAA, 0x02, 0x14, 0x01, 0xEB]);
        assert_eq!(dobot_frame(HOME, RW | QUEUED, &[0; 4]), [0xAA, 0xAA, 0x06, 0x1F, 0x03, 0, 0, 0, 0, 0xDE]);
    }

    #[test]
    fn reach_golden_table_for_the_page() {
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let golden = [((230.0, 60.0, 40.0), true), ((175.0, 0.0, 105.0), false), ((300.0, 0.0, 100.0), false), ((240.0, 0.0, 60.0), true), ((150.0, -150.0, -30.0), true),
            ((140.0, 0.0, 0.0), true), ((125.0, 0.0, 0.0), false), ((160.0, 0.0, 120.0), false), ((220.0, 0.0, 150.0), true), ((260.0, 0.0, -133.0), false), ((400.0, 0.0, 0.0), false), ((100.0, 0.0, -120.0), false),
            ((10.0, -250.0, 0.0), true), ((-10.0, -250.0, 0.0), false)];
        for ((x, y, z), want) in golden { assert_eq!(ws.allows(V3::new(x, y, z), tool).is_ok(), want, "({x}, {y}, {z}): {:?}", ws.allows(V3::new(x, y, z), tool)) }
    }

    #[test]
    fn calibration_recovers_transform_and_tool_point() {
        let mut sim = SimEe::new(3, 0.0, 0.0);
        let samples: Vec<CalSample> = calibration_grid(&Workspace::default(), V3::from(SIM_TOOL)).iter().map(|&p| {
            let (br, bt) = sim.body(&pose(V3::from(p))).unwrap();
            CalSample { robot: V3::from(p), body_r: br, body_t: bt }
        }).collect();
        let c = fit_calibration(&samples, "ee").unwrap();
        assert!(c.rms_mm < 1e-6, "rms {}", c.rms_mm);
        // The IR tool point lands on the arm's reported one anywhere, not only at the stops.
        for p in [V3::new(210.0, 40.0, 10.0), V3::new(180.0, -120.0, 90.0)] {
            let (br, bt) = sim.body(&pose(p)).unwrap();
            assert!((c.tool(&br, &bt) - c.to_world(p)).norm() < 1e-4, "{p}");
        }
        // With noise: residual near the noise, mapped tool point within a millimetre.
        let mut sim = SimEe::new(3, 0.5, 0.0);
        let samples: Vec<CalSample> = calibration_grid(&Workspace::default(), V3::from(SIM_TOOL)).iter().map(|&p| {
            let poses: Vec<_> = (0..20).filter_map(|_| sim.body(&pose(V3::from(p)))).collect();
            let (br, bt) = mean_pose(&poses).unwrap();
            CalSample { robot: V3::from(p), body_r: br, body_t: bt }
        }).collect();
        let c = fit_calibration(&samples, "ee").unwrap();
        // The offset along the body's yaw axis is unobservable (static wrist),
        // so judge what is used: IR tool point vs the mapped reported one.
        let mut worst = 0.0f64;
        let mut clean = SimEe::new(9, 0.0, 0.0);
        for p in [V3::new(230.0, 60.0, 40.0), V3::new(180.0, -120.0, 90.0), V3::new(280.0, 30.0, -20.0)] {
            let (br, bt) = clean.body(&pose(p)).unwrap();
            worst = worst.max((c.tool(&br, &bt) - c.to_world(p)).norm());
        }
        assert!(c.rms_mm < 0.5 && worst < 1.0, "rms {} tool vs mapped {worst:.2} mm", c.rms_mm);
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

    /// Run follow against an arm like the real one: each setpoint starts
    /// executing `delay` ticks later (its queue, ~0.2 s measured), then a
    /// first-order lag (0.15 s). Returns the tool's robot-frame positions.
    /// The bench-measured Dobot at the servo rate: setpoints queue
    /// SIM_DEPTH deep (the controller executes the one taken that many
    /// cycles ago), then its CP planner closes on it with a 60 ms lag.
    /// Streaming a ramp into the real arm this way gave ~130 ms lag.
    const SIM_DEPTH: usize = 3;
    fn run_follow(target: impl Fn(usize) -> V3, start: V3, truth: &Calibration, believed: &Calibration, use_ir: bool, p: &FollowParams, ticks: usize) -> (Vec<V3>, Drift) {
        run_follow_sp(target, start, truth, believed, use_ir, p, ticks).0
    }
    /// The IR fix's age in servo ticks (80 ms, measured live).
    const SIM_IR_DELAY_TICKS: usize = (0.08 / FOLLOW_DT) as usize;

    fn run_follow_sp(target: impl Fn(usize) -> V3, start: V3, truth: &Calibration, believed: &Calibration, use_ir: bool, p: &FollowParams, ticks: usize) -> ((Vec<V3>, Drift), Vec<V3>) {
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let (mut arm, mut sp, mut st, mut drift) = (start, start, FollowState::default(), Drift::default());
        let (mut path, mut sps) = (vec![], vec![start]);
        let mut queue = std::collections::VecDeque::from(vec![start; SIM_DEPTH]);
        // The tracker as in production: constant-velocity Kalman (accel_std
        // 1500, the tracking default) updated on 35 Hz fixes, held between
        // them; the servo reads its latest estimate at 65 Hz.
        let mut kf: Option<crate::tracking::KalmanMarker3D> = None;
        let mut next_fix = 0.0;
        for k in 0..ticks {
            if use_ir { drift.update(truth.to_world(arm), arm, believed, p.drift_gain) }
            // The target as the cameras saw it SIM_IR_DELAY ago (live: 78-84 ms).
            let tw = truth.to_world(target(k.saturating_sub(SIM_IR_DELAY_TICKS))); // true robot frame
            let now = k as f64 * FOLLOW_DT;
            let kf = kf.get_or_insert_with(|| crate::tracking::KalmanMarker3D::new(tw, 1500.0, 0.3));
            let mut fix = None;
            if now >= next_fix { kf.predict(1.0 / 35.0); kf.update(&tw); next_fix += 1.0 / 35.0; fix = Some(kf.position()) }
            let Some(s) = follow_step(fix, arm, FOLLOW_DT, &mut st, &drift, believed, p, &ws, tool) else { queue.push_back(sp); let ex = queue.pop_front().unwrap(); arm += (ex - arm) * (FOLLOW_DT / 0.06).min(1.0); path.push(arm); sps.push(sp); continue };
            if let Some(c) = s.command_robot { sp = c.into(); st.sp = Some(sp) }
            assert!(ws.allows(sp, tool).is_ok(), "streamed an unreachable setpoint {sp}");
            queue.push_back(sp);
            let executing = queue.pop_front().unwrap();
            arm += (executing - arm) * (FOLLOW_DT / 0.06).min(1.0);
            path.push(arm); sps.push(sp);
        }
        ((path, drift), sps)
    }

    /// A target moving at 100 mm/s: the prediction (tracker velocity x the
    /// arm's delay) keeps the hold distance while it moves; without it the
    /// arm trails by the delay (~13 mm at 100 mm/s, more with the lag).
    #[test]
    fn follow_tracks_a_moving_target_closely() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let worst = |p: &FollowParams| {
            // Dot sweeps along y at 100 mm/s, level with the tool, the hold
            // distance out along x (the bearing): scored on the radial distance.
            let target = |k: usize| V3::new(290.0, -80.0 + 100.0 * FOLLOW_DT * k as f64, 0.0);
            let (path, _) = run_follow(target, V3::new(290.0 - p.distance_mm, -80.0, 0.0), &id, &id, false, p, 150);
            (60..150).map(|k| { let d = path[k] - target(k); (V3::new(d.x, d.y, 0.0).norm() - p.distance_mm).abs() + d.z.abs() }).fold(0.0, f64::max)
        };
        let (with, without) = (worst(&FollowParams::default()), worst(&FollowParams { arm_delay_s: 0.0, ..FollowParams::default() }));
        eprintln!("moving dot: worst hold error {with:.1} mm with prediction, {without:.1} without");
        // 2.2 mm with the arm + IR lead; IR lead 0 (fixes 80 ms old, not
        // predicted across) -> 5.9.
        assert!(with < 3.5, "holding error while the dot moves: {with:.1} mm");
        assert!(without > with + 4.0, "prediction made no difference ({without:.1} vs {with:.1} mm): the test can't see it");
    }

    /// Z on its own: the dot moves only up and down; the tool follows it in
    /// height with no horizontal motion at all (separate channels).
    #[test]
    fn follow_tracks_height_alone_without_moving_horizontally() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams::default();
        let target = |k: usize| V3::new(290.0, 0.0, 30.0 * (2.0 * std::f64::consts::PI * 0.4 * k as f64 * FOLLOW_DT).sin());
        let start = V3::new(290.0 - p.distance_mm, 0.0, 0.0);
        let (path, _) = run_follow(target, start, &id, &id, false, &p, 400);
        let z_err = (100..400).map(|k| (path[k].z - target(k).z).abs()).fold(0.0, f64::max);
        let xy_move = path.iter().map(|a| V3::new(a.x - start.x, a.y - start.y, 0.0).norm()).fold(0.0, f64::max);
        eprintln!("height-only dot (30 mm, 0.4 Hz): worst z error {z_err:.1} mm, horizontal motion {xy_move:.2} mm");
        assert!(z_err < 5.0, "height error {z_err:.1} mm following a 30 mm, 0.4 Hz bob");
        assert!(xy_move < 0.5, "moved {xy_move:.2} mm horizontally for a height-only target");
    }

    /// The integral removes a standing offset the controller leaves (here
    /// the arm sags 4 mm below every setpoint).
    #[test]
    fn follow_integral_removes_a_standing_offset() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let run = |p: &FollowParams| {
            let target = V3::new(290.0, 0.0, 20.0);
            let (mut arm, mut st) = (V3::new(290.0 - p.distance_mm, 0.0, 20.0), FollowState::default());
            let mut queue = std::collections::VecDeque::from(vec![arm; SIM_DEPTH]);
            for _ in 0..800 {
                let s = follow_step(Some(target), arm, FOLLOW_DT, &mut st, &Drift::default(), &id, p, &ws, tool).unwrap();
                if let Some(c) = s.command_robot { st.sp = Some(c.into()) }
                queue.push_back(st.sp.unwrap_or(arm) - V3::new(0.0, 0.0, 4.0));
                let ex = queue.pop_front().unwrap();
                arm += (ex - arm) * (FOLLOW_DT / 0.06).min(1.0);
            }
            (arm.z - 20.0).abs()
        };
        let (with_i, p_only) = (run(&FollowParams::default()), run(&FollowParams { ki: 0.0, ..FollowParams::default() }));
        eprintln!("4 mm sag: height error {with_i:.2} mm with I, {p_only:.2} without");
        assert!(with_i < 0.5, "standing height error with I: {with_i:.2} mm");
        assert!(p_only > 2.0, "P alone removed the sag ({p_only:.2} mm): the test can't see the I term");
    }

    /// A step in the target: the tool converges to the hold distance
    /// without overshoot and without moving backwards, at the speed limit.
    #[test]
    fn follow_converges_smoothly_without_overshoot() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams::default();
        let start = V3::new(230.0, -60.0, 0.0);
        let target = V3::new(230.0, 60.0 + p.distance_mm, 0.0); // hold point (230, 60, 0): 120 mm away
        let ((path, _), sps) = run_follow_sp(|_| target, start, &id, &id, false, &p, 300);
        let v: Vec<f64> = sps.windows(2).map(|w| (w[1] - w[0]).norm() / FOLLOW_DT).collect();
        assert!(v.iter().all(|s| *s <= p.max_speed_mm_s + 1e-6), "setpoint speed {:.0} mm/s", v.iter().cloned().fold(0.0, f64::max));
        let ys: Vec<f64> = path.iter().map(|a| a.y).collect();
        let end = *path.last().unwrap();
        assert!(((end - target).norm() - p.distance_mm).abs() < 1.5, "holds {:.1} mm", (end - target).norm());
        // 1 mm: the I term trims the last ~1 mm the arm leaves (the
        // controller's own repeatability is ~0.2 mm; the ramp of the old
        // 20 Hz loop overshot 0); it settles back with no oscillation.
        let over = ys.iter().cloned().fold(f64::MIN, f64::max) - 60.0;
        assert!(over <= 1.0, "overshot {over:.1} mm");
        let peak = ys.iter().cloned().enumerate().fold((0, f64::MIN), |a, (i, y)| if y > a.1 { (i, y) } else { a }).0;
        let back = ys[..peak].windows(2).map(|w| w[0] - w[1]).fold(0.0, f64::max);
        assert!(back < 0.3, "moved backwards {back:.2} mm on the way (dither)");
        let after = &ys[peak..];
        let rebound = after.iter().cloned().fold(f64::MAX, f64::min);
        eprintln!("step: overshoot {over:.2} mm, lowest after the peak {:.2} mm below the goal", 60.0 - rebound);
        assert!(60.0 - rebound < 0.5, "rang after the peak: dipped {:.2} mm below the goal", 60.0 - rebound);
    }

    /// A target above and beside the tool: the tool rises to the target's
    /// height and closes the horizontal gap to the hold distance.
    #[test]
    fn follow_matches_the_target_height_and_closes_the_horizontal_gap() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams::default();
        let start = V3::new(230.0, -60.0, 0.0);
        let target = V3::new(230.0, 120.0, 60.0); // 180 mm away in y, 60 mm higher
        let (path, _) = run_follow(|_| target, start, &id, &id, false, &p, 200);
        let end = *path.last().unwrap();
        assert!((end.z - target.z).abs() < 1.5, "z {:.1}, target {:.1}", end.z, target.z);
        let flat = V3::new(end.x - target.x, end.y - target.y, 0.0).norm();
        assert!((flat - p.distance_mm).abs() < 1.5, "horizontal {flat:.1} mm");
        assert!(end.y < target.y, "crossed to the far side of the target");
    }

    /// Gain sweep over the five behaviours the tests check (run by hand:
    /// cargo test -p mocap-io follow_gain_sweep -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn follow_gain_sweep() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let score = |p: &FollowParams| {
            let target = V3::new(230.0, 60.0 + p.distance_mm, 0.0);
            let (path, _) = run_follow(|_| target, V3::new(230.0, -60.0, 0.0), &id, &id, false, p, 300);
            let over = path.iter().map(|a| a.y - 60.0).fold(f64::MIN, f64::max);
            let mv = |k: usize| V3::new(290.0, -80.0 + 100.0 * FOLLOW_DT * k as f64, 0.0);
            let (b, _) = run_follow(mv, V3::new(290.0 - p.distance_mm, -80.0, 0.0), &id, &id, false, p, 150);
            let hold = (60..150).map(|k| { let d = b[k] - mv(k); (V3::new(d.x, d.y, 0.0).norm() - p.distance_mm).abs() + d.z.abs() }).fold(0.0, f64::max);
            let zt = |k: usize| V3::new(290.0, 0.0, 30.0 * (2.0 * std::f64::consts::PI * 0.4 * k as f64 * FOLLOW_DT).sin());
            let (c, _) = run_follow(zt, V3::new(290.0 - p.distance_mm, 0.0, 0.0), &id, &id, false, p, 400);
            let zerr = (100..400).map(|k| (c[k].z - zt(k).z).abs()).fold(0.0, f64::max);
            let sag = {
                let target = V3::new(290.0, 0.0, 20.0);
                let (mut arm, mut st) = (V3::new(290.0 - p.distance_mm, 0.0, 20.0), FollowState::default());
                let mut queue = std::collections::VecDeque::from(vec![arm; SIM_DEPTH]);
                for _ in 0..800 {
                    let s = follow_step(Some(target), arm, FOLLOW_DT, &mut st, &Drift::default(), &id, p, &ws, tool).unwrap();
                    if let Some(c) = s.command_robot { st.sp = Some(c.into()) }
                    queue.push_back(st.sp.unwrap_or(arm) - V3::new(0.0, 0.0, 4.0));
                    let ex = queue.pop_front().unwrap();
                    arm += (ex - arm) * (FOLLOW_DT / 0.06).min(1.0);
                }
                (arm.z - 20.0).abs()
            };
            (over, hold, zerr, sag)
        };
        let mut rows = vec![];
        for kp in [0.0, 0.1, 0.2, 0.3, 0.5] { for ki in [0.5, 1.0, 2.0, 3.0, 5.0] { for kd in [0.0, 0.01, 0.02, 0.05] {
            let p = FollowParams { kp, ki, kd, ..FollowParams::default() };
            let (o, h, z, s) = score(&p);
            rows.push((o, h, z, s, kp, ki, kd));
        } } }
        rows.retain(|r| r.0 < 1.5 && r.3 < 0.5);
        rows.sort_by(|a, b| (a.1 + a.2).total_cmp(&(b.1 + b.2)));
        for r in rows.iter().take(12) { eprintln!("kp {:.2} ki {:.1} kd {:.2} | step overshoot {:.2} | moving-dot hold {:.1} | z bob {:.1} | sag left {:.2}", r.4, r.5, r.6, r.0, r.1, r.2, r.3) }
    }

    /// Noisy IR on a still target: the arm holds instead of chasing the noise.
    #[test]
    fn follow_ignores_ir_jitter() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams::default();
        // Gaussian, std 0.15 mm per axis: the noise measured on still dots
        // live (0.10-0.17 mm), through the 35 Hz tracker and the 80 ms IR
        // delay. Wander = rms of the arm about its mean, over 12 noise seeds
        // (a single seed's peak is luck). Lead 0 -> 0.21 mm (lead noise is
        // what feed-forward costs).
        let wander = |p: &FollowParams| {
            let mut v: Vec<f64> = (1..=12u64).map(|s0| {
                let mut seed = s0 * 7919;
                let mut g = || { let mut s = 0.0; for _ in 0..12 { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); s += (seed >> 11) as f64 / (1u64 << 53) as f64; } s - 6.0 };
                let noise: Vec<V3> = (0..400).map(|_| V3::new(g(), g(), g()) * 0.15).collect();
                let base = V3::new(230.0, 60.0 + p.distance_mm, 0.0);
                let (path, _) = run_follow(|k| base + noise[k], V3::new(230.0, 60.0, 0.0), &id, &id, false, p, 400);
                let tail = &path[200..];
                let mean = tail.iter().fold(V3::zeros(), |a, b| a + b) / tail.len() as f64;
                (tail.iter().map(|a| (a - mean).norm_squared()).sum::<f64>() / tail.len() as f64).sqrt()
            }).collect();
            v.sort_by(f64::total_cmp);
            v[6]
        };
        let w = wander(&p);
        eprintln!("still dot: arm wander rms {w:.2} mm on 0.15 mm IR noise");
        assert!(w < 0.35, "arm wanders {w:.2} mm rms on 0.15 mm IR noise");
    }

    /// IR closes the loop on a biased calibration: the drift term is the
    /// integral action. Without it the same bias holds the wrong distance.
    #[test]
    fn follow_holds_distance_despite_calibration_bias() {
        let truth = cal(rot(-20.0, 0.0), V3::new(100.0, -50.0, 0.0));
        let mut biased = truth.clone();
        biased.t = (V3::from(truth.t) + V3::new(15.0, -10.0, 5.0)).into(); // 19 mm wrong
        let p = FollowParams::default();
        let target = V3::new(210.0, 30.0, 40.0); // true robot frame
        let flat = |a: V3| { let d = a - target; V3::new(d.x, d.y, 0.0).norm() };
        let (path, drift) = run_follow(|_| target, V3::new(200.0, -80.0, 60.0), &truth, &biased, true, &p, 400);
        let held = flat(*path.last().unwrap());
        assert!((held - p.distance_mm).abs() <= p.deadband_mm + 0.5, "held {held:.2} mm");
        assert!((drift.0.norm() - V3::new(15.0, -10.0, 5.0).norm()).abs() < 0.5, "drift {:.2} mm", drift.0.norm());
        let (open, _) = run_follow(|_| target, V3::new(200.0, -80.0, 60.0), &truth, &biased, false, &p, 400);
        let end = *open.last().unwrap();
        assert!((flat(end) - p.distance_mm).abs() > 4.0 || (end.z - target.z).abs() > 4.0, "bias had no effect: the test can't see the IR term");
    }

    /// The hold point is level with the target, `d` out horizontally. Out
    /// of reach: still level and at `d` (another bearing on the circle), the
    /// bearing nearest the ideal; brute force agrees.
    #[test]
    fn hold_point_is_level_with_the_target_at_the_hold_distance() {
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let d = 120.0;
        let t2 = V3::new(230.0, 120.0, 0.0);
        assert_eq!(hold_point(t2, -V3::y(), d, &ws, tool, V3::new(250.0, 0.0, 0.0)), t2 - V3::y() * d, "reachable ideal = itself");
        let t = V3::new(150.0, 0.0, 40.0);
        let dir = -V3::x(); // ideal (30, 0, 40): inside the base, unreachable
        assert!(ws.allows(t + dir * d, tool).is_err());
        let g = hold_point(t, dir, d, &ws, tool, V3::new(250.0, 0.0, 0.0));
        assert!((g.z - t.z).abs() < 1e-9, "not level: {:.1} vs {:.1}", g.z, t.z);
        assert!((V3::new(g.x - t.x, g.y - t.y, 0.0).norm() - d).abs() < 1e-6, "not at the hold distance");
        assert!(ws.allows(g, tool).is_ok());
        let off = |p: V3| { let v = V3::new(p.x - t.x, p.y - t.y, 0.0).normalize(); v.dot(&dir).clamp(-1.0, 1.0).acos().to_degrees() };
        let best = (0..3600).map(|k| { let a = (k as f64 / 10.0).to_radians(); t + V3::new(a.cos(), a.sin(), 0.0) * d })
            .filter(|p| ws.allows(*p, tool).is_ok()).map(off).fold(f64::MAX, f64::min);
        assert!(off(g) <= best + 1.0, "bearing {:.1} deg off the ideal vs best {best:.1}", off(g));
    }

    /// Target beside the base: the hold point is out of reach. The arm ends
    /// at the nearest reachable hold point and never streams an unreachable one.
    #[test]
    fn follow_holds_the_nearest_reachable_point_when_the_ideal_is_out_of_reach() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let (ws, tool, p) = (Workspace::default(), V3::from(SIM_TOOL), FollowParams { distance_mm: 120.0, ..FollowParams::default() });
        let t = V3::new(150.0, -40.0, 40.0);
        let start = V3::new(134.0, 157.0, 94.0);
        let side = V3::new(start.x - t.x, start.y - t.y, 0.0).normalize();
        assert!(ws.allows(t + side * p.distance_mm, tool).is_err(), "the first hold point is reachable: test doesn't exercise the limit");
        let (path, _) = run_follow(|_| t, start, &id, &id, false, &p, 300);
        let end = *path.last().unwrap();
        assert!((end.z - t.z).abs() < 1.5, "not level with the target: z {:.1} vs {:.1}", end.z, t.z);
        let flat = V3::new(end.x - t.x, end.y - t.y, 0.0).norm();
        assert!((flat - p.distance_mm).abs() < 2.0, "holds {flat:.1} mm horizontally, not the hold distance");
    }

    /// A dot far outside the reach (beside the base, too high): the arm
    /// still follows it, to the closest point it can be, without ever
    /// streaming an unreachable setpoint (run_follow asserts that). As the
    /// dot moves back into reach the arm closes in.
    #[test]
    fn follow_tracks_to_the_closest_reachable_point_when_the_dot_is_out_of_range() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let p = FollowParams { distance_mm: 40.0, ..FollowParams::default() };
        // 600 mm out (reach is ~330): the arm stretches toward it, level as far as it can.
        let far = V3::new(600.0, 100.0, 0.0);
        let (path, _) = run_follow(|_| far, V3::new(230.0, 0.0, 0.0), &id, &id, false, &p, 300);
        let end = *path.last().unwrap();
        let u = V3::new(far.x, far.y, 0.0).normalize();
        let toward = u.dot(&V3::new(end.x, end.y, 0.0).normalize());
        // The farthest the arm reaches on that bearing, at any height (brute force).
        let reach = (0..400).map(|r| u * r as f64).filter(|q| (-130..200).any(|z| ws.allows(V3::new(q.x, q.y, z as f64), tool).is_ok())).map(|q| q.norm()).fold(0.0, f64::max);
        assert!(V3::new(end.x, end.y, 0.0).norm() > reach - 3.0 && toward > 0.98, "not stretched toward the far dot: {end:?}, reach there {reach:.0}");
        assert!(ws.allows(end, tool).is_ok());
        // Far above (z 400): the tool rises as high as it can and stays under the dot.
        let high = V3::new(250.0, 0.0, 400.0);
        let (path, _) = run_follow(|_| high, V3::new(230.0, 0.0, 0.0), &id, &id, false, &p, 600);
        let end = *path.last().unwrap();
        // As high as it can get from there: a straight 3 mm climb is out of reach.
        assert!(ws.allows(end + V3::z() * 3.0, tool).is_err(), "z {:.0}: could still climb toward the dot", end.z);
        assert!(end.z > 100.0, "barely rose toward a dot at z 400: {end:?}");
        // Comes back in: the dot returns into reach and the arm holds it again.
        let back = |k: usize| if k < 150 { far } else { V3::new(290.0, 0.0, 20.0) };
        let (path, _) = run_follow(back, V3::new(230.0, 0.0, 0.0), &id, &id, false, &p, 400);
        let end = *path.last().unwrap();
        let d = end - V3::new(290.0, 0.0, 20.0);
        assert!((V3::new(d.x, d.y, 0.0).norm() - p.distance_mm).abs() < 1.5 && d.z.abs() < 1.5, "didn't come back to the hold point: {end:?}");
    }

    /// Z and XY are separate signals: a dot moving fast only sideways
    /// leaves the tool's height alone, and a dot moving only up and down
    /// leaves its horizontal position alone (through the tracker, the
    /// prediction, the limiter and the PID).
    #[test]
    fn follow_xy_and_z_are_independent_channels() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let start = V3::new(200.0, 0.0, 0.0);
        let w = |k: usize| k as f64 * FOLLOW_DT * 2.0 * std::f64::consts::PI;
        // The same vertical motion, alone and with a big fast sideways sweep:
        // the tool's height must follow the same path either way (and the
        // reverse for xy).
        let up = |k: usize| 25.0 * (w(k) * 0.6).sin();
        // Well inside the reach: at its edge the envelope pinches xy at the
        // dot's height, which is geometry, not cross-talk (a 25 mm sweep at
        // r 261 / z 26 read 0.8 mm "leak"; the same sweep 20 mm wide, 0.00).
        let side = |k: usize| V3::new(200.0 + 20.0 * (w(k) * 0.9).sin(), 70.0 * (w(k) * 0.9).cos() - 70.0, 0.0);
        let still = start;
        let (ws, tool) = (Workspace::default().inset(5.0, 15.0), V3::from(SIM_TOOL));
        for k in 0..500 { let s = side(k); let q = V3::new(s.x, s.y, up(k)); assert!(ws.allows(q, tool).is_ok(), "test path leaves the reach at {q:?}") }
        let (z_alone, _) = run_follow(|k| V3::new(still.x, still.y, up(k)), start, &id, &id, false, &p, 500);
        let (z_mixed, _) = run_follow(|k| { let s = side(k); V3::new(s.x, s.y, up(k)) }, start, &id, &id, false, &p, 500);
        let dz = z_alone.iter().zip(&z_mixed).skip(60).map(|(a, b)| (a.z - b.z).abs()).fold(0.0, f64::max);
        let (xy_alone, _) = run_follow(|k| { let s = side(k); V3::new(s.x, s.y, 0.0) }, start, &id, &id, false, &p, 500);
        let dxy = xy_alone.iter().zip(&z_mixed).skip(60).map(|(a, b)| V3::new(a.x - b.x, a.y - b.y, 0.0).norm()).fold(0.0, f64::max);
        eprintln!("cross-talk: z path differs by {dz:.2} mm with a sideways sweep, xy path by {dxy:.2} mm with a vertical one");
        assert!(dz < 0.5 && dxy < 0.5, "channels leak: z {dz:.2}, xy {dxy:.2} mm");
    }

    /// Starting at the edge (J3 88°, where J3 lost steps twice), follow
    /// with the inset envelope walks the arm back inside it and never
    /// returns to the edge, even for a dot sitting right there.
    #[test]
    fn follow_from_the_edge_walks_back_inside_the_inset() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let (ws, tool) = (Workspace::default().inset(5.0, 15.0), V3::from(SIM_TOOL));
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let edge = V3::new(61.0, 135.0, -40.0); // J 66/38/88 on the real arm
        assert!(ws.allows(edge, tool).is_err() && reach(edge, tool).is_some());
        let mut st = FollowState::default();
        let (mut arm, mut worst) = (edge, 0.0_f64);
        for k in 0..400 {
            let s = follow_step(Some(edge), arm, FOLLOW_DT, &mut st, &Drift::default(), &id, &p, &ws, tool).unwrap();
            if let Some(c) = s.command_robot { arm = V3::from(c) }
            let j = joints_for(arm, tool).expect("left the hard limits");
            if k > 100 { worst = worst.max(j[2]) }
        }
        // On the inset's edge at most (the deadband stops it within 1 mm of a
        // goal that sits on the boundary): 0.2° of slack.
        assert!(Workspace::default().inset(4.8, 14.0).allows(arm, tool).is_ok(), "still outside the inset at {arm:?}");
        assert!(worst <= EE_J3_MAX_DEG - LIMIT_MARGIN_DEG - 4.8, "J3 back at {worst:.1}°");
    }

    /// The recorded run: dot ~400 mm out (beyond the reach), moving up and
    /// down 0..200 mm. The tool must track its height (as far as the arm
    /// reaches at that stretch), not sit at z ~0 where full stretch is.
    /// Before: tool z -11..9 while the dot went -75..225.
    #[test]
    fn follow_matches_height_first_when_the_dot_is_out_of_reach() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let (ws, tool) = (Workspace::default(), V3::from(SIM_TOOL));
        let dot = |k: usize| V3::new(400.0, 50.0, 100.0 + 90.0 * (k as f64 * FOLLOW_DT * 2.0 * std::f64::consts::PI * 0.2).sin());
        let (path, _) = run_follow(dot, V3::new(250.0, 0.0, 0.0), &id, &id, false, &p, 900);
        // Each tick past warm-up: the tool's height vs the closest reachable
        // height to the dot's anywhere on the dot's bearing.
        let u = V3::new(400.0, 50.0, 0.0).normalize();
        let best_z = |z: f64| (0..80).flat_map(|r| (-70..=110).map(move |k| (r, 2.0 * k as f64))).map(|(r, zz)| V3::new(u.x * 5.0 * r as f64, u.y * 5.0 * r as f64, zz))
            .filter(|q| ws.allows(*q, tool).is_ok()).map(|q| q.z).min_by(|a, b| (a - z).abs().total_cmp(&(b - z).abs())).unwrap();
        let worst = (300..900).step_by(20).map(|k| (path[k].z - best_z(dot(k).z)).abs()).fold(0.0, f64::max);
        let span = path[300..].iter().map(|q| q.z).fold(f64::MIN, f64::max) - path[300..].iter().map(|q| q.z).fold(f64::MAX, f64::min);
        eprintln!("out-of-reach dot rising 10..190: tool z span {span:.0} mm, worst gap to the best reachable height {worst:.1} mm");
        assert!(span > 100.0, "tool height barely moved ({span:.0} mm) with a dot sweeping 180 mm");
        assert!(worst < 15.0, "tool height {worst:.1} mm off the closest reachable height");
    }

    /// The servo runs ~3x faster than the cameras: between fixes the target
    /// estimator carries the dot forward, so the setpoint moves every cycle
    /// instead of in a 35 Hz staircase (the "choppy" feel).
    #[test]
    fn follow_setpoint_is_smooth_between_camera_fixes() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let dot = |k: usize| V3::new(250.0, -60.0 + 120.0 * FOLLOW_DT * k as f64, 0.0); // 120 mm/s
        let ((_, _), sps) = run_follow_sp(dot, V3::new(250.0, -60.0, 0.0), &id, &id, false, &p, 200);
        let steps: Vec<f64> = sps.windows(2).skip(80).take(100).map(|w| (w[1].y - w[0].y)).collect();
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        let rough = (steps.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / steps.len() as f64).sqrt();
        let still = steps.iter().filter(|s| s.abs() < 0.05).count();
        eprintln!("setpoint per-cycle step {mean:.2} mm, spread {rough:.2} mm, cycles not moving {still}/100");
        assert!(still < 5 && rough < 0.4 * mean, "setpoint moves in a staircase: spread {rough:.2} mm on {mean:.2}, {still} cycles still");
    }

    /// A slow bob (25 mm, 0.4 Hz: speed sweeps 0..63 mm/s through the
    /// velocity-noise band): the setpoint stays a smooth curve. The old hard
    /// 30-60 mm/s fade switched the prediction in and out every half-cycle
    /// (1.9 mm bumps, the "choppy" z on the real arm).
    #[test]
    fn follow_setpoint_is_smooth_through_the_velocity_noise_band() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let w = 2.0 * std::f64::consts::PI * 0.4;
        let dot = |k: usize| V3::new(250.0, 0.0, 25.0 * (w * k as f64 * FOLLOW_DT).sin());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let ((_, _), sps) = run_follow_sp(dot, V3::new(250.0, 0.0, 0.0), &id, &id, false, &p, 900);
        let ks: Vec<usize> = (200..900).collect();
        let cols = |k: usize| { let tt = k as f64 * FOLLOW_DT; [1.0, (w * tt).sin(), (w * tt).cos(), (2.0 * w * tt).sin(), (2.0 * w * tt).cos()] };
        let a = nalgebra::DMatrix::from_fn(ks.len(), 5, |i, j| cols(ks[i])[j]);
        let b = nalgebra::DVector::from_fn(ks.len(), |i, _| sps[ks[i]].z);
        let r = b.clone() - a.clone() * a.svd(true, true).solve(&b, 1e-9).unwrap();
        let rough = (r.norm_squared() / ks.len() as f64).sqrt();
        eprintln!("slow bob: setpoint roughness {rough:.2} mm (residual after a sine fit)");
        assert!(rough < 1.0, "setpoint bumps through the velocity band: {rough:.2} mm");
    }

    /// A hand reversing hard (200 mm/s out, 200 mm/s back, instantly): the
    /// lead carries the arm past the turn by about speed x lead (~26 mm at
    /// 200 mm/s x 0.13 s - the price of no lag the rest of the time); it
    /// must not coast further, and must settle back on the dot (the swerve
    /// must not read as a new dot and reset the estimator).
    #[test]
    fn follow_keeps_up_with_a_sharp_reversal() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        // y: 0 -> 60 at 200 mm/s, then straight back at 200 mm/s (a 400 mm/s velocity flip).
        let y = |k: usize| { let tt = k as f64 * FOLLOW_DT; if tt < 0.3 { 200.0 * tt } else { (60.0 - 200.0 * (tt - 0.3)).max(0.0) } };
        let dot = |k: usize| V3::new(250.0, -30.0 + y(k), 0.0);
        let (path, _) = run_follow(dot, V3::new(250.0, -30.0, 0.0), &id, &id, false, &p, 140);
        let peak = path.iter().map(|q| q.y).fold(f64::MIN, f64::max);
        let end = (path[139] - dot(139)).norm();
        eprintln!("reversal: peak {peak:.1} (dot turned at 30.0), error {end:.1} mm 0.8 s after it stopped");
        assert!(peak < 30.0 + 200.0 * p.arm_delay_s + 2.0, "overshot the turn by {:.1} mm (lead alone: {:.0})", peak - 30.0, 200.0 * p.arm_delay_s);
        assert!(end < 6.0, "still {end:.1} mm behind after the turn");
    }

    /// The fitted end effector's J3 limit is in the default envelope: the
    /// poses where J3 lost steps (J 66/38/88, 66/40/83, 2/26/80, recorded)
    /// are out of follow's reach now, with margin.
    #[test]
    fn default_envelope_keeps_the_end_effector_off_the_forearm() {
        let tool = V3::from(SIM_TOOL);
        let inner = Workspace::default().inset(5.0, 15.0);
        for (x, y, z) in [(61.0, 135.0, -40.0), (67.0, 148.0, -50.0), (143.0, 5.0, -23.0)] {
            let p = V3::new(x, y, z);
            if let Ok(j) = inner.allows(p, tool) { panic!("{p:?} allowed at J3 {:.0}", j[2]) }
        }
        for x in (0..=350).step_by(10) { for z in (-140..=200).step_by(5) {
            if let Ok(j) = inner.allows(V3::new(x as f64, 0.0, z as f64), tool) { assert!(j[2] <= EE_J3_MAX_DEG - LIMIT_MARGIN_DEG - 5.0 + 1e-6, "J3 {:.1}", j[2]) }
        } }
    }

    /// The controller's planner can hang on a tiny CP move (every reversal
    /// of a slow bob makes some): follow never sends a point closer than
    /// MIN_CP_STEP_MM to the last one, inside the reach.
    #[test]
    fn follow_never_sends_a_tiny_cp_step() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let dot = |k: usize| V3::new(250.0, 0.0, 25.0 * (k as f64 * FOLLOW_DT * 2.0 * std::f64::consts::PI * 0.4).sin());
        let ((_, _), sps) = run_follow_sp(dot, V3::new(250.0, 0.0, 0.0), &id, &id, false, &p, 600);
        let mut sent = sps.clone(); sent.dedup_by(|a, b| (*a - *b).norm() < 1e-9);
        let tiny = sent.windows(2).map(|w| (w[1] - w[0]).norm()).fold(f64::MAX, f64::min);
        eprintln!("smallest CP step sent: {tiny:.3} mm over {} points", sent.len());
        assert!(tiny >= MIN_CP_STEP_MM - 1e-9, "sent a {tiny:.3} mm CP step");
    }

    /// Follow's inset envelope: every point it allows is inside the normal
    /// one with 5° to spare on each joint and the parallelogram.
    #[test]
    fn follow_inset_keeps_clear_of_every_limit() {
        let ws = Workspace::default();
        let inner = ws.inset(5.0, 15.0);
        let tool = V3::from(SIM_TOOL);
        let mut n = 0;
        for x in (0..=350).step_by(10) { for y in (-350..=350).step_by(20) { for z in (-140..=200).step_by(10) {
            let p = V3::new(x as f64, y as f64, z as f64);
            if let Ok(j) = inner.allows(p, tool) {
                n += 1;
                for k in 0..3 { assert!(j[k] >= JOINT_LIMITS[k][0] + 6.9 && j[k] <= JOINT_LIMITS[k][1] - 6.9, "{p}: J{} {:.1}", k + 1, j[k]) }
                let e = j[2] - j[1];
                assert!(e >= ELBOW_MIN_DEG + 4.9 && e <= ELBOW_MAX_DEG - 4.9, "{p}: J3-J2 {e:.1}");
                assert!(ws.allows(p, tool).is_ok());
            }
        } } }
        assert!(n > 1000, "inset envelope nearly empty ({n} points)");
    }

    /// The printed base rim: never below rim height within its radius,
    /// whatever the joints can reach; outside the radius only the floor.
    #[test]
    fn no_go_zone_keeps_the_tool_off_the_base_rim() {
        let ws = Workspace::default();
        let tool = V3::from(SIM_TOOL);
        for p in [V3::new(110.0, 20.0, -100.0), V3::new(80.0, 70.0, ws.no_go_z_mm - 1.0), V3::new(115.0, 0.0, ws.no_go_z_mm - 0.1)] {
            assert!(ws.allows(p, tool).unwrap_err().contains("no-go"), "{p}");
        }
        assert!(ws.allows(V3::new(230.0, 0.0, -110.0), tool).is_ok(), "outside the zone the floor applies, not the rim: {:?}", ws.allows(V3::new(230.0, 0.0, -110.0), tool));
    }

    #[test]
    fn alarm_bits_decode_little_endian_per_byte() {
        // The ALARM Description's worked example: bits 0 and 67 = reset + J2 negative limit.
        let mut b = [0u8; 16];
        b[0] = 0x01; b[8] = 0x08;
        assert_eq!(alarm_bits(&b), [0x00, 0x43]);
        assert_eq!(alarm_name(0x43), ("limit", "J2 at its lower limit"));
        assert_eq!(alarm_name(0x51).0, "lost_step");
        // Seen on the bench before a Home: [80, 81, 82].
        assert!([80u8, 81, 82].iter().all(|c| alarm_name(*c).0 == "lost_step"));
    }
}
