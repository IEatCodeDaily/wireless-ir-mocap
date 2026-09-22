# Internal raw DMA ring capacity

Status: prepared, not built or tested yet. Current hardware remains49b316604eac2f1d on node0 and360aff on nodes1/2.

Hypothesis: the internal raw bounce ring cannot absorb sensor bursts quickly enough while its consumer writes40MHz PSRAM. PSRAM framebuffer depths2/3/4 did not improve throughput. Grow the internal ring only, retaining the old EOF chunk size and therefore its interrupt cadence. JPEG batching remains unchanged and direct PSRAM DMA stays off.

Volatile cam rawring32/48/64 is valid only in modeOFF. Default32 preserves existing allocation calculations. Actual total bytes are rounded down to an integer number of unchanged DMA chunks (often30720/46080/61440). The managed patch handles only1-byte raw input/output in bounce mode, clamps requested capacity and leaves allocation failure handling intact.

Validate active requested/actual ring and unchanged chunk readback; fixed frame geometry; no reset, recovery or control regression; native sensor bars at each tested ring; exact detector selftest; UDP tracking unique observations and capture cadence. Measure internal free memory, not merely PSRAM remaining. Test32/48/64/32 atQVGA,VGA,HD on node0 before any fleet change. More ring memory is discarded unless valid throughput improves repeatedly.
