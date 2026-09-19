# Wiring frame_recorder.rs into the Studio server

`server/src/frame_recorder.rs` is complete and tested but **not yet wired**, to
avoid conflicting with in-flight edits to `main.rs` / `udp_camera.rs`. Four
small changes land it.

## Why bother, when the Python sidecar already works

Measured on a 480p/30 fleet, comparing each node's own `tx_sent` counter
against what a poller observed:

| poll interval | produced | captured | fidelity |
|---|---|---|---|
| 4 ms | 1624 | 1282 | **78.9%** |
| 8 ms | 1650 | 1264 | **76.6%** |
| 20 ms | 1638 | 1210 | **73.9%** |

**Polling faster does not help.** `snapshot_all()` returns each node's NEWEST
frame, so anything produced and replaced between two polls is unrecoverable -
about one frame in four. That is a structural ceiling, not a CPU problem.

`publish_frame()` sees 100% of frames by construction. The Python sidecar stays
useful for ad-hoc captures and for pages the server does not route frames
through; this closes the fidelity gap for camera footage.

## 1. Dependency

```toml
# server/Cargo.toml
rerun = { version = "0.24", default-features = false, features = ["sdk"] }
```

**Use 0.24, not 0.38.** The 0.38 line requires rustc 1.96 (via
`re_analytics` / `re_arrow_util`) and this toolchain is 1.93 - it fails to
resolve before it ever compiles. 0.24.1 builds clean and shares the API used in
the module. The Python side writes 0.38 recordings; both open in the same viewer.

## 2. Module + state

```rust
mod frame_recorder;
use frame_recorder::{FrameRecorder, RecordedFrame, SharedRecorder};

// in AppState
recorder: SharedRecorder,           // Arc::new(FrameRecorder::new())
```

`UdpCameraHub` needs the same handle so `publish_frame` can reach it.

## 3. The tap - one call at the funnel

In `udp_camera.rs publish_frame()`, after the frame is accepted as current
(past the generation and sequence checks, beside the `latest` insert):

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

The `is_active()` guard is a relaxed atomic load, so an idle recorder costs
essentially nothing on the hot path. `record()` does a bounded `try_send` and
returns - no encoding, no disk, no lock held across I/O.

## 4. Routes for the toggle

```rust
.route("/api/recording/start", post(recording_start))   // {"source": "..."}
.route("/api/recording/stop",  post(recording_stop))
.route("/api/recording/status", get(recording_status))
```

Handlers call `state.recorder.start(&dir, &source)` / `.stop()`, and report
`recorded()` / `dropped()` / `current_path()`. Store recordings in
`mocap/studio/recordings/rerun/` - beside the MCAP ones, matching the sidecar.

**Surface `dropped` in the UI.** A recorder that silently loses frames is worse
than one that refuses to start.

## Non-negotiable properties (tests enforce these)

- `QUEUE_DEPTH` is bounded. A recorder that grows without limit fails during a
  long capture with the disk busy, and takes the server with it.
- Overflow **drops and counts**, never blocks. If `record()` can ever block,
  the publish path blocks with it and live preview stalls.
- One recording at a time - two would interleave into one file.
- Idle recorder counts nothing and does nothing.

5 tests pass. Negative-controlled: making the queue unbounded, or treating a
full queue as success, each fail a test.

## What this does NOT cover

Only camera frames flow through `publish_frame`. Intrinsic, extrinsic and
tracking pages need their own tap at whatever funnel they own, or they can keep
using the Python sidecar. The recorder itself is source-agnostic - `start()`
takes the source name.
