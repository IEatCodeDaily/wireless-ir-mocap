# Next bounded experiment: thresholded strips before PSRAM

Status: design only. Do not count as an implemented optimization.

The current OV5640 Y8 path receives one byte per pixel in internal DMA buffers, copies it to a PSRAM framebuffer, then leases the complete frame to the core1 detector. The exact detector already has begin/row/end entry points but the capture path does not feed them incrementally.

The 2/3/4 framebuffer sweep tests queue capacity. Algorithm4 tests scan locality. Neither removes the full-frame PSRAM write. If these are flat, the next experiment should target that write rather than allocate more frames.

Candidate producer: in the completed DMA-chunk task (not ISR), scan Y8 into bounded per-row runs carrying x0,x1,peak8. Keep the threshold fixed for the frame. A full run descriptor retains exact topology and peak values; unlike naive nibble quantization it does not move the threshold boundary. Worst-case alternating bright/dark input can expand, so explicitly bound strip descriptors and discard the whole frame on overflow.

Candidate consumer: a core1 task drains an owned bounded strip ring into connected-component accumulation. Each strip includes frame generation, row range, source timestamp and completion/error flags. Reject missing/out-of-order strips; emit nothing until complete. The producer must never wait for the consumer or reuse a published slot before release. On a full ring, mark the frame discarded rather than silently truncate it.

Preserve a normal full-Y8 diagnostic mode for pattern checks and a separate JPEG UDP preview mode. Reconfiguration must stop the producer, acknowledge the consumer exit and return every slot before freeing memory. Require explicit fault injection for queue overflow, truncated rows, stopped consumers, generation changes and OFF during a partial frame.

Before hardware promotion: independent flood-fill equivalence for all thresholds, diagonal connections across strip boundaries, peak/eccentricity, highly fragmented scenes, odd widths and all truncation/cancellation cases. Measure ingress/copy time, descriptor bytes, queue occupancy, completion latency, detector time, dropped whole frames and unique observations/sec. A faster producer with worse timesync or control response is a failed candidate.
