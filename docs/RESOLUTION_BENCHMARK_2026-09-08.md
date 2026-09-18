# Four-node resolution benchmark, 8 September 2026

## Result

The current firmware delivers about **51–54 tracking FPS at QVGA**, **4.9 at
VGA**, **5.0 at HD**, and **2.35 at FHD**. The larger modes use stock sensor
timing; QVGA alone uses the tuned fast Y8 profile. These are measured rates of
the current implementation, not maximum capabilities of the OV5640 or ESP32-S3.

All four nodes ran the same installed firmware, **a12710b93010e136**, throughout.
There was no firmware OTA or sensor-clock retuning in this matrix. Studio was
rebuilt to select the tracking resolution explicitly and record its configured
dimensions. Hardware, wiring and probes were unchanged.

## Tracking: full four-node load

Rates are accepted centroid records per elapsed MCAP host-arrival interval.
Each trial requested 45 seconds after startup; recordings also include the
sequential node-start and stop tails. Detection is the mean on-node pixel-scan
duration, shown as the range across nodes. Node 2 is the clock responder.

| Resolution | Node 0 FPS | Node 1 FPS | Node 2 FPS | Node 3 FPS | Mean detection range (ms) | Packet gaps, fleet |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 320x240 QVGA, repeat | 53.098 | 53.574 | 51.092 | 52.474 | 1.89–1.94 | 1 |
| 640x480 VGA | 4.918 | 4.879 | 4.913 | 4.884 | 6.92–8.55 | 0 |
| 1280x720 HD | 5.045 | 5.028 | 5.062 | 4.997 | 19.15–20.04 | 0 |
| 1280x1024 SXGA | Unsupported | Unsupported | Unsupported | Unsupported | — | — |
| 1920x1080 FHD | 2.356 | 2.336 | 2.354 | 2.341 | 43.41–44.58 | 0 |

SXGA is a camera/preview/calibration enum but the installed `mode live`
command explicitly rejects it. It is not a measured zero-FPS result. These
five sizes are the application-exposed resolution set; other sensor/driver
sizes such as QQVGA or full five-megapixel still capture have no application
profile here and were not silently added or claimed as benchmarked.

The QVGA repeat recorded 11,882 packets and one sequence gap on node 3, with
no resets or harness validation errors. VGA, HD and FHD had no sequence gaps
or reset/health validation errors. Packet gaps do not count every sensor-frame
replacement or detector rejection; see the architecture review's loss-accounting
finding. No claim of zero physical frame loss is made.

The first QVGA trial **failed**: node 2 restarted (uptime fell, reset_reason=4,
ESP_RST_PANIC), then reported acquired frames but delivered no centroid packets
to Studio. Nodes 0/1/3 measured 52.258/53.242/52.987 FPS; node 0 had nine gaps.
Its retained recovery counter did not increase, so the old retained fault is
not the cause of this new reset. The later all-node repeat is shown above,
and the failed initial trial remains in the evidence index. No crash backtrace
was available; the panic cause is unresolved.

## Image preview: separate workload and transport

These trials stream packed grayscale images over Wi-Fi TCP through Studio's
HTTP preview path, with no centroid tracking running concurrently. Each asks
for 30 seconds; outstanding requests/start/stop tails can extend the actual
arrival span, particularly in failed trials. Rates below use distinct source
revisions and their actual source-arrival interval. JSON summaries include
arrival spans, request latency, errors and saved-frame geometry.

| Resolution | Node 0 FPS | Node 1 FPS | Node 2 FPS | Node 3 FPS | Result |
| --- | ---: | ---: | ---: | ---: | --- |
| QVGA | 2.229 | 5.531 | 3.110 | 3.517 | All four delivered; no request errors |
| VGA | 0.445 | 1.377 | 0.649 | 0.893 | All four delivered; no request errors |
| HD | — | — | — | — | Studio rejects configuration with its existing HD guard |
| SXGA | Partial | 0.467 | No frames | Partial | Fleet failed: request errors on 0/2/3 |
| FHD | Partial | Partial | No frames | One frame | Fleet failed: request errors on all four |

SXGA distinct revisions were 2/29/0/3 for nodes 0/1/2/3. FHD revisions were
2/4/0/1. Reconnection can reset a reader's revision and failed-stream samples
are incomplete, so these are diagnostic delivery counts rather than qualified
FPS estimates. The original failed-request logs only recorded HTTP 400;
the harness now retains response bodies on future runs and explicitly fails
validation for any preview request errors.

Because HD tracking worked, a separate direct TCP diagnostic exercised
`cam on hd gray` on all four nodes, bypassing Studio's preview guard and HTTP
delivery. It validated the 1280x720 banner and exactly 921,600 Y8 bytes per frame.

| Direct firmware HD TCP | Node 0 | Node 1 | Node 2 | Node 3 |
| --- | ---: | ---: | ---: | ---: |
| Received FPS | 0.243 | 0.434 | 0.272 | 0.271 |
| Complete frames | 8 | 14 | 9 | 9 |

That 30-second diagnostic completed with no frame-read errors or resets. It
shows the guard is broader than current Wi-Fi behavior warrants; it does not
qualify HD USB/UVC, long-run operation, or Studio HD preview. The guard remains
unchanged pending transport-specific qualification.

## Interpretation and limits

VGA's source interval was roughly 205 ms while detection cost was about
7–9 ms. HD scanning cost grew to about 20 ms, and FHD to about 44 ms, yet
acquisition still dominated. Larger tracking modes bypass the custom QVGA
timing code and use the stock OV5640 non-JPEG PLL/readout configuration. The
next FPS experiment should target resolution-specific sensor profiles and
verify actual clock/readout settings; reducing detector work alone cannot
remove hundreds of milliseconds of acquisition wait.

Raw preview has a much larger network payload than centroid tracking and
cannot be used as a proxy for tracking FPS. Preview is also lossy by design,
with a latest-frame reader and source-replacement counter.

The cameras had no deliberate IR marker target. Saved node-1 preview frames
show a ceiling/bright lights. Higher-resolution tracking produced nonzero
components, which is not by itself proof of false detections or corruption;
scene content, component thresholds and sensor profiles differ. QVGA tracking
had zero accepted markers. No calibrated detection accuracy, reconstruction
accuracy, synchronized optical exposure, or dynamic-target limit is established.

The analyzer still has the previously observed USB transport failure, so all
matrix trials explicitly use `--no-analyzer`. Cua Driver window screenshots
are retained at run start/completion; they show the Logic application's idle
state, not new timing waveforms. Saved raw image payloads include actual
dimensions and validated packed lengths for each successfully received mode.

The final 21:45 preflight found all four nodes online, on the matching firmware
and mode OFF. However nodes 0/1/3 had valid FTM fits but `clock_ready=0`; node 2
was the ready reference. Thus camera benchmark completion is **not** time-sync
readiness. This is retained as another observation motivating a unified clock
service and reference/epoch recovery tests. No firmware change was made to
mask the condition.

## Evidence and reproduction

Main index: `test-output/resolution-benchmark/20260908-213255/index.json`.
Each trial directory contains result.json, summary.json, events, screenshots
where startup succeeded, and the first raw preview image per responding node.
Tracking recordings are linked by absolute path in their summary.json.

| Trial | Evidence under test-output/pipeline |
| --- | --- |
| Initial QVGA tracking, failed | 20260908-213257-tracking |
| VGA tracking | 20260908-213428-tracking |
| HD tracking | 20260908-213532-tracking |
| FHD tracking | 20260908-213635-tracking |
| QVGA preview | 20260908-213739-preview |
| VGA preview | 20260908-213824-preview |
| HD preview, API rejected | 20260908-213913-preview |
| SXGA preview, failed | 20260908-213920-preview |
| FHD preview, failed | 20260908-214038-preview |
| Direct HD preview | 20260908-214237-direct-hd |
| Final QVGA tracking repeat | 20260908-214337-tracking |

Final preflight: `test-output/timing-preflight/20260908-214506-551666/`.

From the repository root, with Studio running and four nodes online:

```powershell
.\test-output\saleae-automation-env\Scripts\python.exe firmware/ftm_clocksync/tools/benchmark_resolutions.py
```

Direct HD diagnostic:

```powershell
.\test-output\saleae-automation-env\Scripts\python.exe firmware/ftm_clocksync/tools/benchmark_direct_preview.py --resolution hd --seconds 30
```

The matrix intentionally preserves unsupported/failed trials. A completed matrix
is not equivalent to every trial passing. Its index records each exit code and
validation outcome. A failed cleanup or unreachable node pauses the matrix.
The benchmark server release build and all 37 server tests passed; benchmark
Python files passed syntax checks. The running server remains available and
the next ordinary tracking start explicitly defaults to QVGA.

Separate review: [architecture findings and proposed implementation sequence](ARCHITECTURE_REVIEW_2026-09-08.md).
