# Reduce burst pressure before adding more frame buffers

HD ring32/48/64 exploration begins at8.43/8.66/8.70 delivered FPS, despite
larger owned DMA storage. The first48KiB trial still lost275 event-queue events
in approximately30 seconds. A ring alone does not cure sustained producer/copy
imbalance. No setting is promoted from these preliminary results.

Next compare the existing raw VCO knob at560/480/400/360/560MHz for each wide
resolution, holding ring size, geometry, algorithm3, PSRAM40MHz, two raw frame
buffers and radio constant. These reduce parallel pixel-clock bursts, potentially
allowing a larger proportion of frames to survive. The useful objective is valid
delivered FPS, not maximum sensor input clock. Run sensor-pattern checks before
crediting each new clock/resolution, then the frozen30s evaluator and stage counts.
Any promising result still requires repeated60s pairs and a300s sustained run.

This is native8-bit tracking. Packing luminance after capture would not shrink
the incoming DVP data or this internal DMA ring, and adds work before memory is
freed. A later fused threshold/run extraction experiment may reduce downstream
PSRAM traffic, but must preserve the detector oracle and real image integrity.
