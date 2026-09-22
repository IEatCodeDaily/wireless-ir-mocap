# QVGA raw copy-DMA chunk experiment

Hypothesis: QVGA rejects are one 15,360-byte EOF chunk short. Smaller EOF chunks may change event ordering and accepted-frame throughput. Never copy unconfirmed DMA bytes or relax frame-integrity checks.

Run only after an exact candidate build ID replaces PENDING_BUILD_ID in raw-chunk-node2-plan.template.json. Node2, native8-bit exact detector3, copyDMA, 32KiB ring, qdiv8, diagnosticsON. Five30s trials: control0,7680,return0,3840,return0. Expected actualchunks15360,7680,15360,3840,15360; actualringbytes30720. Validate nativepattern separately for each override before FPS; repeat and sustain only passing improvements. No firmware default promotion from exploration.

All five new controls/candidates use Python perf_counter consistently for health, received events, preview samples, warmup and measurement boundaries. Saved field names ending _monotonic remain compatible; measurement_clock records implementation, resolution and domain. Previous WindowsPython3.12 monotonic clock was GetTickCount64 with15.625ms resolution, which quantizes historical host interarrival/delivery residuals. Preserve old results unchanged; they are not GPIO timing truth. New timing domain is QueryPerformanceCounter on this host; never compare absolute timestamp values across old/new domains.
