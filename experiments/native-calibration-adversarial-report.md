# Native calibration architecture adversarial audit

**Repository:** `/mnt/e/Projects/wireless-ir-mocap`  
**Audited revision:** `df103e9` on `autoresearch/fps-sep15`, including current uncommitted calibration/recording changes  
**Method:** direct code and dependency audit. No repository source files were edited.

## Verdict

The requested architecture is **not implemented**.

Useful groundwork exists: intrinsic capture requests synchronized UDP/FREX frames, synchronized frames carry trigger/capture timing, and the server has a native Rust Rerun writer. But both live solvers still spawn Python/OpenCV; intrinsic input storage is temporary; Rerun is optional and omits QVGA Y8; extrinsic input loses synchronization and camera-profile identity; and no `.rrd` reader can reconstruct and solve a calibration later.

The minimum durable architecture is one versioned Rust calibration dataset shared by live capture, native solve, Rerun persistence, and replay. Reuse the existing capture path, SCF1/TCP timing fields, `FrameRecorder`, and persisted calibration JSON. Do not add a daemon or second container format.

## Current end-to-end flow

### Intrinsic

- Frontend supplies board geometry, resolution, orientation and sensor settings (`mocap/studio/frontend/src/app/intrinsic/page.tsx:56-75,167-185`).
- Server forces UDP and `synchronized: true` (`mocap/studio/server/src/main.rs:2289-2337`).
- Capture rejects `tick_us == 0` (`main.rs:2442-2526`) and writes JPEG/Y8 to `%TEMP%/ftmcs-intrinsic` (`mocap/studio/server/src/calibration.rs:145-280`).
- Manifest contains image paths plus board geometry (`calibration.rs:282-315`).
- Solve invokes `calibrate_intrinsics.py` via Python (`main.rs:2569-2585`; `calibration.rs:371-474,518-526`).
- Save pushes to node and writes host JSON keyed by node/sensor/resolution (`calibration.rs:476-515`).

### Extrinsic

- Frontend broadcasts `mode frame 100`, sleeps 500 ms, and independently pulls one frame per node (`mocap/studio/frontend/src/app/extrinsic/page.tsx:103-169`).
- Browser sends only board geometry and `{camera_id,jpeg_base64}` (`page.tsx:225-243`; `mocap/studio/server/src/extrinsic.rs:26-39`).
- Server overwrites fixed `extrinsic-frames/camN.jpg`, writes a manifest and runs `solve_extrinsics.py` (`extrinsic.rs:181-273`).
- Result becomes `last-solution.json`; estimator cache is invalidated (`extrinsic.rs:275-280`; `main.rs:4322-4361`).

### FREX and recording

- Firmware computes a hotspot-TSF cadence, triggers FREX, maps the driver timestamp into that shared domain, rejects stale frames, and emits `tick_us`/`capture_us` (`firmware/ftm_clocksync/main/sync_capture.c:393-665`).
- SCF1 carries node, sequence, tick, capture time, dimensions and format (`camera_udp.c:396-409`). TCP synchronized Y8 has tick/capture but no sequence (`camera_server.c:119-130,353-380`).
- `FrameRecorder` logs JPEG frames, timing, node state and flattened calibration results (`mocap/studio/server/src/frame_recorder.rs:41-54,127-177,283-650`). QVGA Y8 is explicitly not logged (`main.rs:2539-2553`).

## Critical failure modes

### C1 — Python remains a hard runtime dependency

Intrinsic probes Python by importing `cv2,numpy` and executes `calibrate_intrinsics.py` (`calibration.rs:371-474`). Extrinsic executes `solve_extrinsics.py` (`extrinsic.rs:210-273`). README confirms this (`README.md:24`). `cargo tree -p studio-server` includes `chess-corners`, `calib-targets-chessboard`, and `vision-calibration`, but source search found zero call sites.

**Failure:** a Rust-only package cannot solve either calibration. Compiling unused native crates can falsely suggest migration is complete.

**Negative control:** remove interpreters, `MOCAP_PYTHON`, and both scripts; invoke both real HTTP solve endpoints with fixtures. They must succeed.

### C2 — Intrinsic inputs are ephemeral

`CalibrationSession::drop` deletes its directory (`calibration.rs:132-135`); replacement sessions evict old ones (`calibration.rs:145-156`). Manifest paths are local absolute paths (`calibration.rs:300-307`).

**Failure:** restart, cancellation, replacement or crash destroys later-solve inputs.

**Negative control:** close recording, restart server, delete temp files, and solve from `.rrd` alone.

### C3 — Rerun is optional, lossy, and not coupled to solve success

Both pages expose a separate `RecordToggle` (`intrinsic/page.tsx:233`; `extrinsic/page.tsx:278`). Recorder calls silently no-op when inactive. Its one bounded queue drops any sample when full (`frame_recorder.rs:699-721,843-899`). `stop()` does not join the writer or surface flush/log failures (`frame_recorder.rs:650-658`); individual `stream.log` errors are ignored.

**Failure:** calibration can succeed with no recording, missing source frames, or missing result. Global `recorded` counts enqueued heterogeneous samples, not durable required artifacts.

**Required behavior:** calibration owns recording lifecycle; close acknowledges join/flush and stores expected/actual frame IDs plus incomplete/drop state. Overflow/disk failure must make replayability fail closed.

### C4 — QVGA source pixels are absent from Rerun

QVGA deliberately uses Y8 (`main.rs:2310-2315`), but Rerun submission is JPEG-only (`main.rs:2539-2553`). `RecordedFrame` only has `jpeg` and always logs `EncodedImage` (`frame_recorder.rs:41-54,343-345`).

**Failure:** tracking-resolution intrinsics cannot be solved later from Rerun.

**Minimum correction:** use the same recorder with explicit `jpeg|y8` format and width/height. Negative control compares exact Y8 hashes after `.rrd` readback.

### C5 — Extrinsic synchronization identity is discarded

Extrinsic frames have no tick, capture time, sequence or epoch (`extrinsic.rs:26-39`). Browser-side capture uses concurrent commands, an arbitrary sleep and independent pulls (`extrinsic/page.tsx:117-160`).

**Failure:** different slots can be combined and called synchronized. A moving board can yield mutually inconsistent poses while every independent PnP still has low reprojection error.

**Contract:** each frame needs node ID, source sequence, nonzero common tick, capture time, epoch/generation, dimensions and format. Server must group exactly one slot and reject mixed/missing/duplicate slots and excessive spread.

**Negative controls:** shift one tick by one cadence; reuse a previous-epoch frame; substitute duplicate bytes under another node ID. Reject before detection.

### C6 — Frame-to-intrinsic binding is absent

Extrinsic input has no resolution/orientation/profile (`extrinsic.rs:26-39`). `solve()` loads intrinsics without resolution filtering (`extrinsic.rs:181-184`). Persisted intrinsic identity includes sensor PID, resolution, profile, mirror/flip and CRC (`calibration.rs:491-505`), but the extrinsic manifest retains only `solution` (`extrinsic.rs:145-153,196-203`).

**Failure:** multiple resolutions are ambiguous; a lone wrong-resolution/crop/mirror model can be accepted.

**Contract/tests:** bind each frame to an intrinsic content hash; verify dimensions, sensor PID, profile, orientation and distortion model. Swap QVGA/VGA, mirror, sensor PID and K as negative controls.

### C7 — Extrinsic storage races and has split result locations

Every solve overwrites one `server/extrinsic-frames` directory (`extrinsic.rs:185-208`) with no unique ID or mutex, while HTTP uses `spawn_blocking` (`main.rs:4322-4335`). `extrinsic::solve` and the handler write “last solution” under different parent directories (`extrinsic.rs:185,275-279`; `main.rs:4340-4355`).

**Failure:** concurrent solves can exchange files; stale/partial files survive; two competing result locations exist.

**Negative control:** concurrent delayed solves with disjoint fixtures must retain their own input/result hashes; promotion must be atomic.

### C8 — Native solver output contracts are underspecified

Intrinsic expects K, variable distortion, quality metrics, accepted/rejected indices and FOV (`calibration.rs:85-113`). Python currently enforces finite/plausible focal, principal point, RMS, coefficient and distortion-domain gates (`server/tools/calibrate_intrinsics.py:169-186`). Extrinsic accepts arbitrary matrix/vector lengths with no finiteness/shape validation (`extrinsic.rs:73-91,272-280`). Dependency tree also contains two `calib-targets-chessboard` versions.

**Failure:** a native port can compile while changing distortion order, corner order, transform convention or quality gates; malformed matrices/NaN can persist.

**Define explicitly:** image origin, checkerboard ordering, K units/layout, named distortion model/order, `camera = R * world + t`, handedness/units, input frame IDs, residual definitions, deterministic solver/library version/settings.

### C9 — Planar ambiguity is not part of the data model

Python selects among hypotheses and may reject ambiguity (`solve_extrinsics.py:180-230`). Rust results retain only selected R/t/error (`extrinsic.rs:73-91`), with no hypotheses, score, asymmetric marker identity or override.

**Failure:** symmetric boards/sideways cameras can yield plausible flipped poses that cannot be audited or replayed.

**Negative controls:** mirrored, 180-degree and sideways fixtures; require explicit asymmetric orientation or fail closed. Removing the ambiguity discriminator must make tests red.

### C10 — Persistence verification lacks provenance

`mark_saved` sets pushed/read-back booleans (`calibration.rs:353-367`). Host JSON has node CRC but no source hashes, solve ID or solver version (`calibration.rs:476-515`).

**Failure:** byte readback does not prove that the active model belongs to the captured dataset/profile. Later extrinsic/tracking sessions cannot identify the intrinsic used.

**Contract:** canonical intrinsic content hash persisted on host/node and recorded on every dependent capture.

## FREX-specific risks

### F1 — `capture_us` is not exposure time

`camera_capture.c:886-890` says it is a software timestamp assigned after VSYNC processing, not hardware-latched exposure/completion. Recorder comments describe actual exposure (`frame_recorder.rs:325-340,378-393`), overstating evidence.

**Control:** logic analyzer/photodiode test of FREX/strobe and optical response with injected per-node delay that must be detected.

### F2 — High-rate slot association is heuristic

Firmware chooses the trigger closest to 4 ms latency within `-1..12 ms` (`sync_capture.c:255-290`). At 100/120 Hz adjacent slots overlap the window.

**Failure:** jitter/stale frames can receive the wrong nonzero tick.

**Control:** test the production matcher across cadence boundaries, wrap, jitter and +1-slot sabotage. Prefer transporting trigger ordinal/epoch instead of post-hoc inference.

### F3 — Nonzero tick is not complete synchronization readiness

Scheduler fails closed if FREX cannot arm (`sync_capture.c:416-430`) and intrinsic rejects zero tick (`main.rs:2520-2525`), but nonzero tick does not prove clock-generation continuity, uncertainty, no recovery, or unchanged settings.

Record clock domain/generation/revision/uncertainty, BSSID epoch, FREX status, trigger/stale/recovery counters and settings generation. Current `RecordedNodeState` has only a subset and is not frame-bound (`frame_recorder.rs:136-150`).

### F4 — Correct rationale for FREX intrinsics

A static single-camera intrinsic solve does not need cross-camera simultaneity. FREX is justified for shutter-mode/profile parity with tracking. Compare FREX-on/off downstream ray error; do not claim a mathematical synchronization need that is absent.

## Missing versioned deferred-solve contract

### Session

Schema/version; intrinsic/extrinsic kind; stable capture/solve UUID; board type/corners/square unit/asymmetric orientation marker; requested views; complete/incomplete and dropped IDs; source/software build; solver/version/settings.

### Camera/profile

Node and sensor identity; firmware build and boot nonce; dimensions/format/stride; crop/binning/scaling/profile/JPEG quality; mirror/flip; exposure/gain/WB/VTS/HTS/PCLK or settings hash; intrinsic content ID used by extrinsic capture.

### Frame

Stable frame ID; node/sequence; JPEG or Y8 payload and hash; tick/capture time; clock domain/generation/revision/uncertainty; FREX/recovery epoch; accepted/rejected and reason; optionally detected corners plus detector/version/settings.

### Result

K plus named distortion model/order; explicit extrinsic convention/units/world; exact input frame IDs; per-frame and aggregate errors; rejected frames/reasons; ambiguity evidence; result hash; host/node verification state.

Rerun should hold canonical machine-readable records/blobs under stable entity paths. Scalars can be duplicated for charts. Flattened `values: Vec<f64>` (`frame_recorder.rs:152-177`) is not a solve contract.

## Mandatory tests and negative controls

### Native intrinsic

1. Golden real/synthetic parity against current OpenCV oracle: corners, K, FOV, distortion mapping, per-view errors.
2. Real endpoint with no Python/scripts.
3. Blank, blurred, clipped, partial, wrong-size, repeated and mirrored boards.
4. Duplicate/near-duplicate, center-only, one-scale and no-tilt diversity failures; remove each gate and see red.
5. NaN/Inf, implausible focal/principal point, folded distortion, excessive coefficients/RMS reject.
6. Reverse/transpose corner ordering sabotage fails.
7. Live and closed-`.rrd` solve produce the same canonical result.

### Native extrinsic

1. Known-pose fixture asserts camera center/orientation, not only reprojection.
2. Invert R/t sabotage fails.
3. Mixed tick/epoch/profile/intrinsic ID rejects before solve.
4. Mirrored/rotated/sideways ambiguity fixtures.
5. Wrong resolution/crop/mirror/sensor/intrinsic hash rejects.
6. Concurrent solve isolation.
7. Missing, duplicate and stale camera identity rejects.

### FREX

1. Production trigger matcher boundary/wrap/jitter/+1-slot tests.
2. SCF1/TCP/UVC malformed, truncated, zero-tick and stale-epoch fixtures.
3. Hardware optical/electrical injected-delay test.
4. Forced FREX recovery creates a new generation; frames cannot mix.
5. Mid-capture setting/orientation/profile mutation splits or rejects.

### Rerun

1. Exact JPEG and Y8 pixel/hash/metadata readback.
2. Restart and solve from `.rrd` after deleting temp data.
3. Queue overflow/write failure marks incomplete and blocks solve.
4. Stop joins writer and surfaces flush failure; inspect final artifact.
5. Removing image logging while retaining result logging makes replay test fail.
6. Removing board/profile/intrinsic metadata fails validation before solve.

## Existing tests and gaps

Useful current tests cover config validation, duplicate suppression, PGM serialization and cancellation (`calibration.rs:535-680`); extrinsic request validation and intrinsic ambiguity (`extrinsic.rs:283-347`); APP15 timing parsing (`usb_camera.rs:1039-1060`); and recorder queue/timeline helpers (`frame_recorder.rs:755-1086`).

They do not prove native solver execution, no-Python endpoints, `.rrd` replay, Y8 round trip, durable source/result co-location, common extrinsic tick/epoch, concurrent isolation, or flush/write failure handling. Python extrinsic tests may skip successfully if Blender fixtures are absent (`server/tools/test_extrinsics.py:55`). Recorder tests inspect helpers/queues rather than whether a deferred solver can read the encoded artifact.

## Minimal implementation sequence

1. Define one Rust calibration dataset type for live capture, solve, Rerun and replay.
2. Make calibration own recording; log JPEG/Y8 automatically; close with join/flush/completeness.
3. Port intrinsic in place using one existing Rust dependency stack and preserve quality gates. Delete Python launch only after no-Python parity.
4. Assemble extrinsic sets server-side from timed frame caches, select one common slot, bind exact intrinsic IDs. Browser requests capture/solve instead of constructing datasets.
5. Port PnP/extrinsics with explicit ambiguity policy and atomic persistence; delete subprocess/shared work directory.
6. Add one `.rrd` reader/replay command or API using the same solver functions.
7. Keep Python only as a temporary test oracle; shipped package must not invoke or require it.

## Build/dependency observation

`cargo tree -p studio-server` confirms native calibration crates and Rerun are selected. `cargo test -p studio-server --no-run` was attempted; after waiting on the shared target lock it compiled the large new dependency graph but did not finish within 180 seconds. This report does not claim a green build. The architectural result is independent: both production solve handlers visibly launch Python and no source call site invokes the new native calibration crates.
