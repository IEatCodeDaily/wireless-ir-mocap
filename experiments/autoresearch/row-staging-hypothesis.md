# Exact internal-RAM scanline staging

Baseline: canonical 360aff, PSRAM40, raw DMA off, detector algorithm3.
Candidate: algorithm4 copies each completed Y8 row once to an aligned 4096-byte internal buffer, then uses the same exact algorithm3 scanner and connected components. No pixel quantization, full-frame copy, sensor timing change or queue-depth change. Default stays3. Source-before snapshots preserve the prior implementation.

Hypothesis: sequential PSRAM reads followed by hot internal-RAM scanning reduce memory stalls/cache contention sufficiently to offset memcpy. Negative result is plausible for dark scenes already skipped quickly by PIE. This is an isolated memory-access experiment, not yet concurrent capture/detection strip pipelining.

Checks: all five detector variants vs independent flood fill; every threshold; unaligned rows/tails; peak/area/bounds/eccentricity equality; wide4095 row staging bound; actual ESP32 on-device selftest. Host timing is not a device FPS claim.

Experiment: after building/archiving/OTA on node0, compare algorithm3/4/3/4 for VGA and HD with identical source image and settings,30seconds each. Continue only while image integrity, health and stop controls pass. Log every outcome. Preserve the 360aff archive as explicit rollback.
