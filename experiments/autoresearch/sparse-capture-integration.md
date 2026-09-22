# Next exact sparse-capture experiment

Status: design only. The row encoder has host correctness evidence; neither this
integration nor a device speedup has been measured. Complete the current fixed
firmware clock comparison before changing the camera driver.

## Why this experiment is different from packing after capture

The measured wide-resolution loss is in the DMA-event/copy path. The current
OV5640 native-Y8 path has one input byte per pixel and `ll_cam_memcpy` writes it
to a PSRAM framebuffer. The detector then reads that framebuffer. A separate
post-capture 4-bit packing pass retains that initial write and adds another scan.
It cannot make the incoming DVP bus or internal DMA ring smaller.

The proposed experiment encodes threshold runs while a completed DMA chunk is
still owned by the copy task. It retains exact threshold membership, geometric
moments and component peak luma. It does not retain arbitrary grayscale values
or permit arbitrary re-thresholding. Preview keeps its existing JPEG/UDP path.

## Ownership and validity contract

1. Freeze threshold, dimensions and software capture-start timestamp at frame
   start. Camera and detector use separate mutable workspaces.
2. Begin with a shadow encoder alongside the existing raw copy. Each framebuffer
   slot owns its bounded run storage until the consumer explicitly returns it.
   Do not pass a DMA-ring pointer to the detector after its ownership expires.
3. Current native-Y8 chunks are full rows: 15360 bytes is 12 HD rows or eight FHD
   rows; SXGA uses 10240 bytes, eight rows. Check divisibility at runtime and fail
   closed for unsupported geometry. Do not assume every future profile shares
   this property.
4. Count accepted input bytes independently of output record bytes. Require the
   same complete-frame byte count and event-overflow rejection as raw capture.
   A small run list cannot prove a complete frame. Keep the driver framebuffer
   length semantics unchanged during the shadow phase.
5. Reject encoder overflow, missing/out-of-order rows and incomplete frames.
   Preserve the 8192-run bound. Never reinterpret overflow as zero detections.
6. Compare the direct run consumer against the retained raw detector on the
   *same captured frame*, including component order, area, bounds, exact peak,
   centroid, eccentricity filtering and overflow. Keep the independent host
   flood-fill oracle too; agreement between two new implementations is weaker.
7. Only after shadow equivalence passes may a separately identified candidate
   omit full-frame PSRAM writes for tracking. Native raw pattern mode must still
   exercise the ordinary raw path; it cannot independently validate omitted
   writes, so retain shadow checks for the sparse path itself.

## Measurement and rejection

Measure encoder chunk time, missed capture events, complete unique observations,
detector time, slot age, memory high-water marks and command/recovery health.
Encoding adds work to the time-critical copy task; lower memory traffic is not
automatically higher throughput. Compare all-dark, bright bars, isolated blobs,
diagonal connections, noisy/checkerboard overload and the current physical scene.
Use matched 30-second exploration, three 60-second pairs, then 300-second loads
and tracking/preview transitions. No spatial-accuracy claim without a target.

An 8192-record slot is 64 KiB before metadata, so two bounded slots cost 128 KiB.
This is substantially smaller than two raw HD/FHD frames, but metadata,
consumer workspace, PSRAM access and worst-case CPU work still count. Allocate
slots once outside the hot loop, and preserve cooperative stop/return semantics.
