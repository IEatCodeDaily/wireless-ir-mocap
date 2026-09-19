# Wiring frame_recorder.rs into the Studio server

`server/src/frame_recorder.rs` is complete and tested but **not wired** — agent
0521d18e owns that integration (agreed via paseo). This document is the handoff.

## Why bother, when the Python sidecar already works

Measured on a 480p/30 fleet, comparing each node's own `tx_sent` counter
against what a poller observed:

| poll interval | produced | captured | fidelity |
|---|---|---|---|
| 4 ms | 1624 | 1282 | **78.9%** |
| 8 ms | 1650 | 1264 | **76.6%** |
| 20 ms | 1638 | 1210 | **73.9%** |

**Polling faster does not help.** `snapshot_all()` returns each node's NEWEST
frame, so anything produced and replaced between two polls is unrecoverable —
about one frame in four. Structural, not load.

`publish_frame()` and the IRP1 receive loop see 100% by construction.

## 1. Dependency and toolchain

```toml
# server/Cargo.toml
rerun = { version = "0.38", default-features = false, features = ["sdk"] }
```

Requires **rustc >= 1.96**. The toolchain was upgraded 1.93.0 → **1.98.1**
(`rustup update stable`) and `studio-server` builds clean on it. No
`rust-toolchain.toml` exists, so nothing pins it back.

Two 0.38 API quirks already handled in the module: `ApplicationId` converts
only `From<&'static str>` (a runtime `String` will not compile), and the
builder borrows it so a temporary is rejected.

## 2. Module + state

```rust
mod frame_recorder;
use frame_recorder::{FrameRecorder, RecordedCentroids, RecordedFrame, SharedRecorder};

// in AppState
recorder: SharedRecorder,           // Arc::new(FrameRecorder::new())
```

**Also add the field to the test `AppState` constructor** used by the extracted
`studio_router()` — flagged by 0521d18e.

## 3. Two taps

**Camera frames** — `udp_camera.rs publish_frame()`, after the frame is
accepted as current (past the generation and sequence checks, beside the
`latest` insert):

```rust
if recorder.is_active() {
    recorder.record(RecordedFrame {
        node_id: frame.node_id,
        tick_us: frame.tick_us,
        capture_us: frame.capture_us,
        width: frame.width as u32,
        height: frame.height as u32,
        jpeg: frame.data.clone(),
    });
}
```

**Tracking centroids** — `main.rs`, the IRP1 UDP loop (~line 4272), next to the
existing `mocap_io::recording::is_recording()` block:

```rust
if state.recorder.is_active() {
    state.recorder.record_centroids(RecordedCentroids {
        node_id: pkt.camera_id,
        capture_us: pkt.capture_us,
        width: frame_width,
        height: frame_height,
        points: pkt.markers.iter().map(|m| (m.x, m.y)).collect(),
    });
}
```

The `is_active()` guard is a relaxed atomic load, so an idle recorder costs
essentially nothing. Both taps clone, enqueue, and return — no encoding, no
disk, no lock held across I/O.

## 4. Routes for the toggle

```rust
.route("/api/recording/start", post(recording_start))   // {"source": "..."}
.route("/api/recording/stop",  post(recording_stop))
.route("/api/recording/status", get(recording_status))
```

Handlers call `state.recorder.start(&dir, &source)` / `.stop()` and report
`recorded()` / `dropped()` / `current_path()`. Store in
`mocap/studio/recordings/rerun/`, beside the MCAP recordings.

**New POST routes require the `x-mocap-studio: 1` header** (0521d18e's guard) —
recording clients must send it.

**Surface `dropped` in the UI.** A recorder that silently loses frames is worse
than one that refuses to start.

## Properties the tests enforce — do not weaken these

- **Bounded queue.** Unbounded buffering fails during a long capture with a
  busy disk and takes the server with it.
- **Overflow drops and counts, never blocks.** This matters most on the
  tracking path: the IRP1 loop is more latency-sensitive than the camera path,
  and a stall there delays every subsequent datagram. There is a dedicated test
  — 1000 submissions against a full queue must all shed in under 50 ms.
- **One recording at a time.** Two would interleave into one file.
- **Idle costs nothing and counts nothing.**

7 tests pass. Negative-controlled: an unbounded queue, treating a full queue as
success, and swapping `try_send` for a blocking `send` (which hangs the test
until killed — exactly the stall it prevents) each fail.

## Sources

`preview`, `intrinsic`, `extrinsic`, `tracking`. Frames and centroids share the
capture-time timeline, so the viewer can overlay detections on the image that
produced them.

Intrinsic and extrinsic pages do not route through either tap — they can keep
using the Python sidecar (`mocap/scripts/rerun_sidecar.py`, port 9091) or gain
their own tap at whatever funnel they own.
