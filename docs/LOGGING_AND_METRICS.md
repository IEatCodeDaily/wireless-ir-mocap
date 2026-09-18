# Logging and metrics architecture

The capture record and operational metrics have different schemas, retention,
and failure semantics, so they intentionally use separate stores.

## Authoritative experiment record: MCAP

Every successful Studio tracking start automatically creates
`recordings/tracking-<unix-ns>.mcap` (override the directory with
`MOCAP_RECORDING_DIR`). The `/mocap/centroids` channel contains JSON messages
with an embedded JSON Schema, host receipt time, node capture time, boot nonce,
sequence, clock health, pipeline timing, and every marker measurement.

The UDP receive thread never performs file I/O. An 8192-entry bounded channel
feeds the MCAP writer, which flushes a complete chunk at least once per second.
Queue drops and write failures are counted, exposed in the UI and `/metrics`,
and are never reported as successful writes. Tracking stop waits for MCAP's
footer/index to finish.

MCAP is the source of truth because it is append-oriented, self-describing,
supports heterogeneous timestamped topics, indexed seeking, compression, and
partial-file recovery. Camera frames, calibration revisions, 3D tracks, and
control events can become additional channels without changing the container.

## Operational metrics: VictoriaMetrics

Studio exposes Prometheus text format at `GET /metrics`. Scrape this endpoint
with VictoriaMetrics/vmagent for dashboards, regression tests, and alerts.
Current metrics cover accepted/rejected/invalid packets, source-binding
failures, sequence gaps, tracking state, and MCAP writer health.

Keep labels bounded (for example `node_id=0..15`, transport, resolution). Never
put sequence numbers, session UUIDs, marker IDs, timestamps, or log messages in
metric labels; those create high-cardinality churn. Raw frames and marker arrays
belong in MCAP, not a metrics TSDB.

## Visualization and replay: Rerun

Rerun is a derived live/replay sink for images, 2D observations, 3D points,
transforms, and timing plots. Feed it from the accepted in-memory event stream
or an MCAP replay converter. Saving `.rrd` files is useful for visual debugging,
but MCAP remains authoritative so a viewer/version change cannot strand the
experiment corpus.

## Later analytical export

For large cross-session analysis, batch-convert MCAP channels to partitioned
Parquet and query them with DuckDB. This avoids putting an OLAP database in the
real-time ingestion path while preserving fast columnar analysis.


## Clock semantics and audit status

Reviewed 5 September 2026, revised 18 September 2026. `host_time_ns` is host epoch arrival time. `capture_us` is the frame's capture timestamp for **row 0**, mapped through the node's FTM clock model into the shared hub domain (`IRP1_FLAG_CLOCK_VALID` says whether that mapping was valid; when it is not, the value is a raw boot-relative stamp comparable only within that node). `row_period_ns` is the rolling-shutter row period: a marker at image row y was exposed `y * row_period_ns` after `capture_us`, which at the VGA tracking envelope spans 12.4 ms from the top of the frame to the bottom. Stage `*_us` fields are bounded wire-format durations, not a series of globally synchronized absolute timestamps. Do not subtract these fields from host epoch time to report capture-to-output latency without a validated clock mapping.

MCAP records all accepted marker observations, while the native live estimator currently uses only the first marker per camera. Since 18 September the estimator groups observations by row-corrected capture time rather than host arrival time, so the sync window measures when the cameras looked instead of when packets landed; observations that arrive after their group has closed are dropped and counted in `mocap_centroid_late_total`. That is still not a measured optical exposure midpoint. Capture-time replay, additional image/calibration/pose channels, and Parquet conversion are architectural directions, not established end-to-end validation in this audit. Rerun is a visualization sink, not an independent spatial reference.

The tracking test on 5 September finalized an empty MCAP (zero enqueued/written/dropped/write errors) after transport failures. An earlier API status reported a different recording with 1,222 writes, but that prior session was not independently located and validated. Neither status proves synchronized optical capture or calibrated accuracy. Preserve process executable hash, firmware identity, settings and calibration with every future measurement. See [test results](TESTING.md) and [known issues](KNOWN_ISSUES.md).
