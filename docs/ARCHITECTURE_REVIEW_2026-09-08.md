# Architecture review: wireless IR motion capture, 8 September 2026

Implementation follow-up: [pipeline optimization log](PIPELINE_OPTIMIZATION_2026-09-08.md) records fixes to bounded arrival-time grouping, ray validity, Kalman prediction and calibration loading. The review below describes the earlier baseline; common capture-clock and anonymous-marker contracts remain open.

## Decision

The highest-value next work is a trustworthy observation contract and capture-time
reconstruction, followed by camera lifecycle reliability and resolution-specific
sensor profiles. A blanket firmware rewrite or faster pixel loop would leave the
largest accuracy defects intact. Keep the existing on-node Y8 detector, compact
UDP telemetry, bounded recording queue, runtime node identity and OTA foundation.

This is a review of the working tree, including the deployed a12710b93010e136
firmware and the resolution-benchmark Studio changes. It is not a certification
of the entire repository. No physical marker target, calibrated motion rig or
working external analyzer was available for this review. The simultaneous
resolution matrix is documented separately in RESOLUTION_BENCHMARK_2026-09-08.md.

## Start from the measurement we need

A useful observation is: which camera saw which light, where in the image, at
what physical time, under which camera/calibration configuration, with what
uncertainty? A useful 3D output additionally needs correspondence across cameras,
well-conditioned geometry, a bounded observation age and a declared output time.
Throughput alone is insufficient: 50 inconsistent observations per second can
be less useful than 30 correctly timed observations.

For illustration, at 5 m/s, a 1 ms observation-time mismatch corresponds to
5 mm of motion before triangulation effects. The approximate stereo depth
sensitivity is sigma_Z ~= Z^2 * sigma_disparity / (f_pixels * baseline).
At Z=2 m, baseline=1 m, f=500 pixels and disparity uncertainty=1 pixel, this
is about 8 mm. These are arithmetic examples, not measured rig accuracy. Higher
resolution helps only if optical signal, calibration and timing preserve that
additional information. Longer exposure can erase the benefit through blur.

Define separate acceptance budgets for:

- exposure-time error and inter-camera mismatch, including rolling readout;
- 2D centroid bias/noise versus marker size, brightness and image location;
- 3D accuracy, observability and association failure rate;
- capture-to-result latency, its tail and frame age;
- useful frame delivery, camera dropout and recovery time;
- long-run memory/resource stability and replay reproducibility.

## Findings, in implementation order

### 1. Establish a common capture-time contract (high)

`server/src/main.rs` constructs `host_s` from SystemTime and passes it to
`Estimator::ingest`. IRP1 capture_us is recorded but not used for grouping.
Network queuing therefore influences which rays are combined. Replacing host_s
with raw capture_us would also be wrong: capture_us is local to a node boot.

There is a second domain mismatch in `main/live_track.c::wait_next_slot`:
it feeds esp_timer time into the FTM affine model, whose samples are Wi-Fi FTM
clock timestamps. The strobe path has separate MAC/esp_timer sampling and epoch
extension; the live scheduler does not reuse it. Paced live also waits for a
valid model on every node, while node 2 is the reference and has no fitted model.
The live telemetry sets `reference_clock=false`, so that reference's packets do
not carry the same valid-clock semantics as the other nodes.

Create one clock service used by strobe, live, preview and telemetry. Expose
typed local timer, MAC and reference times; conversion snapshots with boot and
reference generation, model revision, sample age and validity; and an explicit
identity mapping for the responder. Use centered affine arithmetic and retain
the mapping that applies to each frame. A fitted residual is not a complete
bound on clock error; represent mapping uncertainty and measurement limitations
separately. Expire stale models and invalidate sessions when the reference reboots.

The camera driver assigns framebuffer timestamps in cam_hal.c::cam_start_frame
using esp_timer_get_time. `camera_grab_gray_impl` emits its GPIO pulse later, at
dequeue. Neither is independently established as optical exposure midpoint.
Keep distinct event names for scheduled trigger, observed frame start, frame
ready, dequeue, detector finish and host arrival. For rolling readout, a row-time
model may be needed; do not assign exposure guarantees from a software pulse.

Acceptance: replay the same observations with delayed/reordered transport and
obtain identical capture-time groups; exercise timer/reference reboot and epoch
wrap; then independently measure the deployed capture event under full load.

### 2. Replace the estimator's implicit window with bounded event-time grouping (high)

Current `crates/mocap-io/src/tracking.rs` appends fresh observations, then asks
whether *all* pending observations are older than 500 ms. A fresh append makes
that timeout condition false. Without all configured cameras, pending storage
can continue growing and the two-camera fallback never flushes. When coverage
does happen, the effective age gate is 20 ms + 500 ms, not the nominal 20 ms.

Use bounded per-camera frame queues. Group by common capture time or validated
trigger ID, with a maximum skew derived from the error budget. Close groups on
a deadline independent of new packet arrivals. Distinguish camera absence from
a valid empty detection. Permit a declared minimum of two well-conditioned
views; publish degraded status and covariance when views disappear. Bound both
count and age, and discard old boot/session generations explicitly.

The read-only public-API probe in
`crates/mocap-io/examples/audit_tracking_contract.rs` reproduced:

| Probe | Current output | Required behavior |
| --- | --- | --- |
| Two views 1 ms apart, static target | Correct point near (0,0,1000) mm | Control |
| Same views 500 ms apart | A point is still emitted | Reject as an out-of-window pair |
| Three-camera rig, only two send for 4 s / 400 packets | Zero outputs | Bounded-time degraded two-view output where geometry is adequate |
| Diverging rays intersecting behind both cameras | Point near (0,0,-1000) mm accepted | Reject negative camera depth |

Evidence: `test-output/architecture-audit-20260908.json`. Run from mocap/studio:
`cargo run -p mocap-io --example audit_tracking_contract --quiet`.
These probes expose defects; they deliberately do not encode the defects as
passing acceptance tests.

### 3. Validate reconstruction and association, not just ray intersection (high)

The receiver takes only `.take(1)` from each marker list. List order is not a
cross-camera identity, and can change under occlusion or brightness changes.
`intersect_rays` only checks matrix invertibility; the later residual test does
not enforce positive depth, sufficient triangulation angle or uncertainty.
The Kalman filter uses a fixed process covariance per predict call, making its
behavior cadence-dependent as resolution changes. Missing-frame predictions
also need careful time bookkeeping rather than repeatedly integrating from an
old last_seen time.

First qualify single-marker reconstruction with positive-depth, reprojection,
conditioning and uncertainty gates. Then add epipolar/reprojection candidates,
multi-view consistency and temporal association before implementing rigid-body
pose. Keep measurement time separate from any prediction-to-display time.
Make process noise depend on dt and emit observation age/covariance/status.
Acceptance includes crossing markers, reordered marker lists, occlusion,
degenerate baselines, behind-camera intersections and multiple sample rates.

### 4. Bind geometry and calibration to the observation (high)

IRP1 v1 has no dimensions, sensor profile, orientation or calibration ID.
Before this benchmark Studio labeled every tracking packet 320x240. The
benchmark changes add an explicit requested resolution and use that session's
geometry in WS/MCAP, but this remains commanded metadata, not sensor readback.
Out-of-band commands and delayed old-session packets still cannot be identified
fully from IRP1 v1.

`server/src/extrinsic.rs::load_saved_intrinsics_for_tracking` scans directory
entries and overwrites calibration by node ID without selecting resolution.
Its comment assumes alphabetical order, but read_dir is not sorted. Host
reconstruction also does not gate on the marker's intrinsic-corrected flag.
Changing image size can therefore select the wrong K or apply pinhole math to
distorted pixels. The embedded intrinsic checks are stronger and should be
preserved rather than bypassed.

Version the observation protocol to carry or reference an immutable capture
profile: dimensions, crop/binning/scaling, sensor identity, orientation,
calibration hash and correction space. Select host calibration by that complete
key, fail closed for incompatible geometry, and persist the profile in MCAP.
Do not automatically scale K between modes with different sensor readout/FOV.

### 5. Separate captured-frame loss from transport loss (high for evidence)

The firmware increments s_seq only in `centroid_packet_send`. Detector-overflow
frames skip that call. Contrary to the comment in live_track.c, those discarded
frames do **not** produce packet-sequence gaps. The continuous latest queue can
also replace sensor frames before acquisition. Zero UDP gaps consequently does
not establish zero capture or detector loss.

Assign a frame ID at the earliest reliable capture event and carry it through
all stages. Maintain separate counters for physical/driver frame events,
rejected/incomplete frames, queue replacements, acquired frames, detector
overflow, filtered observations, attempted sends, rejected sends and host loss.
Send low-rate health/status even when processing yields no valid observations.
Add latency distributions rather than only last/max and saturating 16-bit fields.

### 6. Make lifecycle transitions self-verifying (high)

The existing mode lock, generation checks, bounded socket operations, guarded
deadlines and reboot-to-OFF behavior are useful. They are not proof that camera
reinitialization is reliable. The fresh QVGA matrix trial observed node 2's
uptime fall and reset_reason=4 (ESP_RST_PANIC), while retained recovery_count
did not increase. Studio still reported all four started, and node 2 later
reported acquired frames but contributed no centroid packets. A reset between
collector configuration and start is a plausible explanation for the missing
transport, not a proven panic cause. No UART crash trace was available.

Use a single camera owner with explicit OFF/configuring/ready/running/stopping/
fault states and immutable frame leases. Keep transport queues bounded and
separate from ownership. A host start transaction should verify boot identity,
effective configuration and first valid frame, not merely a command response.
If the boot changes, reconcile the entire configuration, including collector,
before considering the session running. Avoid blind repeated starts on a
potentially wedged camera. Preserve fault evidence and stage progress over OTA/
network where feasible; expose component health distinct from socket reachability.

Keep the independent supervisor, but distinguish resource exhaustion from a
wedged task. Its loopback banner probe consumes sockets and does not exercise
the complete command parser. Explicit component heartbeats/progress and an
end-to-end status transaction provide better fault localization. Retain reboot
as the final escape path and qualify repeated lifecycle transitions plus soak.

### 7. Optimize the measured bottleneck by resolution (medium after correctness)

QVGA has a custom high-rate native-Y8 profile; larger tracking modes currently
fall through to stock sensor timing. Do not call the measured matrix a sensor
hardware ceiling. In the first VGA run, source intervals were about 205 ms while
detection cost was only about 7–9 ms: optimizing the detector cannot recover
the roughly 196 ms spent waiting for acquisition.

Use explicit sensor profiles per resolution with register readback, exposure
in time units, validated frame length and image-integrity checks. Preserve
exposure/marker SNR when comparing modes. Consider bounded ROI detection with
periodic full-frame reacquisition, but remember that scanning fewer pixels does
not itself shorten full-sensor readout. ROI sensor readout changes geometry and
needs its own calibration profile. Direct PSRAM DMA remains rejected until its
previous alternating-frame anomaly is understood and integrity-qualified.

Keep detection on the node: at 53 FPS, four nodes sending 31-marker 282-byte
packets produce roughly 60 kB/s of payload in total. A single VGA Y8 image is
307,200 bytes. Streaming raw images for host detection would impose a different
network architecture and much higher load. Preview should be an optional,
rate-limited diagnostic consumer, with tracking's latency budget protected.

### 8. Decouple ingestion, calibration, reconstruction and presentation (medium)

The UDP receiver performs recording enqueue, JSON construction, estimator
locking/loading and publication in one path. Recording already has a bounded
writer queue; retain it. When calibration is absent, load_estimator is attempted
again per accepted packet, causing repeated filesystem work in the receive path.

Parse and validate once, timestamp arrival monotonically for latency, then fan
out immutable observations to bounded queues. Cache calibration load success or
failure and invalidate on configuration changes. Use the same deterministic
processing core for live and replay; coalesce UI updates independently of raw
recording. Define queue-overflow semantics for every consumer rather than
allowing a slow UI or reconstruction stage to delay packet acceptance.

## Rust and implementation strategy

Rust can strengthen ownership and parser safety, particularly for pure protocol,
clock-domain, grouping and estimation components. It cannot fix wrong timestamp
semantics, sensor timing, calibration selection or an ESP-IDF camera-driver
fault by itself. A full embedded rewrite would still cross into vendor drivers
and would discard useful qualified behavior while introducing migration work.

Prefer incremental boundaries: first specify wire/profile/time contracts and
golden vectors; implement/test the pure host processing core in the existing
Rust layer; isolate C camera/driver ownership behind a small API; assess an
embedded Rust component only where it removes a demonstrated class of bugs.
Keep one canonical firmware artifact and cross-language protocol fixtures.

## Suggested delivery sequence and acceptance gates

1. Observation/profile protocol and one clock service; replay invariance and
   boot/reference-generation tests pass.
2. Bounded capture-time grouper, geometry/calibration gates and validated
   single-marker triangulation; all four audit probes get explicit acceptance
   tests and physical calibration validates the coordinate convention.
3. Self-verifying mode transitions, first-frame readiness and crash evidence;
   repeated tracking/preview transitions and long-run load complete without
   unexplained resets or hidden loss.
4. Resolution-specific sensor profiles and detector profiling with synthetic
   sparse/dense/noisy images plus a real marker target. Select by accuracy,
   latency and availability together, not the highest reported FPS.
5. Multi-marker correspondence and rigid-body pose, if these remain thesis
   requirements, with explicit failure/occlusion datasets and replay fixtures.

These recommendations are architectural proposals; this review does not claim
they have been implemented. The resolution API/metadata and evidence tooling
changes are the implementation work in this task.
