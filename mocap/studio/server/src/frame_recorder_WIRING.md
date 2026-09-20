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

## 3. Four taps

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

**Triangulated poses** — same loop, where `pose3d` is published (~line 4399).
This is the pipeline's output; recording it beside its inputs is what makes a
bad pose traceable:

```rust
if let Some(tm) = pose3d {
    if state.recorder.is_active() {
        state.recorder.record_pose(RecordedPose {
            marker_id: tm.id,
            position: tm.position,
            hits: tm.hits,
            capture_us: pkt.capture_us,
            quorum_yield: est_quorum_yield,      // already computed above
            late_observations: est_late,
        });
    }
    // ...existing publish
}
```

**Calibration solves** — in the intrinsic and extrinsic handlers, after a solve
succeeds:

```rust
state.recorder.record_calibration(RecordedCalibration {
    kind: "extrinsic",              // or "intrinsic"
    node_id: Some(id),
    reproj_px: Some(reproj),
    values: flattened_pose_or_matrix,
});
```

A calibration solve is not on a hot path, so no guard is needed beyond the
`is_active()` check inside `record_calibration`.

**Triangulation geometry** — this one is NOT in `main.rs`. It belongs in
`mocap-io/src/tracking.rs` `flush()` (~line 428), which is the only place the
rays, the gate decision and the Kalman reset all exist together. `flush()` is
in the `mocap-io` crate, so pass a callback rather than making the crate depend
on the server:

```rust
// in flush(), after rays are collected and the gate is applied
if let Some(sink) = &self.debug_sink {
    let reason = if rays.len() < self.min_cameras { "quorum" }
        else if point.is_none() { "no_intersection" }
        else if residual > self.gate_mm { "gate" }
        else { "" };
    sink(RayDebug {
        rays: rays.iter().zip(&camera_ids).map(|(r, id)| (*id, r.origin, r.dir)).collect(),
        point, max_residual_mm: residual, gate_mm: self.gate_mm,
        min_cameras: self.min_cameras, rejected: reason,
    });
}
```

The server's handler then forwards it to `record_rays()` / `record_track()`.

**Note:** `flush()` currently drops `camera_id` when building `rays` (line
~439 pushes only `backproject(...)`). Recording which camera produced which ray
needs that id kept alongside — a one-line change to collect `(*id, ray)`.

## 3b. Node state sampler (periodic, not a tap)

Sensor settings and clock health come from the node console, not from a hot
path, so they belong in a slow background task rather than a tap. One sample
every few seconds is plenty — these change rarely and the value is in seeing
WHEN they changed relative to the footage.

```rust
// spawn once at startup; skips work entirely while not recording
loop {
    if state.recorder.is_active() {
        for node in state.registry.lock().snapshot() {
            // `cam tune` -> exposure/gain/quality; `status` -> clock model;
            // GET :8082/health -> largest_dma/free_internal
            state.recorder.record_node_state(RecordedNodeState { .. });
        }
    }
    sleep(Duration::from_secs(5)).await;
}
```

**Why this matters more than it looks.** Both hardware faults found this week
were visible in these series before the node reported anything wrong:
`largest_dma` falling toward zero preceded "no sensor detected", and a node
emitting 3.4x its peers' bytes per frame on identical settings was the JPEG
encoder failing. Without node state in the recording, neither is diagnosable
after the fact.

The `is_active()` guard is a relaxed atomic load, so an idle recorder costs
essentially nothing. Every tap clones, enqueues, and returns — no encoding, no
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
