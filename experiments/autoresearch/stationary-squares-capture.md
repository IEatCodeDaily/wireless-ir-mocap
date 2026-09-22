# Stationary squares evidence capture

`capture_stationary_squares.py` is a guarded-main, explicit-run harness. Importing it contacts no hardware. It uses only pure frame/profile/2D comparison helpers; it does not import the older scripts that perform work at import time.

Run only when the hardware owner releases other experiments and the selected node has a firmware build supporting `cam pattern squares` (OV5640 0x503d=0x82 with checked readback). Example from the repository root, substituting a verified full build ID and a new output folder:

```powershell
.\test-output\saleae-automation-env\Scripts\python.exe experiments/autoresearch/capture_stationary_squares.py --node 2 --expected-build-id 0123456789abcdef --output test-output/stationary-squares/new-baseline --raw-chunk 0 --raw-ring 32 --qdiv 8 --perf on
```

An optional `--reference-y8 PATH` must be a complete 320x240 tightly packed Y8 image with structure in both axes. Every sampled pixel is compared exactly; there is no fitting, autoalignment, luminance tolerance, or automatic reference promotion. Without it, the output is explicitly a reference candidate. The first sampled frame is used only for stationarity comparisons. Repeated rows, equal luminances and whole repeated periods remain indistinguishable.

The harness verifies unique Studio node/IP selection and node/build health before commands; commands use explicit network routing. It configures Studio QVGA native Y8 over UDP, initializes the sender, enables squares, drains 12 distinct frames, then collects at least 20 more. Preview session, source generation, modular sequence advancement and strictly increasing capture timestamps must remain valid. Every delivered envelope is saved before validation; valid frames also receive Y8/PNG files and identities. This is a sampled structural check, not a stream-rate benchmark or an independent hardware ground truth.

Active profiles before/after must match, including requested/actual raw chunk, 32KiB request rounded to 30720 DMA bytes, copy DMA, qdiv8 and perf. The alternate `--raw-chunk 3840` and `--perf off` options allow matched future comparisons. Health before/after uses the existing boot-epoch/recovery validator; any readback, identity, stationarity or control failure fails the run. Cleanup independently attempts pattern off, Studio camera stop, mode OFF, OFF-mode and deinitialized-camera readbacks, then health. There is no hardware retry/reset or hidden fallback. A failed initial health identity prevents commands to an unverified endpoint.

The Studio camera stop/configure APIs own the shared preview session; this is an exclusive experiment. Captures create a new directory and never overwrite an older report. A host process kill/power failure cannot guarantee finally cleanup; check node state before the next run. No FPS numbers or trusted/hardware-qualified claims are generated even when every check passes.

Pure unit tests: `test_capture_stationary_squares.py`. Hardware execution has not been performed as part of harness preparation.
