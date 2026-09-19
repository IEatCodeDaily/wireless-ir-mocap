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
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// Detected markers for one camera at one capture instant.
///
/// Tracking does not produce images - it produces centroids on the IRP1 UDP
/// path, which is a latency-sensitive receive loop. Recording must cost it no
/// more than the camera path: clone, enqueue, return.
pub struct RecordedCentroids {
    pub node_id: u8,
    pub capture_us: u64,
    pub width: u16,
    pub height: u16,
    /// (x, y) in pixels, already row-corrected by the caller if applicable.
    pub points: Vec<(f32, f32)>,
}

/// What the writer thread consumes. One queue keeps ordering and back-pressure
/// in one place rather than two competing budgets.
pub enum Sample {
    Frame(RecordedFrame),
    Centroids(RecordedCentroids),
}

struct Inner {
    sender: SyncSender<Sample>,
    path: PathBuf,
    source: String,
}

/// Records frames to a Rerun `.rrd` from the publish path without blocking it.
pub struct FrameRecorder {
    inner: Mutex<Option<Inner>>,
    active: AtomicBool,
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
         * small, so map it to a static rather than leaking a String. */
        let app_id: &'static str = match source {
            "preview" => "mocap_preview",
            "intrinsic" => "mocap_intrinsic",
            "extrinsic" => "mocap_extrinsic",
            "tracking" => "mocap_tracking",
            _ => "mocap",
        };
        let stream = rerun::RecordingStreamBuilder::new(app_id)
            .save(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;

        let (sender, receiver) = sync_channel::<Sample>(QUEUE_DEPTH);

        /* The writer owns the stream. Every expensive operation - JPEG bytes
         * into the log, timeline bookkeeping, disk - happens here, never on
         * the publish path. */
        std::thread::Builder::new()
            .name("rerun-writer".into())
            .spawn(move || {
                let mut first_tick: Option<u64> = None;
                while let Ok(sample) = receiver.recv() {
                    match sample {
                        Sample::Frame(frame) => {
                            let base = *first_tick.get_or_insert(frame.tick_us);
                            /* Log against the TRIGGER tick, not arrival: that
                             * is what makes a dropped frame a visible gap when
                             * scrubbing instead of an invisible one. */
                            stream.set_duration_secs(
                                "tick",
                                (frame.tick_us.saturating_sub(base)) as f64 / 1e6,
                            );
                            stream.set_time_sequence("trigger", frame.tick_us as i64);

                            let entity = format!("camera/node{}/image", frame.node_id);
                            let image =
                                rerun::EncodedImage::from_file_contents(frame.jpeg.clone());
                            let _ = stream.log(entity, &image);

                            let bytes = rerun::Scalars::single(frame.jpeg.len() as f64);
                            let _ = stream
                                .log(format!("camera/node{}/bytes", frame.node_id), &bytes);
                        }
                        Sample::Centroids(c) => {
                            /* Centroids share the capture clock with frames, so
                             * logging them on the same timeline lets the viewer
                             * overlay detections on the image that produced
                             * them. */
                            let base = *first_tick.get_or_insert(c.capture_us);
                            stream.set_duration_secs(
                                "tick",
                                (c.capture_us.saturating_sub(base)) as f64 / 1e6,
                            );
                            stream.set_time_sequence("trigger", c.capture_us as i64);

                            let points: Vec<[f32; 2]> =
                                c.points.iter().map(|&(x, y)| [x, y]).collect();
                            let count = points.len() as f64;
                            let _ = stream.log(
                                format!("camera/node{}/centroids", c.node_id),
                                &rerun::Points2D::new(points),
                            );
                            let _ = stream.log(
                                format!("camera/node{}/marker_count", c.node_id),
                                &rerun::Scalars::single(count),
                            );
                        }
                    }
                }
                stream.flush_blocking();
            })
            .map_err(|e| format!("cannot spawn writer: {e}"))?;

        *guard = Some(Inner {
            sender,
            path: path.clone(),
            source: source.to_string(),
        });
        self.recorded.store(0, Ordering::Relaxed);
        self.dropped.store(0, Ordering::Relaxed);
        self.active.store(true, Ordering::Relaxed);
        Ok(path)
    }

    /// Stop recording. Dropping the sender ends the writer, which flushes.
    pub fn stop(&self) -> Result<PathBuf, String> {
        self.active.store(false, Ordering::Relaxed);
        let mut guard = self.inner.lock().map_err(|_| "recorder lock poisoned")?;
        match guard.take() {
            Some(inner) => Ok(inner.path),
            None => Err("not recording".into()),
        }
    }

    /// Hand a frame to the recorder. MUST stay cheap: this runs on the publish
    /// path for every frame from every camera.
    pub fn record(&self, frame: RecordedFrame) {
        self.submit(Sample::Frame(frame));
    }

    /// Hand detected markers to the recorder. MUST stay cheap: this runs on the
    /// IRP1 UDP receive loop, which is more latency-sensitive than the camera
    /// path - a stall here delays every subsequent datagram.
    pub fn record_centroids(&self, centroids: RecordedCentroids) {
        self.submit(Sample::Centroids(centroids));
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

pub type SharedRecorder = Arc<FrameRecorder>;

#[cfg(test)]
mod tests {
    use super::*;

    fn centroids(node: u8, capture: u64) -> RecordedCentroids {
        RecordedCentroids {
            node_id: node,
            capture_us: capture,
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
            width: 320,
            height: 240,
            jpeg: vec![0xFF, 0xD8, 0x00, 0x01],
        }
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
}
