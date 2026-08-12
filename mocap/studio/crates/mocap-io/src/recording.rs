//! Session recording: logs centroid detections + timing to a JSONL file for
//! post-hoc replay + analysis. (Rerun SDK integration is a future upgrade;
//! this module is dependency-free for fast builds.)

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

struct Recorder {
    writer: BufWriter<File>,
    path: PathBuf,
    frame_count: u64,
    start_unix: u64,
}

#[derive(Serialize)]
pub struct RecordEntry {
    pub t_ms: u64,         // ms since recording start
    pub kind: &'static str, // "centroid" | "frame" | "marker"
    pub camera_id: u8,
    pub sequence: u32,
    pub capture_us: u64,
    pub markers: Vec<(f32, f32, u16, u8)>, // (x, y, area, peak)
}

/// Start recording to a JSONL file. Returns the path.
pub fn start(path: &str) -> anyhow::Result<String> {
    let mut guard = RECORDER.lock().unwrap();
    if guard.is_some() {
        anyhow::bail!("recording already in progress");
    }
    let p = PathBuf::from(path);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new().create(true).truncate(true).write(true).open(&p)?;
    let start = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    *guard = Some(Recorder {
        writer: BufWriter::new(file),
        path: p.clone(),
        frame_count: 0,
        start_unix: start,
    });
    Ok(p.display().to_string())
}

/// Log a centroid packet (called from the IRP1 receiver when recording).
pub fn log_centroids(camera_id: u8, sequence: u32, capture_us: u64, markers: &[(f32, f32, u16, u8)]) {
    let mut guard = RECORDER.lock().unwrap();
    if let Some(rec) = guard.as_mut() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let entry = RecordEntry {
            t_ms: now.saturating_sub(rec.start_unix),
            kind: "centroid",
            camera_id,
            sequence,
            capture_us,
            markers: markers.to_vec(),
        };
        let _ = writeln!(rec.writer, "{}", serde_json::to_string(&entry).unwrap_or_default());
        rec.frame_count += 1;
    }
}

/// Stop recording. Returns (path, frame_count).
pub fn stop() -> anyhow::Result<(String, u64)> {
    let mut guard = RECORDER.lock().unwrap();
    let mut rec = guard.take().ok_or_else(|| anyhow::anyhow!("no recording in progress"))?;
    let _ = rec.writer.flush();
    Ok((rec.path.display().to_string(), rec.frame_count))
}

/// Whether recording is active.
pub fn is_recording() -> bool {
    RECORDER.lock().unwrap().is_some()
}
