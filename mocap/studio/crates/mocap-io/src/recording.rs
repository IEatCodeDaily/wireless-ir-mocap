//! Session recording: logs centroid detections to a JSONL file via a BACKGROUND
//! writer thread (decoupled from the real-time UDP listener via an unbounded
//! mpsc channel). The sender NEVER blocks — if the writer falls behind, the
//! channel buffers in memory (centroid entries are tiny, so this is safe for
//! normal mocap data rates).

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

enum RecMsg {
    Entry(String), // pre-serialized JSON line
    Stop,
}

static SENDER: Mutex<Option<Sender<RecMsg>>> = Mutex::new(None);

// Track frame count for stop() return (atomic-ish via the mutex).
static FRAME_COUNT: Mutex<u64> = Mutex::new(0);
static REC_PATH: Mutex<Option<String>> = Mutex::new(None);

#[derive(Serialize)]
struct RecordEntry {
    t_ms: u64,
    kind: &'static str,
    camera_id: u8,
    sequence: u32,
    capture_us: u64,
    markers: Vec<(f32, f32, u16, u8)>,
}

/// Start recording to a JSONL file. Spawns a background writer thread that
/// drains an unbounded channel — the caller's `log_centroids` never blocks.
pub fn start(path: &str) -> anyhow::Result<String> {
    {
        let mut guard = SENDER.lock().unwrap();
        if guard.is_some() {
            anyhow::bail!("recording already in progress");
        }
        let p = PathBuf::from(path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let (tx, rx): (Sender<RecMsg>, Receiver<RecMsg>) = mpsc::channel();
        let writer_path = p.clone();

        // Background writer thread: drains the channel + writes JSONL.
        std::thread::spawn(move || {
            let file = match OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&writer_path)
            {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("recording: failed to open {}: {e}", writer_path.display());
                    return;
                }
            };
            let mut writer = BufWriter::new(file);
            loop {
                match rx.recv() {
                    Ok(RecMsg::Entry(line)) => {
                        let _ = writeln!(writer, "{line}");
                    }
                    Ok(RecMsg::Stop) | Err(_) => {
                        let _ = writer.flush();
                        break;
                    }
                }
            }
        });

        *guard = Some(tx);
    }
    *REC_PATH.lock().unwrap() = Some(path.to_string());
    *FRAME_COUNT.lock().unwrap() = 0;
    Ok(path.to_string())
}

/// Log a centroid packet — NON-BLOCKING (sends on an unbounded channel).
/// Called from the IRP1 UDP listener thread; never blocks on disk I/O.
pub fn log_centroids(camera_id: u8, sequence: u32, capture_us: u64, markers: &[(f32, f32, u16, u8)]) {
    let guard = SENDER.lock().unwrap();
    if let Some(tx) = guard.as_ref() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let start = *FRAME_COUNT.lock().unwrap();
        let entry = RecordEntry {
            t_ms: now,
            kind: "centroid",
            camera_id,
            sequence,
            capture_us,
            markers: markers.to_vec(),
        };
        let _ = start; // suppress unused
        if let Ok(line) = serde_json::to_string(&entry) {
            // mpsc unbounded channel: send() never blocks.
            let _ = tx.send(RecMsg::Entry(line));
            *FRAME_COUNT.lock().unwrap() += 1;
        }
    }
}

/// Stop recording. Flushes + closes the writer. Returns (path, frame_count).
pub fn stop() -> anyhow::Result<(String, u64)> {
    let path;
    let count;
    {
        let mut guard = SENDER.lock().unwrap();
        let tx = guard.take().ok_or_else(|| anyhow::anyhow!("no recording in progress"))?;
        let _ = tx.send(RecMsg::Stop); // signal the writer to flush + close
        path = REC_PATH.lock().unwrap().clone().unwrap_or_default();
        count = *FRAME_COUNT.lock().unwrap();
    }
    *REC_PATH.lock().unwrap() = None;
    *FRAME_COUNT.lock().unwrap() = 0;
    Ok((path, count))
}

/// Whether recording is active.
pub fn is_recording() -> bool {
    SENDER.lock().unwrap().is_some()
}
