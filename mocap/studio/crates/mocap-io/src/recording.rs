//! Loss-accounted MCAP session recording for accepted centroid packets.
//!
//! The real-time UDP listener only enqueues owned records. A dedicated writer
//! serializes JSON messages into an indexed MCAP file and periodically closes
//! chunks so an interrupted capture remains recoverable. Queue saturation is
//! visible in `status()`; it is never silently treated as a successful record.

use mcap::{records::MessageHeader, Writer};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const QUEUE_CAPACITY: usize = 8192;
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const CENTROID_SCHEMA: &[u8] = br#"{
  "$schema":"https://json-schema.org/draft/2020-12/schema",
  "title":"MocapCentroidFrameV1","type":"object",
  "required":["host_time_ns","camera_id","source_ip","sequence","boot_nonce","capture_us","markers"],
  "properties":{
    "host_time_ns":{"type":"integer"},"camera_id":{"type":"integer"},
    "source_ip":{"type":"string"},"sequence":{"type":"integer"},
    "boot_nonce":{"type":"integer"},"capture_us":{"type":"integer"},
    "row_period_ns":{"type":"integer"},
    "width":{"type":"integer"},"height":{"type":"integer"},
    "frame_ready_us":{"type":"integer"},"detection_us":{"type":"integer"},
    "preprocess_us":{"type":"integer"},"flags":{"type":"integer"},
    "clock_rev":{"type":"integer"},"clock_uncertainty_us":{"type":"integer"},
    "markers":{"type":"array","items":{"type":"object","required":["x","y","area","peak","flags"],
      "properties":{"x":{"type":"number"},"y":{"type":"number"},"area":{"type":"integer"},
      "peak":{"type":"integer"},"flags":{"type":"integer"}}}}
  }
}"#;

#[derive(Clone, Debug, Serialize)]
pub struct RecordedMarker {
    pub x: f32,
    pub y: f32,
    pub area: u16,
    pub peak: u8,
    pub flags: u8,
}

#[derive(Clone, Debug, Serialize)]
pub struct CentroidRecord {
    pub host_time_ns: u64,
    pub camera_id: u8,
    pub source_ip: String,
    pub sequence: u32,
    pub boot_nonce: u32,
    pub capture_us: u64,
    /// Rolling-shutter row period; marker y * this = its offset from capture_us.
    /// Without it a recording cannot be reprocessed into correct capture times.
    pub row_period_ns: u32,
    pub width: u16,
    pub height: u16,
    pub frame_ready_us: u16,
    pub detection_us: u16,
    pub preprocess_us: u16,
    pub flags: u8,
    pub clock_rev: u16,
    pub clock_uncertainty_us: u16,
    pub markers: Vec<RecordedMarker>,
}

impl CentroidRecord {
    pub fn now_ns() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos().min(u128::from(u64::MAX)) as u64)
            .unwrap_or(1)
            .max(1)
    }
}

enum RecMsg {
    Entry(CentroidRecord),
    Stop(mpsc::Sender<Result<(), String>>),
}

#[derive(Default)]
struct Counters {
    enqueued: AtomicU64,
    written: AtomicU64,
    dropped: AtomicU64,
    write_errors: AtomicU64,
}

struct ActiveRecorder {
    tx: SyncSender<RecMsg>,
    path: String,
    counters: Arc<Counters>,
}

static ACTIVE: Mutex<Option<ActiveRecorder>> = Mutex::new(None);

#[derive(Clone, Debug, Default, Serialize)]
pub struct RecordingStatus {
    pub active: bool,
    pub path: Option<String>,
    pub enqueued: u64,
    pub written: u64,
    pub dropped: u64,
    pub write_errors: u64,
}

fn counter_snapshot(active: &ActiveRecorder) -> RecordingStatus {
    RecordingStatus {
        active: true,
        path: Some(active.path.clone()),
        enqueued: active.counters.enqueued.load(Ordering::Relaxed),
        written: active.counters.written.load(Ordering::Relaxed),
        dropped: active.counters.dropped.load(Ordering::Relaxed),
        write_errors: active.counters.write_errors.load(Ordering::Relaxed),
    }
}

fn writer_thread(
    path: PathBuf,
    rx: Receiver<RecMsg>,
    ready: mpsc::Sender<Result<(), String>>,
    counters: Arc<Counters>,
) {
    let result = (|| -> Result<(), String> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("create {}: {error}", path.display()))?;
        let mut writer = Writer::new(BufWriter::new(file))
            .map_err(|error| format!("initialize MCAP: {error}"))?;
        let schema = writer
            .add_schema("MocapCentroidFrameV1", "jsonschema", CENTROID_SCHEMA)
            .map_err(|error| format!("add MCAP schema: {error}"))?;
        let channel = writer
            .add_channel(schema, "/mocap/centroids", "json", &BTreeMap::new())
            .map_err(|error| format!("add MCAP channel: {error}"))?;
        ready.send(Ok(())).ok();

        let mut last_flush = Instant::now();
        loop {
            match rx.recv() {
                Ok(RecMsg::Entry(entry)) => {
                    let bytes = match serde_json::to_vec(&entry) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            counters.write_errors.fetch_add(1, Ordering::Relaxed);
                            eprintln!("recording: serialize failed: {error}");
                            continue;
                        }
                    };
                    let header = MessageHeader {
                        channel_id: channel,
                        sequence: entry.sequence,
                        log_time: entry.host_time_ns.max(1),
                        publish_time: entry.host_time_ns.max(1),
                    };
                    if let Err(error) = writer.write_to_known_channel(&header, &bytes) {
                        counters.write_errors.fetch_add(1, Ordering::Relaxed);
                        return Err(format!("write MCAP message: {error}"));
                    }
                    counters.written.fetch_add(1, Ordering::Relaxed);
                    if last_flush.elapsed() >= FLUSH_INTERVAL {
                        writer
                            .flush()
                            .map_err(|error| format!("flush MCAP chunk: {error}"))?;
                        last_flush = Instant::now();
                    }
                }
                Ok(RecMsg::Stop(ack)) => {
                    let result = writer
                        .finish()
                        .map(|_| ())
                        .map_err(|error| format!("finish MCAP: {error}"));
                    let _ = ack.send(result.clone());
                    return result;
                }
                Err(_) => {
                    writer
                        .finish()
                        .map_err(|error| format!("finish disconnected MCAP: {error}"))?;
                    return Ok(());
                }
            }
        }
    })();
    if let Err(error) = result {
        counters.write_errors.fetch_add(1, Ordering::Relaxed);
        let _ = ready.send(Err(error.clone()));
        eprintln!("recording: {error}");
    }
}

/// Start a new MCAP recording. Existing files are never overwritten.
pub fn start(path: &str) -> anyhow::Result<String> {
    let mut active = ACTIVE.lock().unwrap();
    if active.is_some() {
        anyhow::bail!("recording already in progress");
    }
    let path = PathBuf::from(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let (tx, rx) = mpsc::sync_channel(QUEUE_CAPACITY);
    let (ready_tx, ready_rx) = mpsc::channel();
    let counters = Arc::new(Counters::default());
    let writer_path = path.clone();
    let writer_counters = counters.clone();
    std::thread::Builder::new()
        .name("mocap-mcap-writer".into())
        .spawn(move || writer_thread(writer_path, rx, ready_tx, writer_counters))?;
    ready_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| anyhow::anyhow!("MCAP writer did not initialize: {error}"))?
        .map_err(anyhow::Error::msg)?;
    let path = path.to_string_lossy().into_owned();
    *active = Some(ActiveRecorder {
        tx,
        path: path.clone(),
        counters,
    });
    Ok(path)
}

/// Enqueue one accepted frame without blocking the UDP receiver.
pub fn log_centroids(record: CentroidRecord) {
    let active = ACTIVE.lock().unwrap();
    let Some(active) = active.as_ref() else {
        return;
    };
    match active.tx.try_send(RecMsg::Entry(record)) {
        Ok(()) => {
            active.counters.enqueued.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            active.counters.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn enqueue_stop(tx: &SyncSender<RecMsg>, ack: mpsc::Sender<Result<(), String>>, deadline: Instant) -> anyhow::Result<()> {
    let mut stop = RecMsg::Stop(ack);
    loop {
        match tx.try_send(stop) {
            Ok(()) => return Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => anyhow::bail!("MCAP writer stopped unexpectedly"),
            Err(mpsc::TrySendError::Full(msg)) => {
                if Instant::now() >= deadline {
                    anyhow::bail!("timed out enqueueing MCAP stop");
                }
                stop = msg;
                std::thread::sleep(Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())));
            }
        }
    }
}

/// Finish the file and wait for the writer's footer/index to reach disk.
pub fn stop() -> anyhow::Result<RecordingStatus> {
    let active = ACTIVE
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| anyhow::anyhow!("no recording in progress"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let (ack_tx, ack_rx) = mpsc::channel();
    enqueue_stop(&active.tx, ack_tx, deadline)?;
    ack_rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| anyhow::anyhow!("timed out finishing MCAP: {error}"))?
        .map_err(anyhow::Error::msg)?;
    let mut status = counter_snapshot(&active);
    status.active = false;
    Ok(status)
}

pub fn status() -> RecordingStatus {
    ACTIVE
        .lock()
        .unwrap()
        .as_ref()
        .map(counter_snapshot)
        .unwrap_or_default()
}

pub fn is_recording() -> bool {
    ACTIVE.lock().unwrap().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_queue_deadline_covers_full_queue() {
        let (tx, _rx) = mpsc::sync_channel(1);
        tx.try_send(RecMsg::Entry(CentroidRecord {
            host_time_ns: 1, camera_id: 0, source_ip: String::new(), sequence: 0,
            boot_nonce: 0, capture_us: 0, row_period_ns: 0, width: 0, height: 0,
            frame_ready_us: 0, detection_us: 0, preprocess_us: 0, flags: 0,
            clock_rev: 0, clock_uncertainty_us: 0, markers: vec![],
        })).unwrap();
        let (ack, _) = mpsc::channel();
        let error = enqueue_stop(&tx, ack, Instant::now() + Duration::from_millis(30)).unwrap_err();
        assert!(error.to_string().contains("timed out enqueueing MCAP stop"), "{error}");
    }

    #[test]
    fn writes_a_complete_mcap_session() {
        let unique = format!(
            "mocap-recording-{}-{}.mcap",
            std::process::id(),
            CentroidRecord::now_ns()
        );
        let path = std::env::temp_dir().join(unique);
        start(path.to_str().unwrap()).unwrap();
        log_centroids(CentroidRecord {
            host_time_ns: CentroidRecord::now_ns(),
            camera_id: 0,
            source_ip: "127.0.0.1".into(),
            sequence: 1,
            boot_nonce: 2,
            capture_us: 3,
            row_period_ns: 25_750,
            width: 320,
            height: 240,
            frame_ready_us: 4,
            detection_us: 5,
            preprocess_us: 6,
            flags: 1,
            clock_rev: 7,
            clock_uncertainty_us: 8,
            markers: vec![RecordedMarker {
                x: 1.0,
                y: 2.0,
                area: 3,
                peak: 4,
                flags: 0,
            }],
        });
        let status = stop().unwrap();
        assert_eq!(status.written, 1);
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(&mcap::MAGIC));
        assert!(bytes.ends_with(&mcap::MAGIC));
        std::fs::remove_file(path).unwrap();
    }
}
