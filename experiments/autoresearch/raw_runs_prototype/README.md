# Exact sparse capture prototype

Not deployed or linked into firmware. No device FPS claim.

The representation retains each maximal horizontal run of pixels at or above
the frame's fixed 8-bit threshold: row, inclusive start/end and exact peak luma.
These eight-byte records preserve 8-connected components, area, geometric first
and second moments, bounding boxes, peak, selection and fixed-point centroids.
They do not reconstruct the original image and cannot be re-thresholded at an
arbitrary new threshold. They are for tracking, never a JPEG/raw preview format.

Bound the frame at 8192 runs, matching the retained detector workspace. Overflow,
out-of-order rows, invalid dimensions and incomplete frames fail closed. An empty
frame has zero records; a fully bright Full HD frame has 1080 records (8640 bytes)
before metadata. A checkerboard can exceed the cap and must report overflow,
not a plausible zero-marker success. Required metadata includes the frozen
threshold, dimensions, frame timestamp, completion state and run count.

The host test compiles the actual encoder with MSVC and compares its geometry
and component output against an independent pixel flood-fill oracle across
thresholds, alignment/tails, diagonal connectivity, peak values and limits.
Reconstructed rows in this host test retain classification and run peaks solely
to reuse that oracle; they are not a proposed device decompression stage.

Next target integration must encode while DMA chunks are still owned internal
memory, before full-frame PSRAM writes, and consume runs directly. Encoding after
full-frame capture would add a scan and leave the measured capture loss intact.
Do not share the detector's mutable workspace between camera and tracking tasks.
Keep raw byte-count validation, buffer ownership, incomplete-frame rejection and
native sensor-pattern verification. Start with a shadow comparison on the same
captured data before skipping full-frame writes. Synthetic dark-scene compression
is not proof of faster real tracking or unchanged optical sensitivity.

`raw_run_capture.h` adds a prototype frame/chunk adapter with a frozen frame ID,
threshold and geometry. It consumes complete rows synchronously, validates chunk
index and input offset, requires independent complete input-byte and event-loss
checks at finish, and permits only one publication attempt. It keeps no input
pointer. The driver must still prove DMA ownership and ensure run output does
not overlap input or get reused before the consumer releases it. A correct byte
count cannot detect overwritten DMA data by itself.

`test_capture.py` exercises the real C adapter against a scalar run oracle,
including all thresholds, full camera geometries, malformed chunks, input reuse,
overflow and publication failures. Native execution passed 1,035 scalar-oracle comparisons and lifecycle
contracts in `test-output/raw-run-capture-native-20260910`; the row encoder
also passed 2,048 independent flood-fill comparisons in a fresh run. Both host scripts reject optimized Python so their assertion
gates cannot silently disappear. None of this code is linked into firmware.
