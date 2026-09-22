# Residual burst buffering at the lower clock

Prepared only; do not overlap the active shared clock-pair qualification.
`wide-clock360-ring-plan.json` holds node0 image877a2f99897334a1, VCO360,
native Y8, exact algorithm3, PSRAM40, two framebuffers and all sender settings
fixed. It compares owned DMA rings32/48/64/32KiB in30-second windows for
HD/SXGA/FHD. All thresholds, sensor dimensions and row geometry stay unchanged.

Earlier larger-ring tests at VCO560 gave small gains with substantial internal
memory cost and retained frequent event overflow. VCO360 nearly eliminated HD
overflow but left approximately0.5 events/s in SXGA and0.7 in FHD. This combined
experiment asks whether extra owned buffering absorbs the remaining bursts once
average producer pressure is lower. Increasing the event queue without matching
DMA ownership remains forbidden.

Before execution, confirm exact canary build and run native sensor-pattern
checks at VCO360 with rings48 and64 for all three resolutions. Run this only
after the current shared comparison and its health/transition checks finish or
stop. Any improvement requires paired confirmation and a sustained run. Retain
minimum internal heap and largest DMA block; do not promote a small FPS gain
that compromises subsequent camera initialization. This is not a promoted
default and is not evidence for luminance quantization.
