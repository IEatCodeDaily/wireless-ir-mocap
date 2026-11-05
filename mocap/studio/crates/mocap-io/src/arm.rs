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
    /// Scale point-to-point velocity and acceleration (1..100 %) now.
    fn set_speed(&mut self, _pct: f64) -> Result<()> { Ok(()) }
    /// Controller path-planner acceleration for streamed (CP) moves, mm/s².
    fn set_cp_accel(&mut self, _mm_s2: f64) -> Result<()> { Ok(()) }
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
pub struct Dobot { port: std::io::BufReader<Box<dyn serialport::SerialPort>>, last_queued: u64, seen_index: u64, j4: f64, speed_pct: f64, lost_step_deg: f64, cp_accel: f64, stall: Stall, sent: std::collections::VecDeque<(u64, [f64; 3])> }
/// Setpoints the follow loop keeps queued ahead of the arm (see `servo`).
const SERVO_DEPTH: u64 = 3;
/// The CP planner can hang on a queued point (live: 10 s, the pose frozen
/// while follow kept sending; bench: 0.1-3 s). A streamed point takes
/// ~10-40 ms, so a queue index unchanged this long with points waiting, the
/// pose within STALL_CREEP_MM, is a hang: `servo` restarts the queue and
/// streaming carries on. Not "pose frozen": a hung planner can also creep
/// (live: ~2 mm/s for 23 s, off on its own heading until it hit a joint
/// limit), and 0.2 mm let that through. A real point is a few mm at most and
/// moves faster than 5 mm/s.
const SERVO_STALL: Duration = Duration::from_millis(300);
const STALL_CREEP_MM: f64 = 1.5;
#[derive(Default)]
struct Stall(Option<(u64, [f64; 3], Instant)>);
impl Stall {
    /// Points are waiting (`queued` > `index`), the executing index hasn't
    /// moved for SERVO_STALL, and the pose moved less than STALL_CREEP_MM.
    fn check(&mut self, index: u64, queued: u64, xyz: [f64; 3], now: Instant) -> bool {
        if index >= queued { self.0 = None; return false }
        match self.0 {
            Some((i, at, since)) if i == index && (V3::from(at) - V3::from(xyz)).norm() < STALL_CREEP_MM => now - since >= SERVO_STALL,
            _ => { self.0 = Some((index, xyz, now)); false }
        }
    }
}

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
    pub fn open(port: &str, speed_pct: f64, lost_step_deg: f64, cp_accel: f64) -> Result<Self> {
        // Replies are read through a buffer, whatever has arrived per driver
        // call, not a byte per call. (The timeout also bounds writes: 1 ms
        // failed Home with "failed to write whole buffer".)
        let port = std::io::BufReader::with_capacity(256, serialport::new(port, 115_200).timeout(Duration::from_millis(50)).open()?);
        let mut d = Self { port, last_queued: 0, seen_index: 0, j4: 0.0, speed_pct, lost_step_deg, cp_accel, stall: Stall::default(), sent: Default::default() };
        d.init()?;
        Ok(d)
    }

    fn init(&mut self) -> Result<()> {
        let (speed_pct, lost_step_deg, cp_accel, d) = (self.speed_pct, self.lost_step_deg, self.cp_accel, self);
        d.request(Q_CLEAR, RW, &[])?;
        d.request(Q_START, RW, &[])?;
        d.request(PTP_COMMON, RW, &f32s(&[speed_pct, speed_pct]))?;
        d.set_cp_accel(cp_accel)?;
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

/// J4 range MOVJ targets stay inside. The controller refused every MOVJ with
/// J4 at 96.8° and at 138° (alarm 18, "target past a joint limit", bench
/// 2026-10-22), so the end-tool servo's range is about ±90°, not ±150°.
pub const J4_SAFE_DEG: f64 = 85.0;

/// The R a MOVJ to `p` carries (Dobot: R = J1 + J4): J4 stays where it is,
/// pulled back inside ±J4_SAFE_DEG. Holding R itself (the old rule) carried
/// an out-of-range J4 into every later move.
pub fn movj_r(p: [f64; 3], j4: f64) -> f64 { p[1].atan2(p[0]).to_degrees() + j4.clamp(-J4_SAFE_DEG, J4_SAFE_DEG) }

impl Arm for Dobot {
    fn pose(&mut self) -> Result<ArmPose> {
        let v = floats(&self.request(GET_POSE, 0, &[])?);
        if v.len() < 8 { bail!("dobot: short pose reply") }
        self.j4 = v[7];
        Ok(ArmPose { xyz: [v[0], v[1], v[2]], joints: [v[4], v[5], v[6], v[7]] })
    }
    fn move_to(&mut self, p: [f64; 3]) -> Result<()> {
        let mut params = vec![MOVJ_XYZ];
        params.extend(f32s(&[p[0], p[1], p[2], movj_r(p, self.j4)]));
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
        let started = Instant::now();
        let deadline = started + Duration::from_millis(500);
        let (mut pose, mut taken, mut index) = (None, false, false);
        let want = 2 + usize::from(send.is_some());
        for _ in 0..want + 4 {
            let (id, payload) = read_frame(&mut self.port, deadline)?;
            match id {
                GET_POSE => {
                    let v = floats(&payload);
                    if v.len() < 8 { bail!("dobot: short pose reply") }
                    self.j4 = v[7];
                    pose = Some(ArmPose { xyz: [v[0], v[1], v[2]], joints: [v[4], v[5], v[6], v[7]] });
                }
                Q_INDEX => { self.seen_index = u64::from_le_bytes(payload.get(..8).ok_or_else(|| anyhow!("dobot: short queue index"))?.try_into()?); index = true }
                CP => {
                    self.last_queued = u64::from_le_bytes(payload.get(..8).ok_or_else(|| anyhow!("dobot: CP returned no index"))?.try_into()?);
                    taken = true;
                    if let Some(p) = send { self.sent.push_back((self.last_queued, p)); if self.sent.len() > 8 { self.sent.pop_front(); } }
                }
                _ => continue,
            }
            // Every reply asked for, this exchange's own: stopping at the pose
            // left the queue index unread, so `seen_index` went stale and
            // streaming stalled (the next exchange's input flush dropped it).
            if pose.is_some() && index && (taken || send.is_none()) { break }
        }
        let pose = pose.ok_or_else(|| anyhow!("dobot: no pose in servo reply"))?;
        // Diagnostic: a normal exchange is ~10 ms; a slow one is the
        // controller busy (planning), which is when the arm pauses.
        let took = started.elapsed();
        if took > Duration::from_millis(40) {
            let pts: Vec<String> = self.sent.iter().map(|(i, p)| format!("{i}:{:.2},{:.2},{:.2}", p[0], p[1], p[2])).collect();
            tracing::warn!(ms = took.as_millis() as u64, index = self.seen_index, queued = self.last_queued, sent = send.is_some(), taken, pose = ?pose.xyz, points = %pts.join(" "), "dobot: slow servo exchange");
        }
        if self.stall.check(self.seen_index, self.last_queued, pose.xyz, Instant::now()) {
            // The points around the hang (queue index, xyz): what to avoid next time.
            let pts: Vec<String> = self.sent.iter().map(|(i, p)| format!("{i}:{:.2},{:.2},{:.2}", p[0], p[1], p[2])).collect();
            tracing::warn!(index = self.seen_index, queued = self.last_queued, pose = ?pose.xyz, points = %pts.join(" "), "dobot: CP planner stalled; restarting the queue");
            self.stop()?;
        }
        Ok((pose, taken))
    }
    fn idle(&mut self) -> Result<bool> { Ok(self.queue_index()? >= self.last_queued) }
    // Immediate (not queued) command: takes effect on the next PTP move.
    fn set_speed(&mut self, pct: f64) -> Result<()> { self.speed_pct = pct; self.request(PTP_COMMON, RW, &f32s(&[pct, pct])).map(drop) }
    /// CPParams: planned acc = acc = `mm_s2`, junction velocity 800, queued
    /// (non-real-time) planner. Raw bench, noisy 0.4 Hz sine, Studio off:
    /// 800 is the smooth setting: roughness 1.0 vs 1.3 mm at 37 mm amplitude,
    /// slow 5 mm sine stalls 15 % vs 27-100 % of moving time, 0 jumps in 30
    /// runs vs 8 in 100 at 1400. Its cost is top speed: a 1 Hz, 37 mm sine
    /// (230 mm/s) trails by 24 mm at 800, 4 at 1400. Realtime mode (period
    /// 20-50 ms) stalled 29-78 %; switching acc with speed did not help fast
    /// motion; junction velocity 300 froze on noisy streams (earlier bench).
    fn set_cp_accel(&mut self, mm_s2: f64) -> Result<()> {
        self.cp_accel = mm_s2;
        let mut cp = f32s(&[mm_s2, 800.0, mm_s2]);
        cp.push(0);
        self.request(CP_PARAMS, RW, &cp).map(drop)
    }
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
        self.stall = Stall::default();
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

    /// How far `p` is past this envelope: summed degrees past each joint
    /// limit (with the command margin) and the elbow bounds, plus mm below
    /// the floor. 0 = allowed by the joints and floor; None = out of reach.
    pub fn excess(&self, p: V3, tool: V3) -> Option<f64> {
        let j = joints_for(p, tool)?;
        let m = LIMIT_MARGIN_DEG;
        let past = |x: f64, lo: f64, hi: f64| (lo - x).max(0.0) + (x - hi).max(0.0);
        let joints: f64 = (0..3).map(|k| past(j[k], self.joint_limits[k][0] + m, self.joint_limits[k][1] - m)).sum();
        let e = self.elbow_inset_deg;
        Some(joints + past(j[2] - j[1], ELBOW_MIN_DEG + e, ELBOW_MAX_DEG - e) + (self.floor_z_mm - p.z).max(0.0))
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
    /// Acceleration limit of the followed point, mm/s² (each channel).
    pub max_accel_mm_s2: f64,
    /// Fraction of the IR-measured drift absorbed per still tick (0..1].
    pub drift_gain: f64,
    /// Spring stiffness w, 1/s: the followed point is pulled toward the goal
    /// with a = w² e - 2 w v (critically damped; settles in ~4/w s). Higher =
    /// keeps closer, rougher; lower = smoother, trails more.
    pub stiffness: f64,
    /// Aim this far ahead along the target's (faded) velocity, s. 0 = none.
    pub lead_s: f64,
    /// Rest band, mm, per channel (xy, z): once the followed point is within
    /// it of the goal and nearly still, it stops chasing the dot's noise and
    /// holds until the goal is twice this far away. 0 = always chase.
    pub deadband_mm: f64,
}

impl Default for FollowParams {
    fn default() -> Self { Self { distance_mm: 60.0, max_speed_mm_s: 400.0, max_accel_mm_s2: 3000.0, drift_gain: 0.1, stiffness: 10.0, lead_s: 0.1, deadband_mm: 2.0 } }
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

/// The follow envelope as one reachable radius band per height (robot
/// frame, about the J1 axis), plus the J1 bearing limits: built once, then
/// clamping a point into reach is a lookup instead of an IK search. Exact
/// for this arm: at every height the envelope is a single band of radii
/// (probed 0.5 mm x 1 mm over the whole follow envelope), and with the tool
/// on the radial axis reach doesn't depend on the bearing.
/// ponytail: assumes a radial tool offset (|tool.y| small); a sideways tool
/// would need a bearing axis in the table.
#[derive(Debug, Clone)]
pub struct ReachTable { z0: f64, rows: Vec<Option<(f64, f64)>>, j1: (f64, f64), ws: [u64; 7] }

impl ReachTable {
    const DZ: f64 = 1.0;
    const DR: f64 = 0.5;

    fn ws_key(ws: &Workspace) -> [u64; 7] {
        let l = ws.joint_limits;
        [ws.floor_z_mm, ws.no_go_r_mm, ws.no_go_z_mm, l[0][0], l[0][1], l[1][0] + 1000.0 * l[2][0], l[1][1] + 1000.0 * l[2][1] + ws.elbow_inset_deg].map(f64::to_bits)
    }
    /// Still valid for this envelope? Only the envelope is checked. The tool
    /// offset is fixed for a session (a tool swap means a new follow, and
    /// `prepare` builds a fresh table then), but the server re-derives it
    /// from each pose reading, and that wobbles about 3 mm on the real arm.
    /// Keying on it rebuilt the table (~150 ms) every few cycles: the arm
    /// froze ~150 ms three times a second (exact compare: the loop fell to
    /// 6 Hz, a 2 mm tolerance still froze).
    fn fits(&self, ws: &Workspace) -> bool { self.ws == Self::ws_key(ws) }

    pub fn build(ws: &Workspace, tool: V3) -> Self {
        let z0 = ws.floor_z_mm.floor();
        let rows = (0..450).map(|k| {
            let z = z0 + Self::DZ * k as f64;
            let ok: Vec<f64> = (0..=900).map(|i| i as f64 * Self::DR).filter(|r| ws.allows(V3::new(*r, 0.0, z), tool).is_ok()).collect();
            Some((*ok.first()?, *ok.last()?))
        }).collect();
        let m = LIMIT_MARGIN_DEG;
        Self { z0, rows, j1: (ws.joint_limits[0][0] + m, ws.joint_limits[0][1] - m), ws: Self::ws_key(ws) }
    }

    /// The closest reachable point to `p` in (r, z), its bearing kept
    /// (inside the J1 range): the height first (as close to `p.z` as any
    /// band), then the radius into that height's band. `margin` mm inside.
    pub fn clamp(&self, p: V3, margin: f64) -> V3 {
        let band = |z: f64| -> Option<(f64, f64)> {
            let k = ((z - self.z0) / Self::DZ).round();
            if k < 0.0 { return None }
            let (lo, hi) = (*self.rows.get(k as usize)?)?;
            (hi - lo > 2.0 * margin).then_some((lo + margin, hi - margin))
        };
        // Nearest height with a usable band (up to 450 rows; usually the first).
        let z = (0..450).flat_map(|d| [p.z - d as f64 * Self::DZ, p.z + d as f64 * Self::DZ]).find(|z| band(*z).is_some()).unwrap_or(p.z);
        let Some((lo, hi)) = band(z) else { return p };
        let r = p.x.hypot(p.y).clamp(lo, hi);
        let th = p.y.atan2(p.x).to_degrees().clamp(self.j1.0, self.j1.1).to_radians();
        V3::new(r * th.cos(), r * th.sin(), z)
    }
}

/// Follow's state across servo cycles.
#[derive(Debug, Clone)]
pub struct FollowState {
    /// Unit horizontal vector target -> tool: the bearing the tool holds.
    pub dir: V3,
    /// Last setpoint the controller took (robot frame); None = use the pose.
    pub sp: Option<V3>,
    /// The virtual followed point (robot frame) and its velocity: the
    /// spring-damper's state, streamed to the arm as CP points.
    p: Option<V3>,
    v: V3,
    /// Resting inside the deadband, per channel (xy, z).
    rest: [bool; 2],
    clock: f64,
    /// The follow envelope as radius bands per height, built on the first
    /// cycle (and again if the envelope or tool changes): the reach clamp is
    /// then a table lookup, not an IK search on the servo thread.
    reach: Option<ReachTable>,

    /// The target's state, estimated on the arm's side: a constant-velocity
    /// Kalman filter updated on each IR fix (~35 Hz), extrapolated to every
    /// servo cycle (~100 Hz) in between. Without it the goal was a 35 Hz
    /// staircase. (filter, servo clock at the last fix)
    est: Option<(crate::tracking::KalmanMarker3D, f64)>,
}
impl FollowState {
    /// Fresh loop (target lost, re-acquired), same side of the target.
    pub fn keeping_bearing(&self) -> Self { Self { dir: self.dir, reach: self.reach.clone(), ..Self::default() } }

    /// Build the reach table now (~0.1 s), off the servo cycles: call when
    /// follow starts. `follow_step` rebuilds it itself if the envelope or
    /// the tool changes.
    pub fn prepare(&mut self, ws: &Workspace, tool: V3) {
        if !self.reach.as_ref().is_some_and(|r| r.fits(ws)) { self.reach = Some(ReachTable::build(ws, tool)) }
    }

    /// The followed dot changed: drop its estimate (the arm's own state stays).
    pub fn reset_target(&mut self) { self.est = None }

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
    fn default() -> Self { Self { dir: V3::x(), sp: None, p: None, v: V3::zeros(), rest: [false; 2], clock: 0.0, reach: None, est: None } }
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
///   Out of reach: the closest reachable (r, z) on that bearing (`ReachTable`).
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
    let v_r = cal.rot().transpose() * v_w;
    let t_r = cal.to_robot(target - drift.0) + v_r * p.lead_s;
    // The bearing (which side of the target to hold on) comes from the
    // virtual point, not the reported pose (which trails it).
    let base = st.p.unwrap_or(robot_xyz);
    let side = V3::new(base.x - t_r.x, base.y - t_r.y, 0.0);
    if side.norm() > 1.0 { st.dir = side.normalize() }
    // The two channels: z = the dot's height; xy = `distance_mm` out from
    // the dot on the held side. Out of reach: the closest (r, z) the arm
    // has on that bearing, by table (no IK search on the servo thread: the
    // old search took 10-86 ms per cycle whenever the dot was out of reach).
    let h_r = t_r + st.dir * p.distance_mm;
    let desired = cal.to_world(h_r) + drift.0;
    st.prepare(ws, tool);
    let rt = st.reach.as_ref().unwrap();
    let goal = rt.clamp(h_r, 1.0);
    // Virtual spring-damper ("force vector"): a point with mass pulled toward
    // the goal, a = w^2 (goal - p) - 2 w v, critically damped, speed- and
    // acceleration-capped, XY and Z each on their own. Its path is what the
    // arm is sent: smooth by construction (continuous velocity, bounded
    // acceleration) whatever the IR fixes do, because a fix only moves where
    // the spring pulls, never the point itself. The arm's open-loop steppers
    // track CP points well, so no feedback from its pose (a PID on the
    // delayed pose re-injected the target's steps: offline replay of a
    // recorded hand run, path jerk 101 m/s^3 old vs 6-10 spring).
    // No velocity feed-forward: damping toward the dot's estimated velocity
    // carried the point past a stopping dot (the estimate decays after the
    // stop): 18 mm overshoot from 150 mm/s, a reversal back; without it 0.0
    // and 20% less jerk on the recorded hand run. The small lead (lead_s)
    // covers the trailing it costs on a moving dot.
    let (w, amax, vmax) = (p.stiffness, p.max_accel_mm_s2, p.max_speed_mm_s);
    let cap = |x: V3, m: f64| { let n = x.norm(); if n > m { x * (m / n) } else { x } };
    let part = |x: V3, z: bool| if z { V3::new(0.0, 0.0, x.z) } else { V3::new(x.x, x.y, 0.0) };
    let mut v = st.v;
    let mut next = base;
    // Deadband with 2x hysteresis: a still dot's fix noise would otherwise
    // keep the arm creeping at a few mm/s, the Dobot planner's stutter band.
    // At rest the error reads zero, so the spring only bleeds the velocity
    // off (no jump when it wakes). Entry also needs the point nearly still
    // (< REST_V), so a moving or settling arm never parks short.
    const REST_V: f64 = 5.0;
    let db = p.deadband_mm.max(0.0);
    for (i, z) in [false, true].into_iter().enumerate() {
        let e = part(goal - base, z);
        if !(st.rest[i] && e.norm() < 2.0 * db) { st.rest[i] = false }
        let e_used = if st.rest[i] { V3::zeros() } else { e };
        let a = cap(e_used * (w * w) - part(v, z) * (2.0 * w), amax);
        let nv = cap(part(v, z) + a * dt, vmax);
        if z { v.z = nv.z } else { v.x = nv.x; v.y = nv.y }
        next += nv * dt;
        if db > 0.0 && e.norm() < db && nv.norm() < REST_V { st.rest[i] = true }
    }
    // Never leave the envelope: project, and drop the velocity into the wall.
    // Outside it (after a manual move to the edge, or a hair past the floor):
    // a step may only shrink how far past it is, never grow it. (It used to
    // take any step inside the manual's limits, J3 90: from the floor edge a
    // straight run toward an inside goal crossed J3 81 against a configured
    // 80, and J3 lost steps.)
    // Inside: the full step, else its xy or z part alone (slide along the
    // edge), else as far as the straight line stays inside. Only the part of
    // the velocity the envelope cut is dropped.
    let step = next - base;
    let safe = if ws.allows(base, tool).is_err() {
        // The spring's step if it doesn't go further out, else a step of the
        // same length straight down the excess (numeric gradient): the way
        // back in, without crossing a limit to get there.
        let now = ws.excess(base, tool).unwrap_or(f64::INFINITY);
        let ok = |c: &V3| ws.excess(*c, tool).is_some_and(|x| x <= now + 1e-9) && reach(*c, tool).is_some();
        let back = || {
            let h = 0.05;
            let g = V3::from_fn(|i, _| { let mut e = V3::zeros(); e[i] = h; ws.excess(base + e, tool).unwrap_or(now) - ws.excess(base - e, tool).unwrap_or(now) });
            let len = step.norm().max(0.2);
            (g.norm() > 1e-12).then(|| base - g.normalize() * len).filter(ok)
        };
        // Prefer whatever gets back in; a step that only holds the excess
        // (a zero step does) would leave it parked outside forever.
        let cands = [step, part(step, false), part(step, true)].map(|s| base + s);
        cands.iter().copied().find(|c| ok(c) && ws.excess(*c, tool).is_some_and(|x| x < now - 1e-6))
            .or_else(back).or_else(|| cands.iter().copied().find(ok)).unwrap_or(base)
    } else {
        // Inside: the step, kept in reach radially (never a straight
        // Cartesian chord: the reach is a ring round the base, and a chord
        // across its hole parked the arm ~70 mm short of a reachable goal).
        Some(rt.clamp(next, 0.5)).filter(|c| ws.allows(*c, tool).is_ok())
            .or_else(|| ws.nearest(next, base, tool)).unwrap_or(base)
    };
    if (safe - next).norm() > 0.05 {
        let got = (safe - base) / dt;
        if (safe.x - next.x).hypot(safe.y - next.y) > 0.05 { v.x = got.x; v.y = got.y }
        if (safe.z - next.z).abs() > 0.05 { v.z = got.z }
    }
    st.p = Some(safe);
    st.v = v;
    // Never a CP point closer than MIN_CP_STEP_MM to the last one taken: on a
    // tiny move the controller's planner can hang 0.4-3 s, then jump (bench:
    // 2/10 runs of a z sine; 0/10 with this floor). The virtual point keeps
    // moving; it's sent once it is far enough.
    let last = st.sp.unwrap_or(robot_xyz);
    let cmd = ((safe - last).norm() >= MIN_CP_STEP_MM).then_some(safe);
    Some(FollowStep {
        desired_world: desired.into(),
        desired_robot: goal.into(),
        command_robot: cmd.map(Into::into),
        next_vel: [0.0; 3],
        distance_mm: (ee - target).norm(),
        error_mm: (desired - ee).norm(),
        clamped: (goal - h_r).norm() > 1.0,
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
        run_follow_ws(&Workspace::default(), target, start, truth, believed, use_ir, p, ticks)
    }
    /// `run_follow_sp` inside a given envelope (production follows inside `inset(5, 15)`).
    fn run_follow_ws(ws: &Workspace, target: impl Fn(usize) -> V3, start: V3, truth: &Calibration, believed: &Calibration, use_ir: bool, p: &FollowParams, ticks: usize) -> ((Vec<V3>, Drift), Vec<V3>) {
        let (ws, tool) = (*ws, V3::from(SIM_TOOL));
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

    /// A target moving at 100 mm/s: the spring's velocity feed-forward and
    /// lead keep the hold distance while it moves; without them (lead 0 and
    /// a soft spring) it trails.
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
        let (with, without) = (worst(&FollowParams::default()), worst(&FollowParams { lead_s: 0.0, ..FollowParams::default() }));
        eprintln!("moving dot: worst hold error {with:.1} mm with the lead, {without:.1} without");
        // Without feed-forward a critically damped point trails a ramp by
        // 2 v / w (20 mm at 100 mm/s, w 10); the lead covers part of it. The
        // price of never overshooting a stopping dot (see the stop test).
        assert!(with < 28.0, "holding error while the dot moves: {with:.1} mm");
        assert!(without > with + 5.0, "prediction made no difference ({without:.1} vs {with:.1} mm): the test can't see it");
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
        // The spring trades peak error for smoothness: 19 mm at the bob's
        // 75 mm/s peak (no feed-forward; the old lead+PID: 4.0, with 7-15x
        // the path jerk).
        assert!(z_err < 21.0, "height error {z_err:.1} mm following a 30 mm, 0.4 Hz bob");
        assert!(xy_move < 0.5, "moved {xy_move:.2} mm horizontally for a height-only target");
    }


    /// A step in the target: the tool converges to the hold distance
    /// without overshoot and without moving backwards, at the speed limit.
    #[test]
    fn follow_converges_smoothly_without_overshoot() {
        let id = cal(Matrix3::identity(), V3::zeros());
        // The spring law alone: with the deadband on, the point rests up to
        // ~1 mm short by design (follow_deadband_rests_... bounds that).
        let p = FollowParams { deadband_mm: 0.0, ..FollowParams::default() };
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
        // 0.19 with the spring (the old lead+PID: 0.31).
        assert!(w < 0.25, "arm wanders {w:.2} mm rms on 0.15 mm IR noise");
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
        assert!((held - p.distance_mm).abs() <= 1.5, "held {held:.2} mm");
        assert!((drift.0.norm() - V3::new(15.0, -10.0, 5.0).norm()).abs() < 0.5, "drift {:.2} mm", drift.0.norm());
        let (open, _) = run_follow(|_| target, V3::new(200.0, -80.0, 60.0), &truth, &biased, false, &p, 400);
        let end = *open.last().unwrap();
        assert!((flat(end) - p.distance_mm).abs() > 4.0 || (end.z - target.z).abs() > 4.0, "bias had no effect: the test can't see the IR term");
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
        // Hand speeds (~150 mm/s peak): the sweep must stay within what the
        // followed point can do (400 mm/s, 1800 mm/s²), else the speed cap
        // shapes the xy path and it depends on everything (old 500 mm/s
        // sweep: the point ran a different lap each time).
        let side = |k: usize| V3::new(200.0 + 20.0 * (w(k) * 0.4).sin(), 50.0 * (w(k) * 0.4).cos() - 50.0, 0.0);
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
        // The spring trails a dot sweeping 113 mm/s outside the reach (no
        // feed-forward while the goal is clamped): 26 mm worst.
        assert!(worst < 30.0, "tool height {worst:.1} mm off the closest reachable height");
    }

    /// The servo runs ~3x faster than the cameras: between fixes the target
    /// estimator carries the dot forward, so the setpoint moves every cycle
    /// instead of in a 35 Hz staircase (the "choppy" feel).
    #[test]
    fn follow_setpoint_is_smooth_between_camera_fixes() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        // 100 mm/s along y, inside the reach the whole window (y -60..95).
        let dot = |k: usize| V3::new(250.0, -120.0 + 100.0 * FOLLOW_DT * k as f64, 0.0);
        let ((_, _), sps) = run_follow_sp(dot, V3::new(250.0, -120.0, 0.0), &id, &id, false, &p, 200);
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
        // Band off: it flattens each turn by up to its width on purpose,
        // which a sine-fit residual counts as roughness (1.28 mm at 1 mm).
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
    /// followed point carries on past the turn by at most what its speed
    /// allows it to brake (v² / 2 a_max ~ 11 mm at 200 mm/s, 1800 mm/s²) plus
    /// the 80 ms-old fix's lag; it settles back on the dot (the swerve must
    /// not read as a new dot and reset the estimator).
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
        let brake = 200.0f64.powi(2) / (2.0 * p.max_accel_mm_s2) + 200.0 * 0.08;
        assert!(peak < 30.0 + brake + 3.0, "overshot the turn by {:.1} mm (braking + fix age: {brake:.0})", peak - 30.0);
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

    /// Recorded: following from just under the floor edge (z -92, J2 73, J3
    /// 63) toward a dot low on the far side, the spring's straight path ran
    /// through J3 81 (configured limit 80) and J3 lost steps. A step from
    /// outside the envelope may never take any joint further past its limit.
    #[test]
    fn follow_from_outside_never_goes_further_past_a_limit() {
        let tool = V3::new(59.8, 0.2, 0.0);
        let ws = Workspace { joint_limits: [[-90.0, 90.0], [0.0, 85.0], [-10.0, 80.0]], ..Workspace::default() }.inset(5.0, 15.0);
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 0.0, stiffness: 7.0, max_speed_mm_s: 200.0, ..FollowParams::default() };
        let start = V3::new(97.0, 202.0, -93.0);
        assert!(ws.allows(start, tool).is_err(), "the start must be outside the follow envelope");
        let dot = V3::new(250.0, -40.0, -92.0);
        let mut st = FollowState::default();
        let mut arm = start;
        let worst = |x: V3| { let j = joints_for(x, tool).unwrap(); j[2] };
        let mut j3max = worst(start);
        for k in 0..400 {
            let s = follow_step((k % 3 == 0).then_some(dot), arm, FOLLOW_DT, &mut st, &Drift::default(), &id, &p, &ws, tool).unwrap();
            if let Some(c) = s.command_robot { arm = c.into(); st.sp = Some(arm) }
            let j3 = worst(arm);
            assert!(j3 <= j3max.max(80.0 - 5.0 - LIMIT_MARGIN_DEG) + 1e-6, "step {k}: J3 {j3:.2} past {j3max:.2} at {arm:?}");
            j3max = j3max.min(j3.max(80.0 - 5.0 - LIMIT_MARGIN_DEG));
        }
        assert!(ws.allows(arm, tool).is_ok(), "never got back inside: {arm:?} {:?}", ws.allows(arm, tool));
    }

    /// A planner hang (index and pose frozen with points waiting) is caught
    /// after SERVO_STALL; a slow move (pose moving), an empty queue, or an
    /// advancing index is not.
    #[test]
    fn servo_stall_detects_a_frozen_queue_only() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = Stall::default();
        assert!(!s.check(5, 8, [250.0, 0.0, 0.0], at(0)));
        assert!(!s.check(5, 8, [250.0, 0.0, 0.1], at(200)));
        assert!(s.check(5, 8, [250.0, 0.0, 0.1], at(300)), "frozen 300 ms with points waiting");
        let mut s = Stall::default();
        for k in 0..20 { assert!(!s.check(5, 8, [250.0, 0.0, k as f64 * 0.5], at(k * 50)), "pose moving 10 mm/s: a long move, not a hang") }
        // A hung planner creeping 2 mm/s on its own (live, until a joint limit).
        let mut s = Stall::default();
        assert!((0..8).any(|k| s.check(5, 8, [250.0, 0.0, k as f64 * 0.1], at(k * 50))), "a 2 mm/s creep with the index frozen is a hang");
        let mut s = Stall::default();
        for k in 0..20 { assert!(!s.check(5 + k, 8 + k, [250.0, 0.0, 0.0], at(k * 50)), "index advancing") }
        let mut s = Stall::default();
        for k in 0..20 { assert!(!s.check(8, 8, [250.0, 0.0, 0.0], at(k * 50)), "queue empty: idle, not stalled") }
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

    /// A still dot with live-like fix noise: the deadband stops the arm
    /// re-commanding noise (fewer CP points, less motion), while a moving dot
    /// is tracked the same with or without it.
    #[test]
    fn follow_deadband_rests_on_a_still_dot_but_not_a_moving_one() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let mut seed = 99u64;
        let mut g = || { let mut s = 0.0; for _ in 0..12 { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); s += (seed >> 11) as f64 / (1u64 << 53) as f64; } s - 6.0 };
        let noise: Vec<V3> = (0..1200).map(|_| V3::new(g(), g(), g()) * 0.15).collect();
        let still = |db: f64| {
            let p = FollowParams { distance_mm: 0.0, deadband_mm: db, ..FollowParams::default() };
            let ((path, _), sps) = run_follow_sp(|k| V3::new(250.0, 0.0, 0.0) + noise[k], V3::new(250.0, 0.0, 0.0), &id, &id, false, &p, 1200);
            let tail = &sps[300..];
            let sent = tail.windows(2).filter(|w| (w[1] - w[0]).norm() > 1e-9).count();
            let travel: f64 = path[300..].windows(2).map(|w| (w[1] - w[0]).norm()).sum();
            (sent, travel, (path.last().unwrap() - V3::new(250.0, 0.0, 0.0)).norm())
        };
        let ((s0, t0, _), (s2, t2, off2)) = (still(0.0), still(2.0));
        eprintln!("still dot, 0.15 mm noise: CP points {s0} -> {s2}, arm travel {t0:.1} -> {t2:.1} mm, rest offset {off2:.2} mm");
        assert!(s2 * 3 < s0.max(1), "deadband barely cut the commands: {s0} -> {s2}");
        assert!(t2 * 3.0 < t0, "deadband barely cut the motion: {t0:.1} -> {t2:.1} mm");
        assert!(off2 < 2.0, "rested {off2:.2} mm off a still dot");
        let moving = |db: f64| {
            let p = FollowParams { distance_mm: 0.0, deadband_mm: db, ..FollowParams::default() };
            let dot = |k: usize| V3::new(250.0, 40.0 * (k as f64 * FOLLOW_DT * 2.0 * std::f64::consts::PI * 0.4).sin(), 0.0);
            let (path, _) = run_follow(dot, V3::new(250.0, 0.0, 0.0), &id, &id, false, &p, 600);
            (200..600).map(|k| (path[k] - dot(k)).norm()).fold(0.0, f64::max)
        };
        let (m0, m2) = (moving(0.0), moving(2.0));
        eprintln!("moving dot (80 mm, 0.4 Hz): worst error {m0:.1} -> {m2:.1} mm");
        assert!(m2 < m0 + 1.0, "the deadband hurt a moving dot: {m0:.1} -> {m2:.1} mm");
    }

    /// MOVJ never targets J4 past its range: the arm was left with J4 at
    /// 96.8° and 138° after follow, and every move from there was refused.
    #[test]
    fn movj_keeps_the_wrist_joint_in_range() {
        for j4 in [0.0, 60.0, 96.8, 138.1, -149.0] {
            for b in [-80.0_f64, 0.0, 45.0, 80.0] {
                let p = [250.0 * b.to_radians().cos(), 250.0 * b.to_radians().sin(), 20.0];
                let target_j4 = movj_r(p, j4) - b;
                assert!(target_j4.abs() <= J4_SAFE_DEG + 1e-9, "J4 {j4} -> MOVJ at bearing {b} targets J4 {target_j4:.1}");
                if j4.abs() <= J4_SAFE_DEG { assert!((target_j4 - j4).abs() < 1e-9, "moved an in-range J4") }
            }
        }
    }

    /// Still dot, hold distance 200, hold point reachable but on the far side
    /// of the base annulus from the start: the arm must get there, not park
    /// where a straight Cartesian line hits the inner wall (old: 129.9 mm).
    #[test]
    fn follow_holds_200mm_across_the_annulus() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 200.0, ..FollowParams::default() };
        let (ws, tool) = (Workspace::default().inset(5.0, 15.0), V3::from(SIM_TOOL));
        let dot = V3::new(230.0, 40.0, 20.0);
        let ((path, _), _) = run_follow_ws(&ws, |_| dot, V3::new(200.0, 0.0, 50.0), &id, &id, false, &p, 900);
        let end = *path.last().unwrap();
        let flat = V3::new(end.x - dot.x, end.y - dot.y, 0.0).norm();
        eprintln!("still dot, d 200: holds {flat:.1} mm, z err {:.1}", end.z - dot.z);
        assert!(ws.allows(end, tool).is_ok(), "ended outside the follow envelope");
        assert!((flat - 200.0).abs() < 5.0 && (end.z - dot.z).abs() < 3.0, "holds {flat:.1} mm (want 200), z off {:.1}", end.z - dot.z);
    }

    /// A far dot (out of reach) must never stall the servo loop: worst
    /// follow_step well under one 10 ms servo cycle (old: 10-86 ms/call).
    #[test]
    fn follow_step_is_fast_when_the_dot_is_far() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 200.0, ..FollowParams::default() };
        let (ws, tool) = (Workspace::default().inset(5.0, 15.0), V3::from(SIM_TOOL));
        let mut st = FollowState::default();
        st.prepare(&ws, tool);   // the server does this when follow starts (one-off ~0.1 s)
        let mut arm = V3::new(230.0, 0.0, 20.0);
        let mut worst = Duration::ZERO;
        for k in 0..300 {
            let a = k as f64 * 0.02;
            let dot = V3::new(520.0 * a.cos(), 520.0 * a.sin(), 120.0 + 80.0 * (3.0 * a).sin());   // moving, far out of reach
            let t0 = Instant::now();
            // The server re-derives the tool offset from each pose reading:
            // live it wobbles about 3 mm (2.9 mm spread over a 10 s follow).
            let tool = tool + V3::new(1.0, -1.0, 0.5) * ((k % 7) as f64 - 3.0);
            let s = follow_step(Some(dot), arm, FOLLOW_DT, &mut st, &Drift::default(), &id, &p, &ws, tool).unwrap();
            worst = worst.max(t0.elapsed());
            if let Some(c) = s.command_robot { arm = c.into(); st.sp = Some(arm) }
        }
        eprintln!("far moving dot: worst follow_step {:.3} ms", worst.as_secs_f64() * 1e3);
        assert!(worst < Duration::from_millis(1), "follow_step took {:.1} ms", worst.as_secs_f64() * 1e3);
    }

    /// A dot passing under the tool flips the side the arm holds on; the
    /// goal may swing round, but the streamed point must not jump
    /// (old: bearing flipped 180 deg in one tick, goal moved 126 mm).
    #[test]
    fn follow_turns_smoothly_when_the_dot_passes_under_the_tool() {
        let id = cal(Matrix3::identity(), V3::zeros());
        let p = FollowParams { distance_mm: 40.0, ..FollowParams::default() };
        let dot = |k: usize| V3::new(180.0 + 60.0 * (k as f64 * FOLLOW_DT).min(2.0), 0.0, 20.0);   // 180 -> 300 along x, through the tool
        let ((_, _), sps) = run_follow_sp(dot, V3::new(220.0, 0.0, 20.0), &id, &id, false, &p, 400);
        let jump = sps.windows(2).map(|w| (w[1] - w[0]).norm()).fold(0.0, f64::max);
        eprintln!("dot under the tool: biggest setpoint step {jump:.2} mm/tick");
        // 400 mm/s cap at 65 Hz = 6.2 mm/tick.
        assert!(jump < p.max_speed_mm_s * FOLLOW_DT + 0.5, "setpoint jumped {jump:.1} mm in one tick");
    }







    /// The recorded hand path (35 Hz fixes), linearly interpolated: (t, p).
    fn hand_path() -> Vec<(f64, V3)> {
        include_str!("../tests/data/hand_path_35hz.csv").lines().filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(|l| { let v: Vec<f64> = l.split(',').map(|x| x.trim().parse().unwrap()).collect(); (v[0], V3::new(v[1], v[2], v[3])) }).collect()
    }
    fn hand_at(h: &[(f64, V3)], t: f64) -> V3 {
        let k = h.partition_point(|s| s.0 <= t).clamp(1, h.len() - 1);
        let (a, b) = (h[k - 1], h[k]);
        a.1 + (b.1 - a.1) * ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
    }

    /// Smoothness/tracking of the arm on the recorded hand path. Plant: as
    /// `run_follow_sp`, plus 0.15 mm fix noise. Skips 0.6 s after each
    /// re-acquisition gap. -> (jerk rms m/s^3, hf rms mm, reversals/s, err rms mm, err p95 mm)
    fn hand_replay(p: &FollowParams) -> (f64, f64, f64, f64, f64) { hand_replay_with(p, 0.15, true) }
    /// `noise` mm per fix; `real_fixes`: false = the dot fed exactly every tick (no 35 Hz / noise).
    fn hand_replay_with(p: &FollowParams, noise_mm: f64, real_fixes: bool) -> (f64, f64, f64, f64, f64) {
        let id = cal(Matrix3::identity(), V3::zeros());
        let h = hand_path();
        let n = (h.last().unwrap().0 / FOLLOW_DT) as usize;
        let mut seed = 99u64;
        let mut g = || { let mut s = 0.0; for _ in 0..12 { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); s += (seed >> 11) as f64 / (1u64 << 53) as f64; } s - 6.0 };
        let noise: Vec<V3> = (0..n + 10).map(|_| V3::new(g(), g(), g()) * noise_mm).collect();
        let fix_at = |k: usize| { let t = k as f64 * FOLLOW_DT; if !real_fixes { return hand_at(&h, t) } let j = (t * 35.0) as usize; hand_at(&h, j as f64 / 35.0) + noise[j.min(n)] };
        let (path, _) = if std::env::var("REPLAY_TRUTH").is_ok() { ((0..n).map(|k| hand_at(&h, k as f64 * FOLLOW_DT)).collect(), Drift::default()) } else { run_follow(fix_at, h[0].1, &id, &id, false, p, n) };
        // gaps: consecutive samples > 0.5 s apart in the file... (stretches separated by 1 s holds; a jump > 20 mm in 1/35 s marks a start)
        let starts: Vec<f64> = h.windows(2).filter(|w| (w[1].1 - w[0].1).norm() > 20.0).map(|w| w[1].0).collect();
        let ok = |k: usize| { let t = k as f64 * FOLLOW_DT; t > 1.0 && starts.iter().all(|s| !(t >= *s && t < s + 0.6)) };
        let dt = FOLLOW_DT;
        let mut jerk = vec![]; let mut hf = vec![]; let mut err = vec![];
        let w = (0.3 / dt) as usize | 1;
        for k in 3..path.len() - w {
            if !ok(k) { continue }
            let j = (path[k] - path[k - 1] * 3.0 + path[k - 2] * 3.0 - path[k - 3]) / dt.powi(3) / 1000.0;
            jerk.push(j.norm_squared());
            if k >= w / 2 { let m = path[k - w / 2..k + w / 2 + 1].iter().fold(V3::zeros(), |a, b| a + b) / w as f64; hf.push((path[k] - m).norm_squared()) }
            err.push((path[k] - hand_at(&h, k as f64 * dt)).norm());
        }
        let mut rev = 0usize; let mut last = [0.0f64; 3]; let mut used = 0usize;
        for k in 1..path.len() { if !ok(k) { continue } used += 1; let d = path[k] - path[k - 1]; for a in 0..3 { if d[a].abs() > 0.02 { if last[a] != 0.0 && d[a].signum() != last[a] { rev += 1 } last[a] = d[a].signum() } } }
        let rms = |v: &Vec<f64>| (v.iter().sum::<f64>() / v.len() as f64).sqrt();
        let mut e2 = err.clone(); e2.sort_by(f64::total_cmp);
        (rms(&jerk), rms(&hf), rev as f64 / (used as f64 * dt), (err.iter().map(|x| x * x).sum::<f64>() / err.len() as f64).sqrt(), e2[e2.len() * 95 / 100])
    }

    #[test]
    #[ignore]
    fn debug_hand_replay() {
        let base = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        let only = std::env::var("REPLAY").unwrap_or_default();
        let mut cases: Vec<(&str, FollowParams, f64, bool)> = vec![
            ("default", base, 0.15, true),
            ("no noise", base, 0.0, true),
            ("exact path every tick", base, 0.0, false),
            ("lead 0", FollowParams { lead_s: 0.0, ..base }, 0.15, true),
            ("w 8", FollowParams { stiffness: 8.0, ..base }, 0.15, true),
        ];
        if !only.is_empty() { cases.retain(|c| only.split(',').any(|o| o == c.0)) }
        for (name, p, nz, real) in cases {
            let (j, hf, rev, e, e95) = hand_replay_with(&p, nz, real);
            eprintln!("{name:22} jerk {j:6.1} m/s3 | hf {hf:.2} mm | reversals {rev:4.1}/s | err rms {e:5.1} p95 {e95:5.1}");
        }
    }

    /// Move then stop: the dot runs 100 mm along y at `speed`, then stops
    /// dead. -> (overshoot past the stop mm, reversals of the arm after the stop, settle time s to < 1 mm)
    fn stop_response(p: &FollowParams, speed: f64, noise_mm: f64) -> (f64, usize, f64) {
        let id = cal(Matrix3::identity(), V3::zeros());
        let t_stop = 100.0 / speed;
        let mut seed = 5u64;
        let mut g = || { let mut s = 0.0; for _ in 0..12 { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); s += (seed >> 11) as f64 / (1u64 << 53) as f64; } s - 6.0 };
        let n = ((t_stop + 2.0) / FOLLOW_DT) as usize;
        let noise: Vec<V3> = (0..n + 100).map(|_| V3::new(g(), g(), g()) * noise_mm).collect();
        let dot = |k: usize| { let t = (((k as f64 * FOLLOW_DT) * 35.0) as usize) as f64 / 35.0; V3::new(230.0, -50.0 + speed * t.min(t_stop), 20.0) + noise[(t * 35.0) as usize] };
        let (path, _) = run_follow(dot, V3::new(230.0, -50.0, 20.0), &id, &id, false, p, n);
        let k0 = (t_stop / FOLLOW_DT) as usize;
        let end = 50.0;
        let over = path[k0..].iter().map(|q| q.y - end).fold(f64::MIN, f64::max);
        let mut rev = 0; let mut last = 0.0;
        for k in k0 + 1..path.len() { let d = path[k].y - path[k - 1].y; if d.abs() > 0.02 { if last != 0.0 && d.signum() != last { rev += 1 } last = d.signum() } }
        let settle = (k0..path.len()).rev().find(|k| (path[*k].y - end).abs() > 1.0).map_or(0.0, |k| (k - k0) as f64 * FOLLOW_DT);
        (over, rev, settle)
    }

    /// The dot moves, then stops dead: the arm stops on it without carrying
    /// past and coming back (the "oscillation" felt on the real arm). The old
    /// velocity feed-forward overshot 18 mm from 150 mm/s and reversed.
    #[test]
    fn follow_stops_with_the_dot_without_overshoot() {
        let p = FollowParams { distance_mm: 0.0, ..FollowParams::default() };
        for speed in [50.0, 150.0, 300.0] {
            let (o, r, s) = stop_response(&p, speed, 0.15);
            eprintln!("stop at {speed:3.0} mm/s: overshoot {o:5.1} mm, reversals after {r}, settle {s:.2} s");
            assert!(o < 1.0 && r <= 1, "overshot a dot stopping from {speed} mm/s: {o:.1} mm, {r} reversals");
        }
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
