# ESP32-S3 IR tracking pipeline: where the frames are going and how to get them back

Research report, 2026-09-21. Target: `firmware/ftm_clocksync` on ESP32-S3 + OV5640,
esp32-camera (patched), octal PSRAM @80 MHz, Y8 tracking mode
(FREX -> grab -> threshold/CCL centroid -> IRP1 UDP).

Scope: targeted improvements to a working pipeline. No rewrites proposed.
Numbers are either (a) measured on this rig and cited as such, (b) published with
a URL, or (c) explicitly marked as an estimate.

---

## 0. The arithmetic that frames everything

Measured on this rig: detection is ~3.9 ms at QVGA and ~16-18 ms at VGA (PIE
algorithm 3). That is **12.2 cycles/pixel at QVGA, 13.3 cycles/pixel at VGA** at
240 MHz. A byte-per-pixel scan costing 13 cycles/pixel is not bound on the
compare - it is bound on getting the byte to the CPU.

Published ESP32-S3 memory throughput (octal PSRAM @80 MHz, cache-flushed harness v1.3):

| path | rate |
|---|---|
| PSRAM -> IRAM, 32-bit loop / memcpy / PIE 128-bit | 56.8 - 58.1 MB/s |
| IRAM -> IRAM memcpy | 366 MB/s |
| IRAM -> IRAM PIE 128-bit (32-byte loop) | 1830 MB/s |
| PSRAM -> PSRAM (any method) | 21 MB/s |

Source: <https://github.com/project-x51/esp32-s3-memorycopy>

Key result: **PIE/SIMD gives zero benefit when the source is PSRAM** (58.13 MB/s
for both the scalar 32-bit loop and the PIE 128-bit loop). The bus, not the ALU,
is the limiter. This is consistent with ESP-IDF's own warning that data sets
larger than the 32 KB data cache fall back to raw external-RAM speed:
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/external-ram.html>

Implied floors for reading the frame once out of PSRAM at 58 MB/s:

| res | bytes | PSRAM read floor | measured detect |
|---|---|---|---|
| QVGA 320x240 | 76.8 KB | 1.32 ms | 3.9 ms |
| VGA 640x480 | 307.2 KB | 5.3 ms | 16-18 ms |
| HD 1280x720 | 921.6 KB | 15.9 ms | HD ceiling 11.1 fps = 90 ms/frame |

**Conclusion driving the priority list:** ~1/3 of detect time at every resolution
is the PSRAM read itself and no algorithm can remove it. The rest is scan work
that SIMD and early-exit can attack. The biggest single win is to not make the
PSRAM read at all - process the DMA bounce buffer in internal RAM while the
sensor is still shifting the frame out.

---

## Priority 1 - Detect on the DMA bounce buffer, in internal RAM, as lines arrive

**What to change.** The esp32-camera S3 driver already receives every non-PSRAM-DMA
frame into an internal-SRAM ping-pong bounce buffer and copies half-buffers to
the framebuffer inside `cam_task`. In `cam_hal.c` the loop is:

```c
case CAM_STATE_READ_BUF:
  if (cam_event == CAM_IN_SUC_EOF_EVENT) {
    if (!cam_obj->psram_mode) {
      frame_buffer_event->len += ll_cam_memcpy(cam_obj,
          &frame_buffer_event->buf[frame_buffer_event->len],
          &cam_obj->dma_buffer[(cnt % cam_obj->dma_half_buffer_cnt)
                               * cam_obj->dma_half_buffer_size],
          cam_obj->dma_half_buffer_size);
```

Each `CAM_IN_SUC_EOF_EVENT` therefore hands you a *complete, line-aligned strip*
of the frame sitting in internal SRAM, several times per frame, while the sensor
is still reading out. `ll_cam_calc_rgb_dma()` in `target/esp32s3/ll_cam.c`
explicitly sizes `dma_half_buffer` to be a whole number of lines
("Adjust EOF size so that height will be divisible by the number of lines in
each EOF"), and this repo already overrides that size via the
`esp32-camera-raw-dma-ring.patch` hook `ftmcs_camera_raw_dma_chunk_bytes()`
(7680 or 3840 bytes = 24 or 12 QVGA lines).

You already have the exact API needed to consume strips: `centroid_stream_begin()`
/ `centroid_stream_row()` / stream finish in `centroid_detector.c`. `centroid_detect()`
is literally a loop over `centroid_stream_row()`. So the change is to call
`centroid_stream_row()` on the bounce-buffer strip from the driver hook instead of
re-reading the assembled frame from PSRAM later.

**Where.** New weak hook in the existing patch set (sibling of
`ftmcs_camera_raw_dma_chunk_bytes`), called from `cam_task` right before/after
`ll_cam_memcpy`, passing `dma_buffer + (cnt % cnt_max) * half_size` and the strip's
first row index. Gate it on `!jpeg_mode && !psram_mode && in_bytes_per_pixel==1`,
exactly like the existing raw-DMA guards.

**Expected gain.** Two compounding effects:
1. The scan source moves from 58 MB/s PSRAM to internal SRAM (366 MB/s memcpy,
   ~1.8 GB/s with PIE loads). Removes the ~1.3 ms (QVGA) / ~5.3 ms (VGA) read
   floor, and unblocks SIMD, which is currently pointless on PSRAM data.
2. Detection overlaps sensor readout instead of following it. At VGA the
   28.8 ms frame period currently contains ~17 ms of serial detect; overlapped,
   the residual serial part is one strip's worth (~1/8 to 1/20 of the frame)
   plus the merge/emit tail.
   Estimate: VGA 34.7 -> sensor-limited (40+ target reachable); QVGA detect cost
   effectively vanishes from the cadence budget. This is an estimate, not measured.

**Risk.** Medium-high. You are running detector code inside the camera driver's
task (priority `configMAX_PRIORITIES - 2`), so a slow strip directly causes
`cam_hal: DMA overflow` / `EV-EOF-OVF` rather than a dropped frame. Mitigations:
keep the strip scanner in IRAM (`IRAM_ATTR`), keep its workspace in
`MALLOC_CAP_INTERNAL` (the detector already uses `alloc_hot()` for this), and
keep the existing full-frame path as the A/B fallback behind a runtime flag, as
the repo already does for `rawdma`. Second risk: the repo's own history warns
that direct Y8 DMA produced a 1-pixel comb - validate on pixels (test pattern,
std/max/byte-size checks), never on FPS.

**Sources.**
- <https://github.com/espressif/esp32-camera/blob/master/driver/cam_hal.c>
- <https://github.com/espressif/esp32-camera/blob/master/target/esp32s3/ll_cam.c>
- <https://github.com/project-x51/esp32-s3-memorycopy> (PSRAM vs IRAM rates)

---

## Priority 2 - Decouple cadence from detection: skip gracefully instead of collapsing to a subharmonic

**The bug, precisely.** In `live_track.c`, `wait_next_slot()` computes
`slot_index = now_hub_ps / period_ps + 1` and sleeps to that absolute slot; the
loop then does FREX trigger -> grab -> detect -> send *serially before returning*
to `wait_next_slot()`. If work takes longer than one period, the next computed
slot is 2 periods away, so the achieved rate halves exactly (60 -> 19.97 is the
3x version of the same effect, and 636 "skipped" slots is that counter firing).
This is the classic fixed-phase-deadline collapse: miss by 1 us, lose a whole
period.

**What to change (three independent fixes, cheapest first):**

1. **Phase-tolerant slot selection.** When the loop returns late, do not jump to
   `now/period + 1` unconditionally - if `now` is within a small epsilon of the
   next boundary (say < 15% of a period past it), fire immediately and record the
   phase error in the existing `phase64` telemetry rather than waiting a whole
   period. IRP1 v2 already carries `capture_us` in hub time, so the host does not
   need the emission to be perfectly on-grid; it needs to know *when* it happened.
   Gain: turns a 50 -> 18.8 fps collapse into ~45-48 fps with a few hundred us of
   jitter. Risk: low, but jitter must stay well inside the 20 ms sync window
   (rolling shutter already eats 12.4 ms of it at VGA - see
   `references/capture-time-grouping.md`), so bound the epsilon.

2. **Producer/consumer split (already designed, not yet landed).** The prior
   research report in `test-output/centroid-pipeline-research/REPORT.md`
   specifies frame-ring + detect-on-the-other-core, and correctly notes
   `esp_camera_fb_get()` blocks on a *new* DMA completion by design, so
   pipelining must be at task level, not buffer level (confirmed by ESP-FAQ's
   description of capture as an ongoing background process). With Priority 1
   landed, the consumer becomes cheap enough that this matters less - but the
   split is what makes a late detect cost *one frame's staleness* instead of one
   slot's cadence.

3. **Decimate deliberately, not accidentally.** If detect cannot keep up, emit
   IRP1 for every Nth slot with N chosen once and reported in telemetry, rather
   than letting the deadline math pick N=2 or N=3 silently. A stable 30 fps beats
   an unstable 39.6-with-occasional-19.9.

**Where.** `live_track.c` `wait_next_slot()` and the tracking task body;
`stats.cadence_skipped` already exists as the observable.

**Expected gain.** Eliminates the subharmonic cliff. Between the current
"39.6 fps or 18.8 fps, nothing in between" and a graceful degrade, the practical
sustained rate at the tipping point roughly doubles.

**Risk.** Low for (1) and (3). The correctness constraint is that `capture_us`
must stay truthful - never back-date a packet to its nominal slot.

**Sources.**
- ESP-FAQ camera application (capture is a background process; `fb_get` selects
  which buffer you observe):
  <https://docs.espressif.com/projects/esp-faq/en/latest/application-solution/camera-application.html>
- esp32-camera README (>=2 framebuffers => continuous I2S/LCD-CAM, frames pushed
  to a queue, "allows for double the frame rate"):
  <https://github.com/espressif/esp32-camera>
- Prior in-repo analysis: `test-output/centroid-pipeline-research/REPORT.md`

---

## Priority 3 - Sensor-side pixel reduction (fewest pixels is the cheapest speedup)

The OV5640 can cut the pixel count before a single byte crosses the DVP bus.
This is strictly better than any CPU-side optimisation because it removes bus
time, DMA time, and scan time simultaneously.

**Mechanisms available on this part:**

| mechanism | registers | effect |
|---|---|---|
| horizontal/vertical subsample (skip) | `0x3814` X_INC, `0x3815` Y_INC | `0x11` = 1:1, `0x31` = 2x, `0x71` = 4x |
| 2x2 binning | `0x3821` bit / driver `binning` flag | averages 2x2 photosites (better SNR than skipping) |
| windowing / cropping / panning | `0x3800`-`0x3814` | arbitrary ROI out of the 2592x1944 array |
| ISP downscale | `ISP_CONTROL_01` bit 0x20 (`scale`) | scales any window to the output size |
| line/frame timing | HTS `0x380C/D`, VTS `0x380E/F` | sets row period and frame period |

The OV5640 datasheet documents windowing via `0x3800~0x3814` (section 4.2) and
lists "support for horizontal and vertical sub-sampling, binning" plus "support
for minimizing artifacts on binned image" in its feature list:
<https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf>

**Your code already does most of this** - `camera_set_tracking_subsample()` in
`camera_capture.c` writes `0x3814/0x3815 = 0x71` for 4x and drives
`set_res_raw(..., scale=true, binning=true)`. The remaining levers:

1. **Run tracking at QVGA output from a *binned* full field rather than at VGA.**
   You get the same field of view with 4x fewer pixels. Accuracy cost is real but
   bounded: centroid precision for a blob of radius r scales roughly with
   1/(SNR * sqrt(N_pixels)); halving linear resolution roughly doubles centroid
   sigma in output pixels but each output pixel is now 2 sensor pixels, so *world*
   precision degrades by roughly 2x, not 4x. Binning (not skipping) also gains
   ~2x photon collection per output pixel, partially offsetting. Verify
   empirically with the rigid-bar protocol in `docs/ACCURACY_TODO.md` before
   adopting.

2. **ROI windowing once markers are acquired.** The sensor can read out only the
   rows containing markers. Unlike a CPU-side ROI this also shortens the frame
   period (fewer rows x row period). Caveat specific to this rig: your row period
   is 25.75 us at VGA and exposure is counted in row periods, so shrinking VTS
   changes both frame rate *and* max exposure - the documented trap that produced
   "240/480 dark and flashing, 720p fine" (see
   `references/esp32-ov5640-failure-modes.md`). Adjust `0x3A02`/`0x3A14` (AEC max
   exposure) together with VTS - your `camera_set_tracking_subsample()` already
   does exactly this.

3. **Lock AE/AGC for tracking.** Not a speed lever, a *stability* lever: with
   AEC/AGC free-running, the threshold's meaning drifts frame to frame, which
   forces a conservative (low) threshold and therefore more above-threshold
   pixels and more run-merging work. `0x3503` selects manual exposure/gain.
   The sensor cannot threshold or centroid on-chip - no OV5640 register does
   that; all blob work stays on the S3.

**Expected gain.** 4x fewer pixels => detect scales near-linearly (the scan is
bandwidth-bound and linear in bytes), plus proportionally shorter DVP readout.
At VGA->binned-QVGA this is the difference between a 17 ms detect and a ~4 ms one.

**Risk.** Accuracy regression; must be measured, not assumed. Also the repo has
already recorded that a full-field `0x71` 4x-subsample experiment produced *no
DVP framebuffers* on these particular modules in the high-rate JPEG path - the
ordinary-owned QVGA Y8 variant is the one that works. Qualify per-module.

---

## Priority 4 - Algorithmic: ROI tracking and early-exit, which beat SIMD on PSRAM

Ranked by gain-per-risk for *this* workload (a mostly-black frame with a handful
of small bright blobs).

**4a. ROI windowing around last-known markers (CPU side).**
Scan only dilated boxes around the previous frame's centroids, with a full-frame
re-acquire every N frames. At 60 fps a marker moving 2 m/s traverses ~33 px, so a
128x128 window is safe; the previous in-repo analysis reached the same number.
Gain: 2-4x on detect when markers are few (it converts an O(W*H) scan into
O(k * 128^2)). Risk: marker exit between frames; mitigate with dilation
proportional to measured inter-frame velocity plus a mandatory full re-scan
cadence. This is what commercial systems do in spirit - OptiTrack's "Object mode"
performs on-camera detection of centroid, size and roundness and ships only 2D
object metrics, explicitly "the smallest CPU footprint, resulting in the lowest
processing latency": <https://docs.optitrack.com/motive/camera-video-types>

**4b. Keep the run-length single-pass CCL you already have.** Your detector is
already run-based (`run_desc_t {x0, x1, label}`, previous/current row arrays,
8-connectivity merge). That is the right family: Lacassagne et al. show run-based
labeling (LSL) is "intrinsically more efficient than all pixel-based algorithms"
because feature computation happens per-run rather than per-pixel
(<https://inria.hal.science/hal-01243310/file/ICIP15.pdf>). Do not replace it.

**4c. Early-exit on dark rows is already SIMD-accelerated - extend its reach.**
`centroid_pie_skip_dark16` (in `centroid_pie.S`) already skips 16-byte all-dark
blocks using `ee.vld.128.ip` / `ee.vcmp.lt.s8` / `ee.vmulas.s8.accx`. On a frame
that is 99% dark this is the dominant path, which is why algorithm 3 is 3.6x
faster than scalar (13.9 ms -> 3.9 ms QVGA, measured in-repo). The remaining
inefficiency is that it processes 16 bytes per iteration with an accumulator
readout and two `nop`s for the ACCX hazard. Unrolling to 32 or 64 bytes per
ACCX read (accumulate several compares before `rur.ACCX_0`) would cut the
per-block overhead. Expected 1.2-1.5x on the skip path - **but only once the
data is in internal RAM** (Priority 1), because at 58 MB/s from PSRAM the loop
is stalled on loads regardless (see the memorycopy benchmark: PIE 128-bit
PSRAM->IRAM = 58.13 MB/s, identical to a scalar 32-bit loop).

Caveat on the S3 PIE compare instructions: `EE.VCMP.GT`/`EE.VCMP.LT` have
reported semantics surprises versus a naive signed/unsigned reading
(<https://github.com/espressif/esp-idf/issues/13851>) - your XOR-0x80 sign-flip
trick is the correct workaround and should be kept. The S3's PIE set is minimal:
no shift-right-logical, no 8/16-bit shifts, no widening add/multiply, no
unaligned load/store, 16-byte alignment strongly preferred
(<https://bitbanksoftware.blogspot.com/2024/01/surprise-esp32-s3-has-few-simd.html>).
Your code's alignment guard (`((uintptr_t)row & 15) == 0`) is exactly right.

**4d. Integer-only centroid math - already done.** The detector accumulates
int64 sums for x, y, xx. Keep it; ESP-IDF's speed guide explicitly recommends
avoiding float even though the S3 has an FPU
(<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/performance/speed.html>).
The only division should be the final sum/area per marker.

**4e. Coarse-to-fine decimated pre-pass.** Scan every 4th row to find candidate
bands, then full-scan only those bands. For sparse IR markers this is a 4x
reduction on the dark majority. Accuracy cost: zero for blobs taller than 4 px,
total miss for blobs smaller than that - so it is gated on marker apparent size
and therefore on lens/distance. Lower priority than 4a because ROI tracking gets
the same win with a stronger correctness argument.

**What esp-dsp and esp-nn actually offer here: almost nothing directly.**
I checked the full esp-dsp API surface. Its optimized image functions are
`dspi_dotprod_{s8,u8,s16,u16,f32}[_off]_{ansi,aes3,arp4}` - 2D dot product with a
filter kernel, i.e. convolution. There is no threshold, no min/max, no
compare-and-pack, no labeling, no run extraction
(<https://docs.espressif.com/projects/esp-dsp/en/latest/esp-dsp-apis.html>).
The published aes3 (S3 assembly) speedups for the 8-bit image kernels are real
and large - `dspi_dotprod_s8/u8` on 64x64 goes 37962 -> 689 cycles (55x) - which
tells you what the PIE unit can do on internal RAM, but none of those functions
do what a thresholding blob detector needs
(<https://docs.espressif.com/projects/esp-dsp/en/latest/esp-dsp-benchmarks.html>).
esp-nn is similar: its optimized s8 kernels (max pool 7.8x, elementwise_add
3.78x, convolution up to 14.24x on S3) are neural-network primitives, not
labeling primitives (<https://github.com/espressif/esp-nn>). ESP-DL adds
`dl::image` resize/crop/warp-affine helpers which could replace a hand-written
decimation pre-pass, but nothing for connected components
(<https://docs.espressif.com/projects/esp-dl/en/latest/introduction/esp_dl_project.html>).

**Verdict: write your own PIE kernels (you already have), do not adopt esp-dsp
for this.** Its value here is as reference assembly for PIE idioms.

---

## Priority 5 - Config-level memory tuning (cheap, do these while building the above)

Your current `sdkconfig` (from `build-perf`):

```
CONFIG_SPIRAM_MODE_OCT=y                     CONFIG_SPIRAM_SPEED=80
CONFIG_ESP32S3_DATA_CACHE_32KB=y             CONFIG_ESP32S3_DATA_CACHE_LINE_SIZE=32
CONFIG_ESP32S3_INSTRUCTION_CACHE_16KB=y      CONFIG_ESP32S3_INSTRUCTION_CACHE_LINE_SIZE=32
CONFIG_ESPTOOLPY_FLASHMODE=dio               CONFIG_ESPTOOLPY_FLASHFREQ=80m
CONFIG_COMPILER_OPTIMIZATION_PERF=y          CONFIG_CAMERA_CORE0=y
```

**5a. Data cache 32 KB -> 64 KB, line 32 B -> 64 B.**
`CONFIG_ESP32S3_DATA_CACHE_64KB` + `CONFIG_ESP32S3_DATA_CACHE_LINE_64B`.
ESP-IDF's speed guide names exactly these two knobs as the S3 speed lever
(<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/performance/speed.html>).
For a linear streaming scan over PSRAM, a 64-byte line halves the number of
cache-fill transactions per byte, and the S3's physical PSRAM cache line is
64 bytes anyway
(<https://github.com/project-x51/esp32-s3-memorycopy/issues/2>). Expected: a few
percent to ~15% on the PSRAM-sourced scan; costs ~32 KB of internal RAM, which
directly competes with the internal workspace Priority 1 needs. Measure both.
**Honest uncertainty: I found no published S3 benchmark isolating 32B vs 64B
line on a streaming byte scan. Treat as an A/B experiment, not a known win.**

**5b. Flash DIO -> QIO at 80 MHz.** You are on `dio`. ESP-IDF: QIO/QOUT "almost
double the speed at which code is loaded or executed from flash compared to the
default DIO mode". This does not touch PSRAM bandwidth, but it does reduce
i-cache miss cost for the detector's inner loops and for Wi-Fi/lwIP code paths
that contend with them. Requires that the module's flash and routing support
quad I/O - verify before shipping. Same source as 5a.

**5c. PSRAM 80 MHz -> 120 MHz: probably not, and here is why.**
ESP-IDF states plainly that 120 MHz octal PSRAM improves bandwidth, but it is an
experimental feature behind `CONFIG_IDF_EXPERIMENTAL_FEATURES`, and the
documented risk is severe: "If your chip powers on at a certain temperature,
then after the temperature increases or decreases over 20 celsius degree, the
accesses to/from PSRAM/flash will crash randomly."
(<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/flash_psram_config.html>)
There is a mitigation - `CONFIG_SPIRAM_TIMING_TUNING_POINT_VIA_TEMPERATURE_SENSOR`
runs a task that re-calibrates the PSRAM phase point against the temperature
sensor - but it adds a background task and does not eliminate the class of fault.
Also note the F8R8/F4R8 constraint tables: 120 MHz PSRAM (group A) requires the
flash to also be in group A (120 MHz), so this is not an isolated change.
For a battery-adjacent, enclosure-mounted mocap node that must run for a whole
capture session, an intermittent temperature-dependent PSRAM fault is a worse
outcome than 10 fewer fps. **Recommendation: do Priority 1 instead, which removes
the PSRAM read from the hot path entirely and makes PSRAM speed nearly
irrelevant.** If you do try 120 MHz, treat it as a lab-only experiment with the
temperature-tuning option enabled and a thermal soak test.

**5d. Do NOT enable XiP-from-PSRAM for this workload.**
`CONFIG_SPIRAM_FETCH_INSTRUCTIONS` / `CONFIG_SPIRAM_RODATA` move code and rodata
into PSRAM. That is a win for flash-operation latency but it puts instruction
fetches onto the same MSPI bus that your frame data is saturating. Keep it off
(it currently is).
Source: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/external-ram.html>

**5e. `CONFIG_CAMERA_DMA_BUFFER_SIZE_MAX` is already at its max (32768).**
The Kconfig range is 8192..32768; larger half-buffers mean fewer EOF interrupts.
Note this interacts with Priority 1: a *larger* half buffer means fewer, bigger
strips (less overlap granularity, less interrupt overhead); a *smaller* one means
finer overlap but more driver-task wakeups. Your existing
`ftmcs_camera_raw_dma_chunk_bytes` hook (7680 / 3840 for QVGA) is the right place
to sweep this. Source:
<https://github.com/espressif/esp32-camera/blob/master/Kconfig>

---

## Priority 6 - Reliability: never let detection starve Wi-Fi

**The priority landscape you are working inside** (ESP-IDF built-in task
priorities, from
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/performance/speed.html>):

| task | prio | core |
|---|---|---|
| Wi-Fi driver | 23 | Core 0 (`CONFIG_ESP_WIFI_TASK_CORE_ID`) |
| esp_timer | 22 | Core 0 |
| esp_event default loop | 20 | Core 0 |
| lwIP TCP/IP | 18 (`ESP_TASK_TCPIP_PRIO`) | unpinned |
| esp32-camera `cam_task` | `configMAX_PRIORITIES - 2` = 23 | Core 0 (`CONFIG_CAMERA_CORE0=y`) |
| app_main | 1 | Core 0 |

**6a. Your camera driver task is at priority 23 on Core 0 - the same priority
and the same core as the Wi-Fi driver.** That is the single most dangerous
configuration detail in the build, and it gets worse under Priority 1 (detection
moves *into* that task). Two options, in order of preference:

- Pin `cam_task` to Core 1 and keep Wi-Fi/lwIP on Core 0. The repo already has
  the mechanism: `esp32-camera-task-placement.patch` adds a weak
  `ftmcs_camera_task_core(config)` hook, and `camera_capture.c` already returns
  core 1 for JPEG and QVGA-grayscale, core 0 otherwise. **Extend that to return
  core 1 for VGA/HD grayscale too**, so tracking never shares a core with the
  Wi-Fi driver. ESP-IDF's lwIP guide gives the same advice: "Configure competing
  tasks to be pinned to a different core, or to run at a lower priority"
  (<https://docs.espressif.com/projects/esp-idf/en/v5.0.4/esp32/api-guides/lwip.html>).
- If a strip-detector must stay on Core 0, drop the detect work to a priority
  strictly below 18 so lwIP always wins.

**6b. Never call `sendto()` from the driver/detect task.** Keep the IRP1 emit in
a separate, lower-priority task fed by a small queue of fixed-size packet
structs. UDP send descends into lwIP; doing it at priority 23 inverts the
intended ordering.

**6c. Task watchdog: subscribe the tracking task explicitly, do not widen the
timeout.** Current config is `CONFIG_ESP_TASK_WDT_TIMEOUT_S=5` with
`ESP_TASK_WDT_PANIC=y` and both idle tasks checked. Use `esp_task_wdt_add(NULL)`
in the tracking task and `esp_task_wdt_reset()` once per frame; a stalled
detector then panics with a useful backtrace instead of silently wedging.
Keep panic-on-timeout: a node that reboots is recoverable over OTA, a node that
silently emits stale centroids corrupts the capture.
Source: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/wdts.html>

**6d. Interrupt watchdog and PSRAM.** ESP-IDF notes the IWDT default timeout is
raised when PSRAM is enabled because "a critical section or interrupt routine
that accesses a large amount of PSRAM takes longer to complete". If you add
IRAM-resident strip processing, keep critical sections short and do not touch
PSRAM from the EOF path. Same source as 6c.

**6e. Heap fragmentation: no per-frame allocations.** Your detector already does
the right thing - `alloc_hot()` uses
`heap_caps_malloc(bytes, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT)` and
`ensure_workspace()` grows the run arrays monotonically and caches `s_row_cap`,
so steady-state allocation count is zero. Preserve that invariant in any strip
path: size the workspace at `centroid_stream_begin()` for the worst case and
never realloc mid-frame. The repo's own failure index records heap exhaustion
presenting as "no sensor detected"
(`references/node-heap-exhaustion.md`), which is what this discipline prevents.
Note also `CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL=16384` - allocations above 16 KB
prefer PSRAM, so any large internal buffer must be requested explicitly with
`MALLOC_CAP_INTERNAL`, as the detector already does.

**6f. Bandwidth sanity.** IRP1 packets are small, but the fleet bandwidth table
in the project skill is the binding constraint for any *image* traffic; tracking
mode is safe here precisely because it sends centroids, not pixels. Do not let a
debug preview run concurrently with a tracking benchmark - it will look like a
detector regression.

---

## Summary table

| # | Change | Where (API/config) | Expected gain | Risk | Source |
|---|---|---|---|---|---|
| 1 | Detect on internal-SRAM DMA strips at `CAM_IN_SUC_EOF_EVENT`, overlapping readout | `cam_hal.c` `cam_task` weak hook (sibling of `ftmcs_camera_raw_dma_chunk_bytes`) + existing `centroid_stream_row()` | Removes 1.3 ms (QVGA) / 5.3 ms (VGA) PSRAM read floor and overlaps the rest; VGA 34.7 -> sensor-limited (est.) | High: detect runs in a prio-23 driver task; overflow instead of frame drop. Gate behind runtime flag, validate on pixels | [cam_hal.c](https://github.com/espressif/esp32-camera/blob/master/driver/cam_hal.c), [memorycopy bench](https://github.com/project-x51/esp32-s3-memorycopy) |
| 2 | Phase-tolerant slot selection + deliberate decimation | `live_track.c` `wait_next_slot()` | Kills the 39.6->18.8 subharmonic cliff; ~2x sustained rate at the tipping point | Low; must keep `capture_us` truthful | [ESP-FAQ camera](https://docs.espressif.com/projects/esp-faq/en/latest/application-solution/camera-application.html) |
| 3 | Binned/subsampled sensor output + AE lock for tracking | OV5640 `0x3814/0x3815`, `0x3821`, `0x3800-0x3814`, `0x3503`, `0x3A02/0x3A14`; `camera_set_tracking_subsample()` | 4x fewer pixels => ~4x detect and shorter readout | Medium: centroid precision ~2x worse in world units; module-specific DVP failures seen with 0x71 full-field | [OV5640 datasheet](https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf) |
| 4 | ROI window around last centroids, full re-scan every N frames | `centroid_detector.c` | 2-4x detect with few markers | Medium: marker escape; needs dilation + re-acquire | [OptiTrack Object mode](https://docs.optitrack.com/motive/camera-video-types) |
| 5 | Unroll the PIE dark-skip kernel (more bytes per ACCX read) | `centroid_pie.S` | 1.2-1.5x on the skip path, **only after change #1** | Low-medium; ACCX hazard + VCMP semantics | [S3 SIMD writeup](https://bitbanksoftware.blogspot.com/2024/01/surprise-esp32-s3-has-few-simd.html), [VCMP issue](https://github.com/espressif/esp-idf/issues/13851) |
| 6 | Move `cam_task` off Core 0 for all grayscale modes | `ftmcs_camera_task_core()` in `camera_capture.c` | Prevents Wi-Fi starvation (both at prio 23 on Core 0 today) | Low | [Task priorities](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/performance/speed.html) |
| 7 | Data cache 64 KB + 64 B line; flash DIO -> QIO | `CONFIG_ESP32S3_DATA_CACHE_64KB`, `..._LINE_64B`, `CONFIG_ESPTOOLPY_FLASHMODE=qio` | A few % to ~15% (unverified for this workload); QIO ~2x code fetch | Low; costs 32 KB internal RAM, QIO needs hardware support | [Speed optimization](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/performance/speed.html) |
| 8 | Subscribe tracking task to TWDT; keep panic-on-timeout | `esp_task_wdt_add()` / `esp_task_wdt_reset()` | Turns silent wedges into recoverable reboots with backtraces | Low | [Watchdogs](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/wdts.html) |
| 9 | PSRAM 120 MHz | `CONFIG_SPIRAM_SPEED_120M` (experimental) | Higher bandwidth (unquantified by Espressif) | **High - random crashes after >20 C temperature swing; flash must also move to 120 MHz** | [Flash/PSRAM config](https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/flash_psram_config.html) |

## What I checked and ruled out

- **esp-dsp for thresholding/labeling.** Its only optimized image kernels are
  `dspi_dotprod_*` (2D convolution). No threshold, min/max, compare-pack, or
  labeling primitives exist. The published S3 aes3 speedups are impressive
  (`dspi_dotprod_s8/u8` 64x64: 37962 -> 689 cycles) but inapplicable.
  <https://docs.espressif.com/projects/esp-dsp/en/latest/esp-dsp-apis.html> /
  <https://docs.espressif.com/projects/esp-dsp/en/latest/esp-dsp-benchmarks.html>
- **esp-nn.** Quantized NN kernels (max pool 7.8x, conv up to 14.24x on S3).
  Nothing for connected components. <https://github.com/espressif/esp-nn>
- **ESP-DL.** `dl::image` offers resize/crop/warp-affine and a preprocessing
  pipeline - usable for a decimation pre-pass, not for blob labeling.
  <https://docs.espressif.com/projects/esp-dl/en/latest/introduction/esp_dl_project.html>
- **Per-line callbacks in stock esp32-camera.** There is no public per-line or
  partial-frame callback API. The only seam is the `CAM_IN_SUC_EOF_EVENT`
  half-buffer handling inside `cam_task`, which this repo already patches - hence
  Priority 1 being a patch rather than an API call.
- **Two consumers of `esp_camera_fb_get()`.** Single FreeRTOS queue; two
  consumers compete nondeterministically and break "latest" semantics. Already
  rejected in the prior in-repo analysis; confirmed by the driver source.
- **`fb_count` / grab-mode tuning.** Already falsified on this rig (2 vs 3 vs 4,
  GRAB_LATEST vs GRAB_WHEN_EMPTY all flat).

## Suggested experiment order

1. Move `cam_task` to Core 1 for all grayscale modes (#6) - isolate the Wi-Fi
   interaction before measuring anything else.
2. Fix the cadence collapse (#2) - this changes the *shape* of every subsequent
   measurement and is low-risk.
3. Prototype strip detection (#1) behind a runtime flag; A/B against the
   full-frame path in one build. Qualify on pixels (test pattern, std/max/byte
   size), then on `window_fps` + zero sequence gaps.
4. Only then sweep cache/flash config (#7) and the PIE unroll (#5), since both
   are only measurable once the PSRAM read is off the critical path.
5. ROI tracking (#4) and sensor binning (#3) last, because both trade accuracy
   and need the rigid-bar protocol from `docs/ACCURACY_TODO.md` to qualify.

Measurement discipline for all of the above, from this project's own scar
tissue: validate camera changes on **pixels**, never on FPS or marker counts;
`markers` in `cam stats` is cumulative and a total near 31x frames means the
detector saturated `IRP1_MAX_MARKERS` and truncated; reboot the node before each
trial because volatile sensor knobs persist across camera restarts and poison
A/B comparisons.
