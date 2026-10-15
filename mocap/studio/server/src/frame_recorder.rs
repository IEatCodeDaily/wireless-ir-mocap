/* Publish-time frame recording, off the hot path.
 *
 * WHY THIS EXISTS, in one measurement: a polling recorder tops out at ~74-79%
 * fidelity and going faster does NOT help (4 ms and 8 ms poll intervals both
 * landed at ~72-79% on a 480p/30 fleet). `snapshot_all()` returns each node's
 * NEWEST frame, so any frame produced and replaced between two polls is gone
 * forever. That is a structural ceiling, not a CPU problem, and roughly one
 * frame in four never reaches the recording.
 *
 * `publish_frame()` sees 100% of frames by construction. Recording from there
 * is the only way to capture everything - but it is also the hot path, so the
 * recorder must never do real work on the caller's thread.
 *
 * The rule here: `record()` clones the frame into a BOUNDED channel and
 * returns. Nothing else. No encoding, no disk, no lock held across I/O. A
 * dedicated thread owns the Rerun stream and does the expensive half.
 *
 * Back-pressure is DROP, never grow. A recorder that buffers without limit
 * fails at the worst possible moment - a long capture with the disk already
 * busy - and takes the server with it. Dropping costs recorded frames, which
 * is recoverable and visible in `dropped()`; growing costs the process.
 *
 * VERSION CONSTRAINT: use `rerun = "0.24"`, NOT 0.38. The 0.38 line requires
 * rustc 1.96 (via re_analytics/re_arrow_util) and this toolchain is 1.93, so
 * it fails to resolve before it ever compiles. 0.24.1 builds clean here and
 * carries the same `set_duration_secs` / `Scalars::single` /
 * `EncodedImage::from_file_contents` API used below. The Python side writes
 * 0.38 recordings; both open in the same viewer.
 */

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

/* One second of four cameras at 60 fps. Large enough that a disk hiccup does
 * not immediately cost frames, small enough that a stalled writer cannot grow
 * past a few hundred MB of JPEG. */
const QUEUE_DEPTH: usize = 240;

/// A frame handed to the recorder. Owns its bytes: the hot path must not be
/// blocked waiting for the writer to finish reading a borrow.
pub struct RecordedFrame {
    pub node_id: u8,
    pub tick_us: u64,
    pub capture_us: u64,
    /// Per-node frame sequence from the hub. With tick_us this identifies the
    /// frame exactly: tick_us names the slot every node was commanded to
    /// expose, sequence names which frame this node delivered for it.
    pub sequence: u32,
    /// Host wall-clock (microseconds since the unix epoch) when the hub
    /// finished receiving this frame. Used ONLY to anchor the synchronized
    /// node clock to real time once; see `anchor_unix_us`. Never used
    /// per-frame, because arrival includes network jitter that the node's own
    /// capture instant does not.
    pub arrival_unix_us: u64,
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// Timeline instant a centroid sample belongs to.
///
/// Frames index the timeline by `tick_us`, the instant every node was
/// COMMANDED to expose, so centroids must use the same value to land on the
/// image that produced them. IRP1 carries no trigger instant, so `tick_us` is
/// 0 on that path and the node's own capture time is the best available.
pub fn centroid_slot_us(tick_us: u64, capture_us: u64) -> u64 {
    if tick_us > 0 { tick_us } else { capture_us }
}

/// Offset that converts the shared node timebase to unix microseconds.
///
/// Set once from the first usable sample and reused for every later one: a
/// per-sample offset would fold that sample's network transit into the
/// timestamp, which destroys the microsecond-level comparison between nodes
/// that the absolute timeline exists to support.
fn anchor_unix_us(anchor: &mut Option<i64>, node_us: u64, unix_us: u64) -> Option<i64> {
    if anchor.is_none() && unix_us > 0 && node_us > 0 {
        *anchor = Some(unix_us as i64 - node_us as i64);
    }
    *anchor
}

/// Rerun application id for a recording named `<source>[-<label>]`.
///
/// The viewer pairs a blueprint to a recording by application id, so this is
/// what decides whether a capture opens with its saved layout. Callers pass a
/// labelled name ("preview-stopwatch") to keep the file self-describing, so
/// the label must be stripped before matching - matching the whole string sent
/// every labelled recording to the generic fallback and silently lost its
/// layout while still producing a valid file.
pub fn application_id_for(source: &str) -> &'static str {
    match source.split('-').next().unwrap_or(source) {
        "preview" => "mocap_preview",
        "intrinsic" => "mocap_intrinsic",
        "extrinsic" => "mocap_extrinsic",
        "tracking" => "mocap_tracking",
        "full" => "mocap_full_calibration",
        /* "sync-sweep" splits to "sync"; give it its own id so the sweep
         * opens with its own blueprint instead of the generic fallback. */
        "sync" => "mocap_sync_sweep",
        _ => "mocap",
    }
}

/// Seconds on the `tick` timeline for a sample captured at `capture_us`.
///
/// The base is the FIRST sample's commanded tick, but the value is this
/// node's ACTUAL capture instant, so footage aligns on when each sensor
/// really exposed. A sensor that lags its trigger yields a positive offset;
/// signed arithmetic keeps that visible instead of saturating it to zero.
pub fn tick_offset_secs(capture_us: u64, base_us: u64) -> f64 {
    (capture_us as i64 - base_us as i64) as f64 / 1e6
}

/// Detected markers for one camera at one capture instant.
///
/// Tracking does not produce images - it produces centroids on the IRP1 UDP
/// path, which is a latency-sensitive receive loop. Recording must cost it no
/// more than the camera path: clone, enqueue, return.
pub struct RecordedCentroids {
    pub node_id: u8,
    pub capture_us: u64,
    /// Commanded trigger instant for this slot, 0 when free-running. Frames
    /// index the timeline by this, so centroids must carry it to land on the
    /// same point as the image they came from.
    pub tick_us: u64,
    /// Host wall-clock (microseconds since the unix epoch) at receive, used
    /// only to anchor the node timebase to real time. See RecordedFrame.
    pub arrival_unix_us: u64,
    pub width: u16,
    pub height: u16,
    /// (x, y) in pixels, already row-corrected by the caller if applicable.
    pub points: Vec<(f32, f32)>,
}

/// A triangulated 3D marker plus the estimator health at that instant.
///
/// This is the pipeline's OUTPUT. Recording it beside the centroids that
/// produced it is what makes a session diagnosable after the fact: a bad pose
/// can be traced back to the observations and the frames behind it.
pub struct RecordedPose {
    pub marker_id: u64,
    pub position: [f32; 3],
    pub hits: u32,
    pub capture_us: u64,
    /// Fraction of capture instants seen by enough cameras to triangulate.
    pub quorum_yield: Option<f64>,
    pub late_observations: u64,
    /// mm/s, world frame, from the estimator's track filter.
    pub velocity: [f32; 3],
    /// "tentative" | "confirmed" | "coasting".
    pub state: &'static str,
    pub quality: f64,
}

/// A solved rigid-body pose (see mocap_io::tracking::BodyPose).
pub struct RecordedBody {
    pub pose: mocap_io::tracking::BodyPose,
    pub capture_us: u64,
}

/// One arm-worker tick: what the controller reports, and the same tool point
/// as the IR rig sees it. Recorded beside the link bodies (world/bodies/*) so
/// a session holds the arm's commanded, reported and measured pose together.
pub struct RecordedArm {
    pub unix_us: u64,
    /// Controller-reported joints, degrees (J1 base, J2 rear arm, J3 forearm).
    pub joints_deg: [f64; 3],
    /// Controller-reported tool point, robot frame, mm.
    pub robot_xyz: [f64; 3],
    /// Last streamed/queued setpoint, robot frame, mm.
    pub command_robot: Option<[f64; 3]>,
    /// Reported tool mapped through the calibration (no drift correction:
    /// the gap to `ir_tool` IS the error being validated).
    pub reported_world: Option<[f64; 3]>,
    /// Tool point measured by the IR rig (end-effector body + calibrated offset).
    pub ir_tool: Option<[f64; 3]>,
    /// The followed dot, world mm.
    pub target: Option<[f64; 3]>,
    /// World skeleton from the reported joints (table, shoulder, elbow,
    /// wrist, tool); None before calibration.
    pub skeleton: Option<Vec<[f64; 3]>>,
    /// |ir_tool - reported_world|, mm, as the trust check saw it.
    pub residual_mm: Option<f64>,
    /// The reported pose was believed this tick: ground-truth runs drop
    /// the frames where it wasn't.
    pub trusted: bool,
    /// Active controller alarm codes (arm.rs `alarm_name`).
    pub alarms: Vec<u8>,
}

/// One camera of the rig in use: K, resolution and world pose (OpenCV
/// camera = R * world + t, millimetres). Logged once per recording so the
/// viewer draws frustums and projects each camera's centroids through it.
pub struct RecordedCamera {
    pub node_id: u8,
    pub fx: f32,
    pub fy: f32,
    pub cx: f32,
    pub cy: f32,
    pub width: u16,
    pub height: u16,
    pub r: [[f32; 3]; 3],
    pub t: [f32; 3],
}

/// Per-node sensor configuration and health, sampled periodically.
///
/// Footage without the settings that produced it is not reproducible - a run
/// cannot be compared against another if the exposure, gain and clock state
/// are unknown. Cheap to log and worth far more than its size.
pub struct RecordedNodeState {
    pub node_id: u8,
    pub exposure_rows: Option<u32>,
    pub gain: Option<f32>,
    pub vts: Option<u32>,
    pub jpeg_quality: Option<u32>,
    /// FTM clock model quality: valid, revision, drift and fit.
    pub clock_valid: bool,
    pub clock_rev: Option<u64>,
    pub drift_ppm: Option<f64>,
    pub resid_ns_std: Option<f64>,
    /// Heap, which is how a node fails before it reports a fault.
    pub largest_dma: Option<u32>,
    pub free_internal: Option<u32>,
}

/// A calibration solve result: intrinsic or extrinsic.
pub struct RecordedCalibration {
    pub kind: &'static str,
    pub node_id: Option<u8>,
    pub reproj_px: Option<f64>,
    /// Flattened matrix or pose, whatever the solve produced.
    pub values: Vec<f64>,
    /// Reprojection error per input image. The RMS alone hides a solve carried
    /// by good views while one is badly off, which is what usually explains a
    /// calibration that verifies well and then tracks poorly.
    pub per_image_errors: Vec<f64>,
    /// Which captured views the solver kept, and which it discarded. Recorded
    /// as indices so a recording can be matched back to the frames.
    pub accepted_indices: Vec<u32>,
    pub rejected_indices: Vec<u32>,
    /// Field of view the intrinsics imply, in degrees. A solve can look
    /// numerically fine and still produce a physically wrong FOV.
    pub fov_x_deg: Option<f64>,
    pub fov_y_deg: Option<f64>,
    /// Distortion coefficients, kept separate from `values` because they are a
    /// different model with a different length depending on the solver.
    pub dist: Vec<f64>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub n_images: Option<u32>,
}

/// The geometry of one triangulation attempt: the rays, where they met, and
/// why the result was kept or thrown away.
///
/// This is the layer that makes a tracking failure explainable. A pose alone
/// says "the marker is here" or says nothing at all; the rays say WHICH
/// cameras contributed, how badly they disagreed, and whether the gate or the
/// quorum rejected the sample. A near-miss (rays that pass 80 mm apart against
/// a 100 mm gate) looks identical to a clean hit in the pose stream and
/// completely different here.
pub struct RecordedRays {
    pub capture_us: u64,
    /// (camera_id, origin, unit direction) per contributing ray.
    pub rays: Vec<(u8, [f32; 3], [f32; 3])>,
    /// The least-squares intersection, when one was computed.
    pub point: Option<[f32; 3]>,
    /// Worst per-ray miss distance in mm, against `gate_mm`.
    pub max_residual_mm: Option<f64>,
    pub gate_mm: f64,
    /// Cameras required before triangulation is attempted at all.
    pub min_cameras: usize,
    /// Why this flush produced nothing, when it produced nothing:
    /// "quorum", "no_intersection", "gate" - or "" when it succeeded.
    pub rejected: &'static str,
}

/// A Kalman track update, including the reset decision.
///
/// A reset means the track BROKE - the new measurement was too far from the
/// prediction to be the same marker. That is invisible in the smoothed output
/// but is exactly what a jitter or swap complaint is about.
pub struct RecordedTrack {
    pub capture_us: u64,
    pub measured: [f32; 3],
    pub filtered: [f32; 3],
    /// Distance from the Kalman prediction to the measurement, mm.
    pub jump_mm: f64,
    pub reset: bool,
}

/// What the writer thread consumes. One queue keeps ordering and back-pressure
/// in one place rather than several competing budgets.
pub enum Sample {
    /// A closed tracking group: the track ids and body names it published.
    /// Anything logged before but absent now is cleared at `capture_us`
    /// (Rerun shows the latest value forever otherwise: dead tracks and
    /// lost bodies stayed frozen in mid-air).
    Live { capture_us: u64, tracks: Vec<u64>, bodies: Vec<String> },
    Frame(RecordedFrame),
    GrayFrame(RecordedFrame),
    Centroids(RecordedCentroids),
    Pose(RecordedPose),
    Body(RecordedBody),
    Arm(RecordedArm),
    Rig(Vec<RecordedCamera>),
    Rays(RecordedRays),
    Track(RecordedTrack),
    NodeState(RecordedNodeState),
    Calibration(RecordedCalibration),
    /// Versioned JSON describing a calibration capture/solve.
    CalibrationMetadata(String),
}

struct Inner {
    sender: SyncSender<Sample>,
    writer: std::thread::JoinHandle<Result<(), String>>,
    path: PathBuf,
    source: String,
}

/// Records frames to a Rerun `.rrd` from the publish path without blocking it.
pub struct FrameRecorder {
    inner: Mutex<Option<Inner>>,
    active: AtomicBool,
    /// Set by start(); the tracking path logs the rig once when it sees it.
    rig_pending: AtomicBool,
    recorded: AtomicU64,
    dropped: AtomicU64,
}

impl Default for FrameRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameRecorder {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
            active: AtomicBool::new(false),
            rig_pending: AtomicBool::new(false),
            recorded: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// True when a recording is running. Checked on the hot path before any
    /// other work, so a stopped recorder costs one relaxed atomic load.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub fn recorded(&self) -> u64 {
        self.recorded.load(Ordering::Relaxed)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn current_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok()?.as_ref().map(|i| i.path.clone())
    }

    pub fn current_source(&self) -> Option<String> {
        self.inner.lock().ok()?.as_ref().map(|i| i.source.clone())
    }

    /// Begin recording into `dir`, named `<source>-<timestamp>.rrd`.
    pub fn start(&self, dir: &Path, source: &str) -> Result<PathBuf, String> {
        let mut guard = self.inner.lock().map_err(|_| "recorder lock poisoned")?;
        if guard.is_some() {
            return Err("already recording".into());
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("{source}-{stamp}.rrd"));

        /* rerun 0.38's ApplicationId only converts From<&'static str>, so a
         * runtime-built String cannot be used. The source set is fixed and
         * small, so map it to a static rather than leaking a String.
         *
         * Match on the source STEM, not the whole name: callers pass
         * "<source>-<label>" so the file is self-describing, and matching the
         * full string sent every labelled recording to the "mocap" fallback.
         * The viewer pairs a blueprint to a recording by application id, so
         * that silently cost every labelled capture its saved layout. */
        let app_id = application_id_for(source);
        let stream = rerun::RecordingStreamBuilder::new(app_id)
            /* Batch aggressively. This is a FILE recording read after the run,
             * not a live link, so the default 200ms / 2 MiB flush tick buys
             * nothing and costs a lot: a 23-trial sweep logs 7 entities per
             * frame (image + 6 scalars), so ~89k log calls landed in many
             * small chunks and a 79.6 MB JPEG payload became a 426.6 MB file -
             * 5.4x bloat, ~33 KB on disk per ~6 KB frame. Per-chunk metadata
             * and schema repetition dominate when chunks are small.
             *
             * This is also THE fix for slow loading. The web viewer streams the
             * file through a reader and decodes chunk by chunk, so its load time
             * tracks chunk COUNT and total bytes, not link speed - which is why
             * it crawled at ~1 MB/s in the browser while the same file served
             * at 123 MB/s to curl. Measured at 32 MiB: 33387 -> 12045 bytes per
             * frame, 2.8x less to fetch and parse.
             *
             * flush_tick is effectively disabled (1 hour) so size alone decides
             * when a chunk closes; a time-based flush only fragments a file
             * nobody reads until it is closed. */
            .batcher_config(rerun::log::ChunkBatcherConfig {
                flush_tick: std::time::Duration::from_secs(3600),
                flush_num_bytes: 256 * 1024 * 1024,
                flush_num_rows: u64::MAX,
                ..Default::default()
            })
            .save(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;

        let (sender, receiver) = sync_channel::<Sample>(QUEUE_DEPTH);

        /* The writer owns the stream. Every expensive operation - JPEG bytes
         * into the log, timeline bookkeeping, disk - happens here, never on
         * the publish path. */
        let writer = std::thread::Builder::new()
            .name("rerun-writer".into())
            .spawn(move || {
                let mut first_tick: Option<u64> = None;
                /* Anchor for the absolute `timestamp` timeline.
                 *
                 * Node clocks count microseconds since their own boot, so they
                 * mean nothing as wall time on their own. The FTM clock model
                 * already puts every node on ONE shared timebase, so a single
                 * offset converts that timebase to real time for all of them:
                 *
                 *     unix_us = node_us + anchor
                 *
                 * Take the offset from the FIRST sample only and reuse it. A
                 * per-sample offset would re-derive it from each frame's
                 * arrival, folding network jitter into the timestamp and
                 * destroying exactly the microsecond-level inter-node
                 * comparison this timeline exists to support. With one fixed
                 * anchor the SPREAD between nodes stays true to the sensors;
                 * only the common origin carries the host's estimate.
                 *
                 * ponytail: anchor accuracy is bounded by one frame's transit
                 * time (sub-millisecond on the local link). If absolute
                 * accuracy ever needs to beat that, take the anchor from an
                 * FTM exchange instead - relative accuracy is unaffected. */
                let mut unix_anchor_us: Option<i64> = None;
                /* Rays and tracks fire inside the estimator flush, which has
                 * no packet in scope; they arrive with capture_us 0 and take
                 * the instant of the packet that triggered the flush, whose
                 * centroids were enqueued just before them. */
                let mut last_capture_us = 0u64;
                let (mut live_tracks, mut live_bodies) = (std::collections::BTreeSet::<u64>::new(), std::collections::BTreeSet::<String>::new());
                let mut arm_target = false;
                let mut first_error = None;
                while let Ok(sample) = receiver.recv() {
                    let is_gray = matches!(sample, Sample::GrayFrame(_));
                    match sample {
                        Sample::Frame(frame) | Sample::GrayFrame(frame) => {
                            let base = *first_tick.get_or_insert(frame.tick_us);
                            /* Two timelines, deliberately:
                             *   `tick`    - seconds at the node's ACTUAL
                             *               capture instant, so footage lines
                             *               up on when the sensor really
                             *               exposed rather than on when the
                             *               Studio asked it to.
                             *   `trigger` - the commanded slot id, identical
                             *               across nodes, so a dropped frame
                             *               is still a visible gap and slots
                             *               remain groupable for evaluation.
                             * Keying only on the tick hid all per-node lag;
                             * keying only on capture loses slot identity. */
                            stream.set_duration_secs(
                                "tick",
                                tick_offset_secs(frame.capture_us, base),
                            );
                            stream.set_time_sequence("trigger", frame.tick_us as i64);
                            /* Absolute wall-clock instant this node's sensor
                             * actually exposed, in native Rerun timestamp form
                             * so the viewer can use it as the time axis and
                             * read real dates. capture_us (not tick_us) is the
                             * physical event; the microsecond resolution is
                             * what makes per-node skew visible here. */
                            if let Some(anchor) = anchor_unix_us(
                                &mut unix_anchor_us,
                                frame.capture_us,
                                frame.arrival_unix_us,
                            ) {
                                stream.set_timestamp_nanos_since_epoch(
                                    "timestamp",
                                    (frame.capture_us as i64 + anchor) * 1_000,
                                );
                            }

                            let entity = format!("camera/image/node{}", frame.node_id);
                            if is_gray {
                                record_log_error(stream.log(entity.as_str(), &rerun::Image::from_l8(frame.jpeg.clone(), [frame.width, frame.height])), &mut first_error);
                            } else {
                                record_log_error(stream.log(entity.as_str(), &rerun::EncodedImage::from_file_contents(frame.jpeg.clone())), &mut first_error);
                            }

                            /* Scalars are grouped by METRIC with the node as the
                             * leaf, not by node with the metric as the leaf.
                             * Rerun draws one chart per entity path, so
                             * camera/node0/skew_us and camera/node2/skew_us
                             * produced a separate chart each and the operator
                             * had to compare them by eye across panels. Under
                             * skew_us/node0 and skew_us/node2 every node lands
                             * in ONE chart, which is what makes the spread
                             * between them - the actual sync quality - visible
                             * at a glance. The image keeps its per-node path
                             * because images do not share an axis. */
                            /* Frame identity, logged as scalars so any reader
                             * can match a frame to its slot without parsing
                             * entity paths. tick_us is the SHARED slot id -
                             * every node commanded to expose at that instant
                             * carries the same value - so grouping rows by it
                             * yields the per-slot set of frames, which is what
                             * a framesync evaluation needs. */
                            record_log_error(stream.log(
                                format!("camera/tick_us/node{}", frame.node_id),
                                &rerun::Scalars::single(frame.tick_us as f64),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("camera/sequence/node{}", frame.node_id),
                                &rerun::Scalars::single(frame.sequence as f64),
                            ), &mut first_error);

                            let bytes = rerun::Scalars::single(frame.jpeg.len() as f64);
                            record_log_error(stream
                                .log(format!("camera/bytes/node{}", frame.node_id), &bytes), &mut first_error);

                            /* Framesync evidence. The trigger tick is the
                             * COMMANDED instant, capture_us is when this node's
                             * sensor actually exposed. Their difference is the
                             * per-node skew, and the spread of that skew across
                             * nodes in one slot IS the synchronisation quality.
                             * Logging only the tick hides it completely: every
                             * node would sit on the same timeline point no
                             * matter how badly its sensor lagged. */
                            record_log_error(stream.log(
                                format!("camera/capture_us/node{}", frame.node_id),
                                &rerun::Scalars::single(frame.capture_us as f64),
                            ), &mut first_error);
                            let skew_us = frame.capture_us as i64 - frame.tick_us as i64;
                            record_log_error(stream.log(
                                format!("camera/skew_us/node{}", frame.node_id),
                                &rerun::Scalars::single(skew_us as f64),
                            ), &mut first_error);
                        }
                        Sample::Centroids(c) => {
                            /* Centroids must land on the SAME timeline point as
                             * the frame that produced them. Frames index the
                             * `trigger` timeline by tick_us - the commanded
                             * slot - while this used capture_us, each node's
                             * own sensor instant. Those differ by the per-node
                             * skew, so detections sat beside their image
                             * instead of on it and could not be matched to a
                             * slot. Use tick_us when the sample carries one and
                             * fall back to capture_us only for the free-running
                             * path, which has no commanded slot. */
                            let slot_us = centroid_slot_us(c.tick_us, c.capture_us);
                            let base = *first_tick.get_or_insert(slot_us);
                            /* Same split as frames: `tick` follows the real
                             * capture instant, `trigger` keeps the slot id. */
                            stream.set_duration_secs(
                                "tick",
                                tick_offset_secs(c.capture_us, base),
                            );
                            stream.set_time_sequence("trigger", slot_us as i64);
                            /* Same absolute timeline as frames, so a detection
                             * and the image it came from sit on one wall-clock
                             * axis and can be compared across recordings. */
                            if let Some(anchor) = anchor_unix_us(
                                &mut unix_anchor_us,
                                c.capture_us,
                                c.arrival_unix_us,
                            ) {
                                stream.set_timestamp_nanos_since_epoch(
                                    "timestamp",
                                    (c.capture_us as i64 + anchor) * 1_000,
                                );
                            }

                            last_capture_us = c.capture_us;
                            let points: Vec<[f32; 2]> =
                                c.points.iter().map(|&(x, y)| [x, y]).collect();
                            let count = points.len() as f64;
                            /* Under the camera's Pinhole entity, so the 3D view
                             * draws them on that camera's image plane. */
                            record_log_error(stream.log(
                                format!("world/cameras/node{}/centroids", c.node_id),
                                &rerun::Points2D::new(points).with_radii([4.0]).with_colors([[255, 196, 64]]),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("camera/marker_count/node{}", c.node_id),
                                &rerun::Scalars::single(count),
                            ), &mut first_error);
                            /* Same frame-identity scalars the camera path logs.
                             * Without these a tracking recording carried only
                             * relative timeline offsets, so a detection could
                             * not be tied back to its absolute slot or to the
                             * matching row in a camera recording. tick_us is
                             * the SHARED slot id across nodes; capture_us is
                             * this node's own sensor instant. */
                            record_log_error(stream.log(
                                format!("camera/tick_us/node{}", c.node_id),
                                &rerun::Scalars::single(slot_us as f64),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("camera/capture_us/node{}", c.node_id),
                                &rerun::Scalars::single(c.capture_us as f64),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("camera/skew_us/node{}", c.node_id),
                                &rerun::Scalars::single(
                                    (c.capture_us as i64 - slot_us as i64) as f64,
                                ),
                            ), &mut first_error);
                        }
                        Sample::Live { capture_us, tracks, bodies } => {
                            stream.set_time_sequence("trigger", capture_us as i64);
                            let base = *first_tick.get_or_insert(capture_us);
                            stream.set_duration_secs("tick", capture_us.saturating_sub(base) as f64 / 1e6);
                            if let Some(anchor) = unix_anchor_us {
                                stream.set_timestamp_nanos_since_epoch("timestamp", (capture_us as i64 + anchor) * 1_000);
                            }
                            let (tracks, bodies): (std::collections::BTreeSet<u64>, std::collections::BTreeSet<String>) = (tracks.into_iter().collect(), bodies.into_iter().collect());
                            for id in live_tracks.difference(&tracks) {
                                record_log_error(stream.log(format!("world/tracks/{id}"), &rerun::Clear::recursive()), &mut first_error);
                            }
                            for name in live_bodies.difference(&bodies) {
                                record_log_error(stream.log(format!("world/bodies/{name}"), &rerun::Clear::recursive()), &mut first_error);
                            }
                            (live_tracks, live_bodies) = (tracks, bodies);
                        }
                        Sample::Pose(p) => {
                            /* The pipeline's output on the same timeline as its
                             * inputs, so a bad pose can be scrubbed back to the
                             * centroids and frames that produced it. */
                            let base = *first_tick.get_or_insert(p.capture_us);
                            stream.set_duration_secs(
                                "tick",
                                (p.capture_us.saturating_sub(base)) as f64 / 1e6,
                            );
                            stream.set_time_sequence("trigger", p.capture_us as i64);
                            /* A solved pose lands on the same wall-clock axis
                             * as the frames and centroids that produced it. */
                            if let Some(anchor) = unix_anchor_us {
                                stream.set_timestamp_nanos_since_epoch(
                                    "timestamp",
                                    (p.capture_us as i64 + anchor) * 1_000,
                                );
                            }

                            /* One entity per estimator track id, so a track
                             * keeps its path (and colour) for its lifetime. */
                            let track = format!("world/tracks/{}", p.marker_id);
                            record_log_error(stream.log(
                                track.as_str(),
                                /* 4 mm dot, label on hover only: the object's
                                 * pose, not the point cloud, is the answer. */
                                &rerun::Points3D::new([p.position])
                                    .with_radii([rerun::components::Radius::new_ui_points(2.5)])
                                    .with_labels([format!("{} {}", p.marker_id, p.state)])
                                    .with_show_labels(false),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("{track}/velocity"),
                                &rerun::Arrows3D::from_vectors([[
                                    p.velocity[0] * 0.05,
                                    p.velocity[1] * 0.05,
                                    p.velocity[2] * 0.05,
                                ]])
                                .with_origins([p.position]),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("tracks/quality/{}", p.marker_id),
                                &rerun::Scalars::single(p.quality),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("tracks/hits/{}", p.marker_id),
                                &rerun::Scalars::single(p.hits as f64),
                            ), &mut first_error);
                            /* Absolute slot for the solved pose, logged as a
                             * scalar for the same reason frames and centroids
                             * carry one: a reader should be able to join a pose
                             * to the exact slot that produced it without
                             * reconstructing timeline offsets. */
                            record_log_error(stream.log(
                                format!("tracks/tick_us/{}", p.marker_id),
                                &rerun::Scalars::single(p.capture_us as f64),
                            ), &mut first_error);
                            if let Some(q) = p.quorum_yield {
                                record_log_error(stream
                                    .log("estimator/quorum_yield", &rerun::Scalars::single(q)), &mut first_error);
                            }
                            record_log_error(stream.log(
                                "estimator/late_observations",
                                &rerun::Scalars::single(p.late_observations as f64),
                            ), &mut first_error);
                        }
                        Sample::Body(b) => {
                            /* Same timeline as its tracks (their Pose sample
                             * was just logged). Transform3D = body-to-world;
                             * the points are in the body frame beneath it. */
                            stream.set_time_sequence("trigger", b.capture_us as i64);
                            let entity = format!("world/bodies/{}", b.pose.name);
                            let q = b.pose.rotation.map(|v| v as f32);
                            record_log_error(stream.log(
                                entity.as_str(),
                                &rerun::Transform3D::from_translation_rotation(
                                    b.pose.position.map(|v| v as f32),
                                    rerun::Quaternion::from_xyzw(q),
                                ),
                            ), &mut first_error);
                            /* Object glyph in the body frame: axes, origin and
                             * a +X heading arrow, so pose reads at a glance. */
                            record_log_error(stream.log(
                                entity.as_str(),
                                &rerun::TransformAxes3D::new(120.0),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("{entity}/origin"),
                                &rerun::Points3D::new([[0.0f32, 0.0, 0.0]]).with_radii([rerun::components::Radius::new_ui_points(6.0)]).with_colors([[248, 250, 252]])
                                    .with_labels([format!("{} {:.1} mm", b.pose.name, b.pose.rms_mm)]),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("{entity}/heading"),
                                &rerun::Arrows3D::from_vectors([[200.0f32, 0.0, 0.0]]).with_colors([[250, 204, 21]]),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                format!("{entity}/markers"),
                                &rerun::Points3D::new(b.pose.points_mm.iter().map(|p| p.map(|v| v as f32))).with_radii([rerun::components::Radius::new_ui_points(2.0)]),
                            ), &mut first_error);
                        }
                        Sample::Arm(a) => {
                            /* Exact host time on `timestamp`. trigger/tick are
                             * left at the newest IR capture, so each arm tick
                             * also lines up with the frame it was computed on.
                             * ponytail: host clock, not capture clock - off by
                             * the serial round trip (~10 ms); stamp from the
                             * controller if IK validation ever needs better. */
                            stream.set_timestamp_nanos_since_epoch("timestamp", a.unix_us as i64 * 1_000);
                            for (i, j) in a.joints_deg.iter().enumerate() {
                                record_log_error(stream.log(format!("arm/joints/j{}", i + 1), &rerun::Scalars::single(*j)), &mut first_error);
                            }
                            for (axis, v) in ["x", "y", "z"].iter().zip(a.robot_xyz) {
                                record_log_error(stream.log(format!("arm/tool_robot/{axis}"), &rerun::Scalars::single(v)), &mut first_error);
                            }
                            if let Some(c) = a.command_robot {
                                for (axis, v) in ["x", "y", "z"].iter().zip(c) {
                                    record_log_error(stream.log(format!("arm/command_robot/{axis}"), &rerun::Scalars::single(v)), &mut first_error);
                                }
                            }
                            let f = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32];
                            if let Some(p) = a.reported_world {
                                record_log_error(stream.log("world/arm/reported", &rerun::Points3D::new([f(p)])
                                    .with_radii([rerun::components::Radius::new_ui_points(5.0)]).with_colors([[96, 165, 250]])), &mut first_error);
                            }
                            if let Some(p) = a.ir_tool {
                                record_log_error(stream.log("world/arm/ir_tool", &rerun::Points3D::new([f(p)])
                                    .with_radii([rerun::components::Radius::new_ui_points(5.0)]).with_colors([[52, 211, 153]])), &mut first_error);
                            }
                            if let Some(e) = a.residual_mm {
                                record_log_error(stream.log("arm/ir_error_mm", &rerun::Scalars::single(e)), &mut first_error);
                            }
                            record_log_error(stream.log("arm/trusted", &rerun::Scalars::single(if a.trusted { 1.0 } else { 0.0 })), &mut first_error);
                            record_log_error(stream.log("arm/alarm_count", &rerun::Scalars::single(a.alarms.len() as f64)), &mut first_error);
                            if !a.alarms.is_empty() {
                                let names: Vec<String> = a.alarms.iter().map(|c| format!("0x{c:02x} {}", mocap_io::arm::alarm_name(*c).1)).collect();
                                record_log_error(stream.log("arm/alarms", &rerun::TextLog::new(names.join(", "))), &mut first_error);
                            }
                            if a.target.is_none() && std::mem::take(&mut arm_target) {
                                record_log_error(stream.log("world/arm/target", &rerun::Clear::flat()), &mut first_error);
                            }
                            if let Some(p) = a.target {
                                arm_target = true;
                                record_log_error(stream.log("world/arm/target", &rerun::Points3D::new([f(p)])
                                    .with_radii([rerun::components::Radius::new_ui_points(6.0)]).with_colors([[244, 114, 182]])), &mut first_error);
                                if let Some(t) = a.ir_tool.or(a.reported_world) {
                                    let d = ((t[0] - p[0]).powi(2) + (t[1] - p[1]).powi(2) + (t[2] - p[2]).powi(2)).sqrt();
                                    record_log_error(stream.log("arm/target_distance_mm", &rerun::Scalars::single(d)), &mut first_error);
                                }
                            }
                            if let Some(sk) = &a.skeleton {
                                record_log_error(stream.log("world/arm/skeleton",
                                    &rerun::LineStrips3D::new([sk.iter().map(|p| f(*p)).collect::<Vec<_>>()]).with_colors([[96, 165, 250]])), &mut first_error);
                            }
                        }
                        Sample::Rig(cameras) => {
                            /* Static: the rig does not change within a
                             * session. Transform3D is camera-to-world
                             * (R^T, C = -R^T t); Pinhole carries K and the
                             * resolution of the calibration in use. */
                            for c in &cameras {
                                let r = c.r;
                                let rt = [
                                    [r[0][0], r[1][0], r[2][0]],
                                    [r[0][1], r[1][1], r[2][1]],
                                    [r[0][2], r[1][2], r[2][2]],
                                ];
                                let centre = [0, 1, 2].map(|i| {
                                    -(rt[i][0] * c.t[0] + rt[i][1] * c.t[1] + rt[i][2] * c.t[2])
                                });
                                let entity = format!("world/cameras/node{}", c.node_id);
                                /* Mat3x3 From<[[f32;3];3]> takes COLUMNS; the
                                 * columns of R^T are the rows of R. */
                                record_log_error(stream.log_static(
                                    entity.as_str(),
                                    &rerun::Transform3D::from_translation_mat3x3(centre, r),
                                ), &mut first_error);
                                record_log_error(stream.log_static(
                                    entity.as_str(),
                                    &rerun::Pinhole::new([
                                        [c.fx, 0.0, 0.0],
                                        [0.0, c.fy, 0.0],
                                        [c.cx, c.cy, 1.0],
                                    ])
                                    .with_resolution([c.width as f32, c.height as f32])
                                    .with_camera_xyz(rerun::components::ViewCoordinates::RDF)
                                    .with_image_plane_distance(300.0)
                                    // Bright frustum: the default grey vanishes on the dark 3D background.
                                    .with_color([120, 200, 255])
                                    .with_line_width(rerun::components::Radius::new_ui_points(1.5)),
                                ), &mut first_error);
                            }
                        }
                        Sample::Rays(mut r) => {
                            if r.capture_us == 0 { r.capture_us = last_capture_us; }
                            /* Rays as line segments from each camera toward
                             * the solution, so the viewer shows WHY a
                             * triangulation succeeded or missed. Drawn to a
                             * fixed length when there is no intersection -
                             * the direction is the information. */
                            let base = *first_tick.get_or_insert(r.capture_us);
                            stream.set_duration_secs(
                                "tick",
                                (r.capture_us.saturating_sub(base)) as f64 / 1e6,
                            );
                            stream.set_time_sequence("trigger", r.capture_us as i64);

                            const RAY_LEN_MM: f32 = 3000.0;
                            for (camera_id, origin, dir) in &r.rays {
                                let end = match r.point {
                                    Some(p) => p,
                                    None => [
                                        origin[0] + dir[0] * RAY_LEN_MM,
                                        origin[1] + dir[1] * RAY_LEN_MM,
                                        origin[2] + dir[2] * RAY_LEN_MM,
                                    ],
                                };
                                record_log_error(stream.log(
                                    format!("world/rays/camera{camera_id}"),
                                    &rerun::LineStrips3D::new([vec![*origin, end]]),
                                ), &mut first_error);
                            }
                            record_log_error(stream.log(
                                "estimator/ray_count",
                                &rerun::Scalars::single(r.rays.len() as f64),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                "estimator/min_cameras",
                                &rerun::Scalars::single(r.min_cameras as f64),
                            ), &mut first_error);
                            record_log_error(stream
                                .log("estimator/gate_mm", &rerun::Scalars::single(r.gate_mm)), &mut first_error);
                            if let Some(residual) = r.max_residual_mm {
                                /* Plotted against gate_mm: a near-miss is
                                 * invisible in the pose stream and obvious
                                 * here. */
                                record_log_error(stream.log(
                                    "estimator/max_residual_mm",
                                    &rerun::Scalars::single(residual),
                                ), &mut first_error);
                            }
                            if let Some(point) = r.point {
                                record_log_error(stream.log(
                                    "world/intersection",
                                    &rerun::Points3D::new([point]),
                                ), &mut first_error);
                            }
                            /* Encode the rejection reason as a number so it
                             * plots beside the geometry: 0 ok, 1 quorum,
                             * 2 no_intersection, 3 gate. */
                            let reason = match r.rejected {
                                "" => 0.0,
                                "quorum" => 1.0,
                                "no_intersection" => 2.0,
                                _ => 3.0,
                            };
                            record_log_error(stream.log(
                                "estimator/rejected",
                                &rerun::Scalars::single(reason),
                            ), &mut first_error);
                        }
                        Sample::Track(mut t) => {
                            if t.capture_us == 0 { t.capture_us = last_capture_us; }
                            let base = *first_tick.get_or_insert(t.capture_us);
                            stream.set_duration_secs(
                                "tick",
                                (t.capture_us.saturating_sub(base)) as f64 / 1e6,
                            );
                            stream.set_time_sequence("trigger", t.capture_us as i64);

                            record_log_error(stream.log(
                                "world/track/measured",
                                &rerun::Points3D::new([t.measured]),
                            ), &mut first_error);
                            record_log_error(stream.log(
                                "world/track/filtered",
                                &rerun::Points3D::new([t.filtered]),
                            ), &mut first_error);
                            record_log_error(stream
                                .log("track/jump_mm", &rerun::Scalars::single(t.jump_mm)), &mut first_error);
                            /* A reset means the track BROKE: the measurement
                             * was too far from the prediction to be the same
                             * marker. Invisible in smoothed output, and
                             * exactly what a jitter complaint is about. */
                            record_log_error(stream.log(
                                "track/reset",
                                &rerun::Scalars::single(if t.reset { 1.0 } else { 0.0 }),
                            ), &mut first_error);
                        }
                        Sample::NodeState(n) => {
                            /* Settings and health share the timeline so a change
                             * mid-run is visible against the footage it changed. */
                            let node = n.node_id;
                            /* Metric first, node as the leaf - same grouping as
                             * the camera scalars, so all nodes' exposure_rows
                             * or drift_ppm share one chart instead of one chart
                             * per node. */
                            let mut scalar = |name: &str, value: f64| {
                                record_log_error(stream.log(
                                    format!("node/{name}/node{node}"),
                                    &rerun::Scalars::single(value),
                                ), &mut first_error);
                            };
                            if let Some(v) = n.exposure_rows { scalar("exposure_rows", v as f64); }
                            if let Some(v) = n.gain { scalar("gain", v as f64); }
                            if let Some(v) = n.vts { scalar("vts", v as f64); }
                            if let Some(v) = n.jpeg_quality { scalar("jpeg_quality", v as f64); }
                            scalar("clock_valid", if n.clock_valid { 1.0 } else { 0.0 });
                            if let Some(v) = n.clock_rev { scalar("clock_rev", v as f64); }
                            if let Some(v) = n.drift_ppm { scalar("drift_ppm", v); }
                            if let Some(v) = n.resid_ns_std { scalar("resid_ns_std", v); }
                            if let Some(v) = n.largest_dma { scalar("largest_dma", v as f64); }
                            if let Some(v) = n.free_internal { scalar("free_internal", v as f64); }
                        }
                        Sample::CalibrationMetadata(json) => {
                            record_log_error(stream.log_static(
                                "calibration/session",
                                &rerun::TextDocument::new(json).with_media_type("application/json"),
                            ), &mut first_error);
                        }
                        Sample::Calibration(c) => {
                            let entity = match c.node_id {
                                Some(node) => format!("calibration/{}/node{node}", c.kind),
                                None => format!("calibration/{}", c.kind),
                            };
                            if let Some(reproj) = c.reproj_px {
                                record_log_error(stream.log(
                                    format!("{entity}/reproj_px"),
                                    &rerun::Scalars::single(reproj),
                                ), &mut first_error);
                            }
                            if let Some(v) = c.fov_x_deg {
                                record_log_error(stream
                                    .log(format!("{entity}/fov_x_deg"), &rerun::Scalars::single(v)), &mut first_error);
                            }
                            if let Some(v) = c.fov_y_deg {
                                record_log_error(stream
                                    .log(format!("{entity}/fov_y_deg"), &rerun::Scalars::single(v)), &mut first_error);
                            }
                            if let Some(v) = c.n_images {
                                record_log_error(stream.log(
                                    format!("{entity}/n_images"),
                                    &rerun::Scalars::single(v as f64),
                                ), &mut first_error);
                            }
                            if let (Some(w), Some(h)) = (c.image_width, c.image_height) {
                                record_log_error(stream.log(
                                    format!("{entity}/image_size"),
                                    &rerun::Scalars::new(vec![w as f64, h as f64]),
                                ), &mut first_error);
                            }
                            if !c.per_image_errors.is_empty() {
                                record_log_error(stream.log(
                                    format!("{entity}/per_image_errors"),
                                    &rerun::Scalars::new(c.per_image_errors),
                                ), &mut first_error);
                            }
                            if !c.accepted_indices.is_empty() {
                                record_log_error(stream.log(
                                    format!("{entity}/accepted_indices"),
                                    &rerun::Scalars::new(
                                        c.accepted_indices.iter().map(|i| *i as f64).collect::<Vec<_>>(),
                                    ),
                                ), &mut first_error);
                            }
                            if !c.rejected_indices.is_empty() {
                                record_log_error(stream.log(
                                    format!("{entity}/rejected_indices"),
                                    &rerun::Scalars::new(
                                        c.rejected_indices.iter().map(|i| *i as f64).collect::<Vec<_>>(),
                                    ),
                                ), &mut first_error);
                            }
                            if !c.dist.is_empty() {
                                record_log_error(stream
                                    .log(format!("{entity}/dist"), &rerun::Scalars::new(c.dist)), &mut first_error);
                            }
                            record_log_error(stream.log(
                                format!("{entity}/values"),
                                &rerun::Scalars::new(c.values),
                            ), &mut first_error);
                        }
                    }
                }
                record_log_error(stream.flush_blocking(), &mut first_error);
                first_error.map_or(Ok(()), Err)
            })
            .map_err(|e| format!("cannot spawn writer: {e}"))?;

        *guard = Some(Inner {
            sender,
            writer,
            path: path.clone(),
            source: source.to_string(),
        });
        self.recorded.store(0, Ordering::Relaxed);
        self.dropped.store(0, Ordering::Relaxed);
        self.rig_pending.store(true, Ordering::Relaxed);
        self.active.store(true, Ordering::Relaxed);
        Ok(path)
    }

    /// Stop recording. Dropping the sender ends the writer, which flushes;
    /// joining it means the returned file is complete. Callers open it right
    /// away (the UI's "open saved .rrd"), so returning early raced the flush.
    pub fn stop(&self) -> Result<PathBuf, String> {
        self.active.store(false, Ordering::Relaxed);
        let inner = self.inner.lock().map_err(|_| "recorder lock poisoned")?.take();
        let Some(Inner { sender, writer, path, .. }) = inner else {
            return Err("not recording".into());
        };
        drop(sender);
        writer.join().map_err(|_| "Rerun writer panicked".to_string())??;
        Ok(path)
    }

    /// Hand a frame to the recorder. MUST stay cheap: this runs on the publish
    /// path for every frame from every camera.
    pub fn record(&self, frame: RecordedFrame) {
        self.submit(Sample::Frame(frame));
    }

    pub fn record_gray(&self, frame: RecordedFrame) {
        self.submit(Sample::GrayFrame(frame));
    }

    /// Hand detected markers to the recorder. MUST stay cheap: this runs on the
    /// IRP1 UDP receive loop, which is more latency-sensitive than the camera
    /// path - a stall here delays every subsequent datagram.
    pub fn record_centroids(&self, centroids: RecordedCentroids) {
        self.submit(Sample::Centroids(centroids));
    }

    /// Record a triangulated pose plus estimator health. Called from the same
    /// IRP1 loop as centroids, so it carries the same non-blocking contract.
    pub fn record_pose(&self, pose: RecordedPose) {
        self.submit(Sample::Pose(pose));
    }

    /// A closed group's live track ids and body names (see `Sample::Live`).
    pub fn record_live(&self, capture_us: u64, tracks: Vec<u64>, bodies: Vec<String>) {
        self.submit(Sample::Live { capture_us, tracks, bodies });
    }

    /// True once per recording: the caller should log the rig now.
    pub fn take_rig_pending(&self) -> bool {
        self.rig_pending.swap(false, Ordering::Relaxed)
    }

    /// Record the rig (K, resolution, pose per camera) the session tracks with.
    pub fn record_body(&self, body: RecordedBody) {
        self.submit(Sample::Body(body));
    }

    pub fn record_arm(&self, arm: RecordedArm) {
        self.submit(Sample::Arm(arm));
    }

    pub fn record_rig(&self, cameras: Vec<RecordedCamera>) {
        self.submit(Sample::Rig(cameras));
    }

    /// Record one triangulation attempt: the rays, the intersection, and the
    /// gate decision. Called on the estimator flush path, so it keeps the same
    /// non-blocking contract as every other entry point.
    pub fn record_rays(&self, rays: RecordedRays) {
        self.submit(Sample::Rays(rays));
    }

    /// Record a Kalman track update including whether the track reset.
    pub fn record_track(&self, track: RecordedTrack) {
        self.submit(Sample::Track(track));
    }

    /// Record a node's sensor configuration and health. Sampled periodically
    /// off the hot path, but routed through the same queue so one budget
    /// governs everything.
    pub fn record_node_state(&self, state: RecordedNodeState) {
        self.submit(Sample::NodeState(state));
    }

    /// Record the machine-readable calibration session contract.
    pub fn record_calibration_metadata(&self, metadata: serde_json::Value) {
        if let Ok(json) = serde_json::to_string_pretty(&metadata) {
            self.submit(Sample::CalibrationMetadata(json));
        }
    }

    /// Record a calibration solve result.
    pub fn record_calibration(&self, calibration: RecordedCalibration) {
        self.submit(Sample::Calibration(calibration));
    }

    fn submit(&self, sample: Sample) {
        if !self.is_active() {
            return;
        }
        let Ok(guard) = self.inner.lock() else { return };
        let Some(inner) = guard.as_ref() else { return };
        match inner.sender.try_send(sample) {
            Ok(()) => {
                self.recorded.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) => {
                /* Writer is behind. Shed this frame and count it - never block
                 * the publish path and never grow the queue. */
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.active.store(false, Ordering::Relaxed);
            }
        }
    }
}

fn record_log_error<T, E: std::fmt::Display>(result: Result<T, E>, first: &mut Option<String>) {
    if let Err(error) = result {
        first.get_or_insert_with(|| format!("Rerun log failed: {error}"));
    }
}

pub type SharedRecorder = Arc<FrameRecorder>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_timestamps_preserve_inter_node_skew() {
        /* The absolute timeline exists so a frame can be identified to
         * microsecond accuracy in real time. Two properties must hold:
         *
         *  1. The anchor is taken ONCE. If it were recomputed per sample, each
         *     node's network transit would leak into its timestamp and the
         *     measured skew between nodes would become transit noise rather
         *     than sensor reality.
         *  2. Differences survive exactly. node_us -> unix_us is a pure offset,
         *     so a 300 us sensor skew must still read as 300 us. */
        let mut anchor = None;
        // First sample fixes the offset: unix 1_700_000_000_000_000 at node 5_000_000.
        let first = anchor_unix_us(&mut anchor, 5_000_000, 1_700_000_000_000_000).unwrap();
        assert_eq!(first, 1_700_000_000_000_000 - 5_000_000);

        /* A later frame arriving 40 ms late (queueing, retransmit, scheduler)
         * must NOT move the anchor. */
        let second = anchor_unix_us(&mut anchor, 5_100_000, 1_700_000_000_140_000).unwrap();
        assert_eq!(second, first, "anchor must be taken once, not re-derived");

        // Two nodes exposing 300 us apart on the shared timebase.
        let node_a = 6_000_000u64;
        let node_b = 6_000_300u64;
        let unix_a = node_a as i64 + first;
        let unix_b = node_b as i64 + first;
        assert_eq!(unix_b - unix_a, 300, "skew must survive the conversion");
        // And the absolute value lands where it should.
        assert_eq!(unix_a, 1_700_000_001_000_000);

        /* Garbage in must not poison the anchor: a sample with no wall-clock
         * (unix 0) or no node clock leaves it unset rather than producing
         * timestamps near 1970. */
        let mut empty = None;
        assert!(anchor_unix_us(&mut empty, 5_000_000, 0).is_none());
        assert!(anchor_unix_us(&mut empty, 0, 1_700_000_000_000_000).is_none());
    }

    fn centroids(node: u8, capture: u64) -> RecordedCentroids {
        RecordedCentroids {
            node_id: node,
            capture_us: capture,
                tick_us: 0,
            arrival_unix_us: 1_700_000_000_000_000,
            width: 320,
            height: 240,
            points: vec![(10.0, 20.0), (30.0, 40.0)],
        }
    }

    fn frame(node: u8, tick: u64) -> RecordedFrame {
        RecordedFrame {
            node_id: node,
            tick_us: tick,
            capture_us: tick,
                sequence: 1,
            arrival_unix_us: 1_700_000_000_000_000,
            width: 320,
            height: 240,
            jpeg: vec![0xFF, 0xD8, 0x00, 0x01],
        }
    }

    #[test]
    fn raw_gray_and_jpeg_log_distinct_image_archetypes() {
        let recorder = FrameRecorder::new();
        let dir = std::env::temp_dir().join(format!("image-archetypes-{}", std::process::id()));
        let path = recorder.start(&dir, "preview").unwrap();
        let mut gray = frame(1, 1);
        gray.width = 2;
        gray.height = 2;
        gray.jpeg = vec![1, 2, 3, 4];
        recorder.record_gray(gray);
        recorder.record(frame(2, 2));
        recorder.stop().unwrap();
        let file = std::fs::File::open(path).unwrap();
        let mut seen = std::collections::HashMap::<String, Vec<String>>::new();
        for msg in re_log_encoding::DecoderApp::decode_lazy(std::io::BufReader::new(file)).flatten() {
            let re_log_types::LogMsg::ArrowMsg(_, arrow) = msg else { continue };
            let Ok(chunk) = re_chunk::Chunk::from_arrow_msg(&arrow) else { continue };
            seen.entry(chunk.entity_path().to_string()).or_default()
                .extend(chunk.components().keys().map(|component| component.to_string()));
        }
        assert!(seen["/camera/image/node1"].iter().any(|component| component.contains("Image:format")), "raw Y8 must carry image dimensions and grayscale format: {seen:?}");
        assert!(seen["/camera/image/node2"].iter().any(|component| component.contains("EncodedImage")), "JPEG must stay encoded: {seen:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stop_reports_writer_panic() {
        let recorder = FrameRecorder::new();
        let (sender, receiver) = sync_channel(1);
        let writer = std::thread::spawn(move || -> Result<(), String> { drop(receiver); panic!("test writer fault"); });
        *recorder.inner.lock().unwrap() = Some(Inner { sender, writer, path: PathBuf::from("unused"), source: "test".into() });
        assert!(recorder.stop().unwrap_err().contains("Rerun writer panicked"));
        let mut first = None;
        record_log_error(Err::<(), _>("disk error"), &mut first);
        assert_eq!(first.as_deref(), Some("Rerun log failed: disk error"));
    }

    #[test]
    fn idle_recorder_ignores_frames() {
        /* The publish path calls record() for every frame whether or not a
         * recording is running, so the idle case must cost nothing and must
         * not count anything. */
        let recorder = FrameRecorder::new();
        assert!(!recorder.is_active());
        recorder.record(frame(0, 1));
        assert_eq!(recorder.recorded(), 0);
        assert_eq!(recorder.dropped(), 0);
    }

    #[test]
    fn stop_without_start_is_an_error_not_a_panic() {
        let recorder = FrameRecorder::new();
        assert!(recorder.stop().is_err());
    }

    #[test]
    fn queue_depth_is_bounded() {
        /* The load-bearing property: a recorder that can grow without limit
         * takes the server down during a long capture. */
        assert!(QUEUE_DEPTH > 0, "queue must be bounded");
        assert!(
            QUEUE_DEPTH <= 1024,
            "queue depth {QUEUE_DEPTH} is large enough to hold hundreds of MB of JPEG"
        );
    }

    #[test]
    fn full_queue_drops_instead_of_blocking() {
        /* Drive a real channel of the same shape with no reader, and prove
         * try_send sheds rather than waits. If this ever blocks, the publish
         * path blocks with it. */
        let (sender, receiver) = sync_channel::<Sample>(4);
        let mut sent = 0;
        let mut shed = 0;
        for tick in 0..64 {
            match sender.try_send(Sample::Frame(frame(0, tick))) {
                Ok(()) => sent += 1,
                Err(TrySendError::Full(_)) => shed += 1,
                Err(TrySendError::Disconnected(_)) => break,
            }
        }
        assert_eq!(sent, 4, "channel accepted more than its bound");
        assert_eq!(shed, 60, "frames past the bound must be shed, not queued");
        drop(receiver);
    }

    #[test]
    fn centroid_submit_never_blocks_the_tracking_loop() {
        /* The IRP1 receive loop is more latency-sensitive than the camera path:
         * a stall here delays every subsequent datagram, so tracking would slow
         * down whenever the disk hiccups. Prove the enqueue sheds instead of
         * waiting, and that it stays fast when the queue is already full. */
        let (sender, receiver) = sync_channel::<Sample>(4);
        for _ in 0..4 {
            sender
                .try_send(Sample::Centroids(centroids(0, 1)))
                .expect("should accept up to the bound");
        }

        let start = std::time::Instant::now();
        let mut shed = 0;
        for _ in 0..1000 {
            if sender.try_send(Sample::Centroids(centroids(0, 2))).is_err() {
                shed += 1;
            }
        }
        let elapsed = start.elapsed();

        assert_eq!(shed, 1000, "a full queue must shed every extra sample");
        assert!(
            elapsed < std::time::Duration::from_millis(50),
            "1000 sheds took {elapsed:?} - the tracking loop would be stalled"
        );
        drop(receiver);
    }

    #[test]
    fn idle_recorder_ignores_centroids_too() {
        let recorder = FrameRecorder::new();
        recorder.record_centroids(centroids(0, 1));
        assert_eq!(recorder.recorded(), 0);
        assert_eq!(recorder.dropped(), 0);
    }

    #[test]
    fn every_sample_type_shares_one_budget() {
        /* All five sources go through one bounded queue on purpose: separate
         * budgets let a chatty source starve a quiet one, and make total
         * memory the SUM of the bounds rather than one known number. */
        let (sender, receiver) = sync_channel::<Sample>(3);
        let samples = vec![
            Sample::Frame(frame(0, 1)),
            Sample::Centroids(centroids(0, 1)),
            Sample::Pose(RecordedPose {
                marker_id: 1,
                position: [0.0, 1.0, 2.0],
                hits: 3,
                capture_us: 1,
                quorum_yield: Some(0.9),
                late_observations: 0,
                velocity: [0.0; 3],
                state: "confirmed",
                quality: 1.0,
            }),
            Sample::NodeState(RecordedNodeState {
                node_id: 0,
                exposure_rows: Some(400),
                gain: Some(16.0),
                vts: Some(500),
                jpeg_quality: Some(20),
                clock_valid: true,
                clock_rev: Some(42),
                drift_ppm: Some(1.8),
                resid_ns_std: Some(3.2),
                largest_dma: Some(31744),
                free_internal: Some(101195),
            }),
            Sample::Calibration(RecordedCalibration {
                kind: "intrinsic",
                node_id: Some(0),
                reproj_px: Some(0.48),
                values: vec![1.0, 2.0, 3.0],
                per_image_errors: Vec::new(),
                accepted_indices: Vec::new(),
                rejected_indices: Vec::new(),
                fov_x_deg: None,
                fov_y_deg: None,
                dist: Vec::new(),
                image_width: None,
                image_height: None,
                n_images: None,
            }),
        ];
        let mut accepted = 0;
        let mut shed = 0;
        for sample in samples {
            match sender.try_send(sample) {
                Ok(()) => accepted += 1,
                Err(TrySendError::Full(_)) => shed += 1,
                Err(TrySendError::Disconnected(_)) => break,
            }
        }
        assert_eq!(accepted, 3, "one shared bound must apply to every type");
        assert_eq!(shed, 2, "overflow must shed regardless of sample type");
        drop(receiver);
    }

    #[test]
    fn idle_recorder_ignores_every_source() {
        /* Each entry point is called unconditionally by its pipeline, so an
         * idle recorder must be free on ALL of them, not just frames. */
        let recorder = FrameRecorder::new();
        recorder.record(frame(0, 1));
        recorder.record_centroids(centroids(0, 1));
        recorder.record_pose(RecordedPose {
            marker_id: 1,
            position: [0.0; 3],
            hits: 1,
            capture_us: 1,
            quorum_yield: None,
            late_observations: 0,
                velocity: [0.0; 3],
                state: "confirmed",
                quality: 1.0,
        });
        recorder.record_node_state(RecordedNodeState {
            node_id: 0,
            exposure_rows: None,
            gain: None,
            vts: None,
            jpeg_quality: None,
            clock_valid: false,
            clock_rev: None,
            drift_ppm: None,
            resid_ns_std: None,
            largest_dma: None,
            free_internal: None,
        });
        recorder.record_calibration(RecordedCalibration {
            kind: "extrinsic",
            node_id: None,
            reproj_px: None,
            values: vec![],
                per_image_errors: Vec::new(),
                accepted_indices: Vec::new(),
                rejected_indices: Vec::new(),
                fov_x_deg: None,
                fov_y_deg: None,
                dist: Vec::new(),
                image_width: None,
                image_height: None,
                n_images: None,
        });
        assert_eq!(recorder.recorded(), 0);
        assert_eq!(recorder.dropped(), 0);
    }

    fn rays_sample(rejected: &'static str, point: Option<[f32; 3]>) -> RecordedRays {
        RecordedRays {
            capture_us: 1,
            rays: vec![
                (0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (2, [0.0, 1000.0, 0.0], [1.0, -1.0, 0.0]),
            ],
            point,
            max_residual_mm: Some(12.0),
            gate_mm: 100.0,
            min_cameras: 2,
            rejected,
        }
    }

    #[test]
    fn rejected_triangulations_are_still_recorded() {
        /* The whole point of recording rays is explaining FAILURES. If only
         * successful triangulations were logged, the recording would show a
         * gap exactly where the interesting event happened - which is the
         * same blindness the pose stream already has. */
        let (sender, receiver) = sync_channel::<Sample>(8);
        for reason in ["", "quorum", "no_intersection", "gate"] {
            let point = if reason.is_empty() { Some([1.0, 2.0, 3.0]) } else { None };
            sender
                .try_send(Sample::Rays(rays_sample(reason, point)))
                .expect("every outcome must be accepted, not just successes");
        }

        let mut seen = Vec::new();
        while let Ok(sample) = receiver.try_recv() {
            if let Sample::Rays(r) = sample {
                seen.push((r.rejected, r.point.is_some(), r.rays.len()));
            }
        }
        assert_eq!(
            seen,
            vec![
                ("", true, 2),
                ("quorum", false, 2),
                ("no_intersection", false, 2),
                ("gate", false, 2),
            ],
            "a rejected attempt must keep its rays and its reason"
        );
    }

    #[test]
    fn track_reset_is_preserved() {
        /* A reset means the track broke. If the flag were dropped, a swap or
         * teleport would look like smooth motion in the recording. */
        let (sender, receiver) = sync_channel::<Sample>(4);
        sender
            .try_send(Sample::Track(RecordedTrack {
                capture_us: 1,
                measured: [900.0, 0.0, 0.0],
                filtered: [10.0, 0.0, 0.0],
                jump_mm: 890.0,
                reset: true,
            }))
            .expect("accepted");
        match receiver.try_recv() {
            Ok(Sample::Track(t)) => {
                assert!(t.reset, "reset flag must survive the queue");
                assert!(t.jump_mm > 500.0, "jump distance must survive too");
                assert_ne!(
                    t.measured, t.filtered,
                    "measured and filtered must stay distinguishable"
                );
            }
            _ => panic!("expected a track sample"),
        }
    }

    #[test]
    fn start_twice_is_refused() {
        /* Two recordings would interleave into one file. */
        let dir = std::env::temp_dir().join("mocap-recorder-test");
        let recorder = FrameRecorder::new();
        if recorder.start(&dir, "preview").is_ok() {
            assert!(
                recorder.start(&dir, "tracking").is_err(),
                "started a second recording over a running one"
            );
            let _ = recorder.stop();
        }
    }

    #[test]
    fn centroids_share_the_frame_timeline_instant() {
        // A synchronized sample must use the COMMANDED slot, not the node's
        // own sensor time - otherwise detections land beside their frame by
        // exactly the per-node skew and cannot be matched to a slot.
        assert_eq!(centroid_slot_us(1_000, 1_005), 1_000);
        // Two nodes with different capture times in the SAME slot must agree.
        assert_eq!(centroid_slot_us(1_000, 1_005), centroid_slot_us(1_000, 1_042));
        // Free-running has no commanded slot, so capture time is all there is.
        assert_eq!(centroid_slot_us(0, 1_005), 1_005);
    }

    #[test]
    fn tick_timeline_follows_actual_capture_not_the_trigger() {
        // Two nodes answering the SAME trigger with different sensor lag must
        // land on different points of the `tick` timeline - that difference is
        // the framesync evidence. Keying the timeline on tick_us collapsed
        // both onto one instant and made every rig look perfectly synced.
        let base = 1_000_000u64; // first frame's commanded tick
        let early = tick_offset_secs(1_000_100, base); // node lagged 100 us
        let late = tick_offset_secs(1_005_100, base); // node lagged 5100 us
        assert!(
            (late - early - 0.005).abs() < 1e-9,
            "5 ms of sensor lag must survive onto the timeline, got {early} vs {late}"
        );

        // A sensor that fires BEFORE the first frame's tick must go negative,
        // not saturate to zero - saturation silently hides early capture.
        assert!(
            tick_offset_secs(base - 2_000, base) < 0.0,
            "capture before the base tick must stay negative"
        );
    }

    #[test]
    fn labelled_recordings_keep_their_source_application_id() {
        // The viewer pairs blueprint to recording by application id, so a
        // labelled capture must land on the SAME id as its bare source -
        // otherwise every labelled recording opens on the auto-layout while
        // still looking like a healthy file.
        assert_eq!(application_id_for("preview"), "mocap_preview");
        assert_eq!(
            application_id_for("preview-stopwatch-4node"),
            application_id_for("preview"),
            "a label must not change the application id"
        );
        assert_eq!(application_id_for("tracking-run7"), "mocap_tracking");
        // An unknown source still needs a usable id rather than a panic.
        assert_eq!(application_id_for("calibration"), "mocap");
    }
}
