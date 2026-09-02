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
