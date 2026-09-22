# Sensor cadence versus accepted capture rate

Status: investigation design only. No new sensor register configuration applied.

The current exact detector averages about4ms at QVGA and16.7ms at VGA, while
delivered tracking is about32 and24FPS respectively. Extra PSRAM framebuffers
did not consistently help. These measurements point outside detector arithmetic,
but do not independently measure sensor VSYNC or prove one particular bottleneck.

Primary source: OmniVision OV5640 datasheet, table2-1 and clock-control section:
https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf
The table lists QVGA120FPS, VGA90FPS and specific subsampling/readout conditions.
These are sensor capabilities, not measured ESP32 end-to-end rates. The cited
revision gives an800MHz VCO ceiling; retain that existing firmware ceiling.

First instrument driver VSYNC/EOF counts, whole-frame rejects, event queue
overflow, copy duration and framebuffer queue age alongside delivered frame
timestamps. Counters must be bounded/cheap and must not allocate or log in ISR.
Use snapshot/reset under an appropriate critical section, or monotonic counters
with wrap-aware host differences. Distinguish source cadence, driver acceptance,
detector consumption and transport delivery. Source inspection on10 September
clarified that existing framebuffer timestamps are set in cam_start_frame after
the VSYNC event is processed, rather than at frame completion. These software
capture-start timestamps are not independent sensor VSYNC/exposure timestamps.

Then inspect incoming sensor window, horizontal/vertical increments, binning,
HTS/VTS, exposure limits and clock dividers against the datasheet and supported
driver implementations. Do not assume reducing output dimensions reduces sensor
readout work, or that changing a single blanking register preserves integrity.
The earlier shortened VGA JPEG line setting failed the pattern gate and remains
rejected.

Any subsampling candidate needs full-frame native pattern checks, register
readback, unique source/capture timestamps, all-mode transitions and sustained
health tests. Preserve the declared field of view; explicitly label a change in
sampling/filtering. Optical marker sensitivity, aliasing and centroid accuracy
cannot be qualified with the current empty views. Do not present a faster empty
scene as proof of equivalent tracking accuracy.

Post-capture3/4bit packing remains lower priority: it adds work after the camera
already produced8bit luminance, does not enlarge the Wi-Fi DMA pool, and changes
threshold/peak precision unless a separate exact representation is designed.
See strip-pipeline-design.md for the bounded exact run representation alternative.

## Next instrumentation scope

Source anchors inspected10 September: driver/cam_hal.c ll_cam_send_event receives
VSYNC and DMA EOF events; cam_start_frame can fail when no framebuffer is free;
cam_task rejects wrong raw byte counts and replaces a full framebuffer queue;
cam_take validates JPEG completion. Count these stages separately before changing
sensor timing. Framebuffer timestamps are written in cam_start_frame immediately
after ll_cam_do_vsync, not in the VSYNC ISR and not at exposure.

Prefer an OFF-only diagnostic enable and a compact readback of monotonic counters:
VSYNC events, EOF events, ISR event-queue overflow, successful frame starts,
no-buffer starts, wrong raw size, invalid JPEG, queue replacement and frames
returned to the consumer. Use lock-free aligned32-bit atomics only after verifying
the target compiler guarantee, or a short appropriate critical section. No ISR
allocation/printing and no per-pixel instrumentation. Take same-local-clock
snapshots after warmup and after the fixed measurement window; do not divide
boot-lifetime counts by just the benchmark duration. Test instrumentation OFF/ON
overhead on the same image before interpreting counts.

Preserve this as a reproducible managed-component patch and verify existing
patches still pass their reverse checks; overlapping patch context can otherwise
break clean rebuilds. An initial optional counter implementation is now built
as877a2f99897334a1; hardware qualification is pending. Its VSYNC field counts
controller events, including possible software matrix pulses, so it cannot alone
prove the physical sensor cadence. The configured compiler disables hardware
atomics; the implementation uses short supported task/ISR critical sections.

## Additional primary-source review,10 September

[ST's OV5640 driver](https://github.com/STMicroelectronics/stm32-ov5640/blob/main/ov5640.c)
changes only output-size registers in its QVGA table while retaining the common
sensor timing configuration. This illustrates why fewer output pixels need not
produce proportionally more frames. It is not a120FPS preset for this board.
[Linux's driver](https://github.com/torvalds/linux/blob/master/drivers/media/i2c/ov5640.c)
keeps separate DVP and CSI-2 timing tables, so MIPI examples are not drop-in DVP
settings. [The parallel application note](https://www.arducam.com/downloads/modules/OV5640/OV5640_Software_app_note_parallel.pdf)
describes night-mode dummy-line insertion reducing frame rate. Our firmware
already disables night mode; this review does not justify a new speed claim or
loosening the image-integrity gate.
