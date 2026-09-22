# Clock/ring interaction: plans prepared, not run

The internal ring helped VGA, but QVGA stayed flat. Next test whether slowing the pixel ingress can improve completed-frame throughput by reducing burst pressure, even at a lower sensor cadence. VGA VCO400/480/560/600/640 uses the existing full-field geometry and never exceeds the selected40MHz PCLK ceiling. Compare with a64KiB ring held fixed. QVGA explicitdiv5..8 are existing experimental sensor profiles and require fresh sensor-pattern checks before any FPS credit; they must not inherit validity from the default87.5/35MHz profile.

Keep memory clock40MHz, direct DMAoff, algorithm3 and two PSRAM framebuffers fixed. Pattern checks first, then fixed30s windows with return-to-baseline controls. Reject distorted images, wrong profiles, missing observations, resets, recovery, failed starts or lost control. No compressed/lower-precision pixel format is introduced.
