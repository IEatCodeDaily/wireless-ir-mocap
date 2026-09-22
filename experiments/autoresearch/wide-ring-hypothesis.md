# Wide raw capture loses frames at the DMA event queue

877a2 diagnostics011527: HD starts17.70/s, returns8.42/s,280 event-queue overflows;
SXGA starts13.22/s, returns6.09/s,214 overflows; FHD starts8.24/s, returns3.46/s,
145 overflows, each over approximately30s. These are software driver events and
accepted frames, not optical exposure timing. No raw-size rejects, buffer shortage
or framebuffer queue replacement appeared in those wide steady-state windows.

Local cam_hal.c sets the event queue capacity to DMA-ring chunk count minus one,
minimum one. The current HD/FHD32KiB request yields two15360-byte chunks and only
one queued event. SXGA uses three10240-byte chunks. The existing ring knob grows
both owned internal DMA storage and the associated queue while retaining EOF
chunk size. Increasing only an event queue without enough owned DMA data storage
could instead admit overwritten data, so that is not this experiment.

Test32/48/64/32KiB separately atHD/SXGA/FHD, same877a2 build, node0, nativeY8,
algorithm3, clocksauto, rawbuffers2, radio52, diagnosticsON,30s windows with2s
settling. Raw sensor-pattern checks for each new ring/resolution precede credit.
Read actual rounded ring and chunk sizes. Count queue overflows, receivedFPS,
driver starts/returns, detector duration saturation, memory headroom, health and
cleanup. Promising settings need three paired60s repeats and300s sustained load.

QVGA is a separate failure mode:32.13 returned/s versus64.27 starts/s,971 raw-size
rejects in the measured window, no queue overflow. It must not be assumed solved
by a ring-capacity change. Driver-completion ordering, rejected lengths and raw
frame-end handling remain hypotheses, not established causes.
