# ESP32-S3 + OV5640 synchronized JPEG/UDP streaming — optimization research

Scope: raise sustainable **synchronized** frame rate and reliability of 4 camera nodes
streaming fragmented JPEG over UDP to a Rust server. Targeted changes to a working
system, not a rewrite.

Baseline measured today: QVGA 320x240, JPEG quality 20, **10 fps, 80/80 slots, 100% yield**,
inter-camera capture spread median 51 us / p95 388 us, median frame 2.7–3.0 kB.

---

## 0. Headline conclusion — read this first

**Wi-Fi is not your bottleneck, and neither is the JPEG size. The sensor frame period is.**

Two numbers from your own tree prove it.

**(a) Airtime is nearly idle.** At 3.0 kB/frame each frame is 3 datagrams of 1200 B
(`SCF1_DATAGRAM_LEN` = 1200, `SCF1_HEADER_LEN` = 40, so 1160 B payload,
`main/camera_udp.h`). Four nodes at 30 fps offer:

| frame size | cadence | dgrams/frame | pps (4 nodes) | offered load | % of 30 Mbit/s "air in lab" UDP TX |
|---|---|---|---|---|---|
| 3.0 kB | 10 fps | 3 | 120 | 1.15 Mbit/s | 4 % |
| 3.0 kB | 25 fps | 3 | 300 | 2.88 Mbit/s | 10 % |
| 3.0 kB | 30 fps | 3 | 360 | 3.46 Mbit/s | 12 % |
| 2.0 kB | 30 fps | 2 | 240 | 2.30 Mbit/s | 8 % |

Espressif's own ESP32-S3 figure is 30 Mbit/s UDP TX *over the air in a lab* (98 Mbit/s
shielded). You are at ~4 % of that today and would be at ~12 % at 30 fps.
Source: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/wifi-performance-and-power-save.html>

**(b) The sensor ceiling matches your measurements exactly.** OV5640 frame rate is

```
fps = SYSCLK / (HTS * VTS)
```

Your high-rate profile programs `0x3036=0x60` (multiplier 96), `0x3035=0x14` (sys_div 1),
`0x3824=0x02`, giving VCO 960 MHz → **SYSCLK 96 MHz**, and sets HTS/VTS via
`set_res_raw(..., 1896, 984, ...)` (`main/camera_capture.c` ~line 1630).

```
96e6 / (1896 * 984) = 51.5 fps
```

Your own code comment at that line records *"~51.5 centroid frames/s"* measured. **The model
reproduces the measurement to three significant figures.** That means you can now compute
headroom instead of guessing at it — every prediction below uses this validated model.

And `configure_udp_sensor()` (`main/sync_capture.c`) deliberately programs the sensor at
**2.5x the requested cadence** to keep the trigger off an integer phase ratio. So:

```
max sustainable cadence = 51.5 / 2.5 = 20.6 fps
```

That is the cliff. It is not Wi-Fi, not PSRAM, not JPEG — it is `HTS * VTS` at the current
SYSCLK, divided by the 2.5x headroom rule your sync design requires. Everything in the
priority list below is ordered by how directly it moves that number.

---

## 1. Prioritized recommendations

### P1 — Cut VTS and HTS in the high-rate QVGA profile (the single biggest win)

**What:** shrink the timing envelope written by `set_res_raw()` in
`camera_enable_high_rate_stream()`. You currently pass `total_x=1896, total_y=984` while
outputting only 320x240 from a 2x2-binned full field. Those totals are inherited from
esp32-camera's stock 5 MP envelope and are far larger than a QVGA readout needs.

**Where:** `firmware/ftm_clocksync/main/camera_capture.c`, the `s->set_res_raw(s, 0, 4,
2623, 1947, 16, 6, 1896, 984, 320, 240, true, true)` call. HTS = OV5640 `0x380c/0x380d`
(`X_TOTAL_SIZE`), VTS = `0x380e/0x380f` (`Y_TOTAL_SIZE`).

**Expected gain**, all at unchanged SYSCLK 96 MHz and unchanged field of view:

| HTS | VTS | sensor fps | max cadence @2.5x | vs today |
|---|---|---|---|---|
| 1896 | 984 | 51.5 | 20.6 | current |
| 1896 | 800 | 63.3 | 25.3 | +23 % |
| 1556 | 984 | 62.7 | 25.1 | +22 % |
| 1556 | 800 | **77.1** | **30.8** | **+50 %** |
| 1556 | 700 | 88.1 | 35.3 | +71 % |

The 1556 figure is not invented — it is the envelope the maintained Zephyr OV5640 driver
uses for binned-and-scaled QVGA DVP output, and your own comment block at the native-Y8
path already cites "Zephyr's maintained OV5640 DVP QVGA geometry: 1556x1000". You have
already validated that envelope on the Y8 path; this recommendation is to bring it to the
JPEG path.

**Risk — the hard constraint, do not skip:** exposure is expressed in *rows* and must stay
**below VTS**, else AEC clips and the image goes dark. Row time = HTS/SYSCLK.

| HTS | row time | VTS | max exposure |
|---|---|---|---|
| 1896 | 19.75 us | 984 | 19.4 ms |
| 1556 | 16.21 us | 800 | 13.0 ms |

Your firmware already clamps against `0x380e` in `camera_set_exposure_rows()`
(`camera_capture.c` ~line 1157), so the guard exists — but for IR mocap with a short
strobe you are nowhere near 13 ms anyway. Lower VTS also reduces the vertical blanking
used by BLC averaging (`0x4004=0x20`, 32 lines); keep 32 lines if VTS >= ~700.
Cutting HTS too far starves the JPEG FIFO drain and produces truncated frames — step
1896 → 1556 first, measure, then try VTS.

**Source:** OV5640 datasheet §4.2 image windowing / timing registers 0x3800–0x3815 —
<https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf>;
binning + custom HTS/VTS for higher frame rates —
<https://community.nxp.com/t5/i-MX-Processors/ov5640-VTS-HTS/m-p/613253>

---

### P2 — You are running PCLK 48 MHz against a documented 40 MHz ceiling

**What:** this is a *reliability* finding, and it likely explains your existing instability.
With SYSCLK 96 MHz and `0x3824=0x02` (pclk_div 2), PCLK = **48 MHz**. Espressif documents
the ESP32-S3 DVP/LCD_CAM upper limit as **40 MHz**.

> "For ESP32, the upper limit of PCLK is 8 MHz. For ESP32-S2, the upper limit of PCLK is
> 32 MHz. **For ESP32-S3, the upper limit of PCLK is 40 MHz.**"

Your code comments independently corroborate the symptom from the other side: `0x3036`
values of `0x68` and `0x70` *"initially ran faster but then lost frames and aborted the
control connection"*, and pclk ratio 1 *"caused severe Wi-Fi packet loss"*. That is exactly
what out-of-spec PCLK looks like — it works until the bus, cache contention or temperature
shifts slightly.

**Where:** `0x3824` (`PCLK_DIV` / `pclk_div` arg to `set_pll`), `camera_capture.c`.

**Expected gain:** no fps gain — a *stability* gain. Combined with P1 it is free:
at HTS 1556 / VTS 800 with `0x3824=0x03` (PCLK 32 MHz, in spec), you still get
`SYSCLK/(HTS*VTS)` = 77 fps because frame rate depends on SYSCLK and the timing
envelope, **not** on the DVP output divider. You can be both in-spec and faster.

**Risk:** if the JPEG FIFO cannot drain at the lower PCLK within the line time you get
FIFO overflow (`cam_hal: FB-OVF`). Watch for that log. Mitigation is to raise HTS slightly.

**Source:** <https://docs.espressif.com/projects/esp-faq/en/latest/application-solution/camera-application.html>
("Is a higher PCLK always better for the camera?")

---

### P3 — Reconsider the fixed 2.5x sensor-headroom multiplier

**What:** `configure_udp_sensor()` multiplies the requested cadence by 2.5 and clamps to
120. This is a *good* design — your comments document the failure it fixes (requested 30
→ achieved 15.9, exactly half, because the trigger landed on an integer phase ratio). But
2.5x means you are throwing away 60 % of the sensor's frame capacity to guarantee phase
margin.

Since triggering is FREX-based (`0x3B00`–`0x3B08`, `camera_frex_sync.c`), the sensor does
not actually need to free-run at 2.5x the cadence — it needs to be *ready* when FREX
fires. The 2.5x rule is compensating for a beat between a free-running sensor and an
external trigger.

**Where:** `firmware/ftm_clocksync/main/sync_capture.c`, `sensor_rate = (cadence_fps * 5U) / 2U`.

**Expected gain:** if a 1.5x ratio proves phase-stable with FREX, max cadence at the P1
envelope rises from 30.8 to **51 fps** at the same sensor timing. If it does not, you
lose nothing by testing.

**Risk:** highest-uncertainty item in this report. Your measurements show real, repeatable
subharmonic collapse when the ratio approaches an integer, and the x.5 choice is
deliberately the furthest point from one. Test 1.5x (also x.5) before 2.0x — never test
2.0x, it is an integer. Treat this as an experiment with a known-good rollback, not a
config change. Honest position: **I cannot predict from sources whether FREX removes the
beat; your rig is the only authority.**

**Source:** OV5640 FREX/strobe registers, datasheet §4 —
<https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf>;
FREX mode practical notes — <https://forums.openmv.io/t/ov5640-frex-mode/1713>


---

### P4 — Enable `CONFIG_LWIP_IRAM_OPTIMIZATION` (cheap, safe, one line)

**What:** your `sdkconfig` has `# CONFIG_LWIP_IRAM_OPTIMIZATION is not set`. Espressif's
tuning table enables it for both the "Iperf" and PSRAM "Iperf" ranks. It moves hot lwIP
send/receive paths into IRAM so they do not stall on flash/PSRAM cache misses.

**Where:** `firmware/ftm_clocksync/sdkconfig.defaults` → `CONFIG_LWIP_IRAM_OPTIMIZATION=y`.

**Expected gain:** lower and less jittery `sendto()` latency. Espressif's PSRAM 8-line table
shows UDP TX 82.2 → 104.7 Mbit/s between Default and Iperf ranks, though that rank
difference bundles several settings, so attribute only part of it here. For you the value
is **reduced tail latency / fewer stalled fragments**, not raw bandwidth you do not need.

**Risk:** consumes IRAM. If the build overflows IRAM it fails loudly at link time, so the
failure mode is safe and immediate.

**Source:** <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/wifi-performance-and-power-save.html>

---

### P5 — Raise `CONFIG_LWIP_UDP_RECVMBOX_SIZE` from 6 to 16

**What:** you run `CONFIG_LWIP_UDP_RECVMBOX_SIZE=6`. Every Espressif PSRAM rank —
including "Minimum" — specifies **16**.

**Where:** `sdkconfig.defaults`.

**Expected gain:** this is the RX mailbox, so it protects your *control plane* (command
server, FTM exchanges, discovery) from being dropped during video bursts, rather than
speeding up TX. Given your history of "control connection aborted" events under load, this
is a reliability fix.

**Risk:** negligible; a few hundred bytes of RAM.

**Source:** same tuning tables as P4 (all four PSRAM ranks list `LWIP_UDP_RECVMBOX_SIZE` 16).

---

### P6 — Understand your TX buffer config before changing it (and do not "fix" what is right)

**What:** you have `CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER=y` with `..._NUM=128`, and
`CONFIG_SPIRAM_TRY_ALLOCATE_WIFI_LWIP` unset. Espressif's PSRAM guidance says:

> "In this mode, the `CONFIG_ESP_WIFI_TX_BUFFER` is **forced to be static**."
> "Since the TX buffer must be a DMA buffer, when PSRAM is enabled, the TX buffer must be static."

So with PSRAM on, IDF may already be coercing your TX buffers to static regardless of the
Kconfig symbol, and `DYNAMIC_TX_BUFFER_NUM=128` may be inert. **Verify what is actually
active before touching it** — check for `CONFIG_ESP_WIFI_STATIC_TX_BUFFER_NUM` in the
generated config (it is currently absent from your `sdkconfig`, which is itself a signal).

If static TX buffers are in force, the relevant knob is
`CONFIG_ESP_WIFI_STATIC_TX_BUFFER_NUM`, which Espressif's PSRAM Iperf/Default ranks both
set to **32**.

**Expected gain:** this is the classic cure for `esp_wifi_internal_tx` / "send buffer
exhausted" drops. At your actual offered load (~12 % of capacity at 30 fps) you should not
be hitting exhaustion at all — if you are, suspect P2 (out-of-spec PCLK destabilising the
whole system) rather than genuine buffer starvation.

**Risk:** static buffers are allocated once at `esp_wifi_init()` and permanently consume
internal DMA-capable RAM (1.6 kB each; 32 buffers ≈ 51 kB). Over-allocating can starve
camera framebuffer / PSRAM DMA descriptors.

**Source:** <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/wifi-performance-and-power-save.html>
("Using PSRAM" section)

---

### P7 — Airtime with 4 nodes: fix the pacer, not the bandwidth

**What:** your per-node pacer defaults to `s_pacing_bytes_per_second = 1000000` (1 MB/s)
with `s_pacing_burst = 4` (`main/camera_udp.c`). Four nodes × 1 MB/s = 32 Mbit/s of
*permitted* offered load, which is at or above the realistic ~30 Mbit/s over-air ESP32-S3
UDP TX figure — and that figure is for **one** station with the whole channel.

The real constraint with 4 nodes on one AP is **airtime contention, not per-node
bandwidth**: 802.11 is CSMA/CA, so all four share one channel and each backs off against
the others. Their aggregate ceiling is roughly the single-node figure, not 4x it.

**Where:** `main/camera_udp.c` pacer; `wifi_setup.c` already correctly sets
`WIFI_BW_HT20` and `esp_wifi_set_ps(WIFI_PS_NONE)` — both right, keep them.

**Recommendation:** lower the per-node pace to ~1/4 of the aggregate you actually intend
(e.g. 600–750 kB/s each for a ~20 Mbit/s aggregate ceiling), so no single node can
monopolise airtime during a burst and starve the others' *synchronized* slot. Since all
four fire simultaneously by design, the instantaneous burst is 4x correlated — this is the
one place where your synchronization actively works against you on the network.

**Expected gain:** fewer correlated collisions at the trigger instant; lower p95/max
inter-camera spread (your 39 ms outlier is plausibly exactly this).

**Risk:** pacing too aggressively delays frame completion and can trip the 500 ms stale
check in `send_jpeg_now()`.

**Note on `WIFI_PS_NONE`:** keep it. Power save adds latency and would wreck your timing.

**Sources:** throughput figure —
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/wifi-performance-and-power-save.html>;
HT20/40 and AMPDU behaviour —
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/wifi-mac-protocols.html>

---

### P8 — Reduce airtime per frame (only if P1–P3 land and you still need room)

Ordered by payoff-to-risk. Note these mostly buy you *nothing* right now given you are at
4–12 % channel utilisation — they matter only at 40+ fps or if you add nodes.

1. **JPEG quality.** You run quality 20 (`s_tuning.jpeg_quality = 20`; lower = better
   quality on OV series). Raising the number toward 25–30 shrinks frames roughly linearly
   in the 2–4 kB range. For IR blob/centroid work the compression artefacts that matter
   are the ones that move the *centroid*, which are minor at these sizes. **Cheapest
   knob, already exposed at runtime** via `camera_set_jpeg_quality()`.
2. **Grayscale.** Your IR mocap payload is luminance-only; `SCF1_FLAG_Y8` already exists
   and the Y8 path is implemented. JPEG already discards most chroma at 4:2:0, so the
   airtime win is smaller than it looks — but it removes the chroma ISP stages
   (`0x5001` etc.) from the sensor pipeline, which is latency you do get back.
3. **ROI / windowing.** Cropping via `0x3800`–`0x3807` reduces both airtime *and* row
   count (hence VTS, hence frame time) — this is the one technique that helps bandwidth
   and frame rate simultaneously. Your code already does this above 50 fps (centred
   640x480 raw ROI) and correctly warns it is a genuine FOV loss, which for mocap means
   losing markers at the edge of the volume. **Only do this if the capture volume
   tolerates it — for mocap, usually it does not.**
4. **Changed-region / delta transmission.** Do not. It breaks the fixed-size,
   loss-tolerant fragment model, adds inter-frame state dependency to a lossy UDP
   transport with no retransmit, and a dropped reference frame corrupts everything
   downstream. Not worth it at 12 % utilisation.

**Source:** esp32-camera README on JPEG vs raw sizing and `fb_count` semantics —
<https://github.com/espressif/esp32-camera>


---

### P9 — Brownout (`reset_reason=9`) during camera init

**What:** `ESP_RST_BROWNOUT` = 9. Your `recovery.c` already treats it as a safe-boot
trigger, which is correct handling — but handling is not prevention. The cause is inrush:
`esp_camera_init()` starts XCLK, powers the sensor analog blocks and allocates PSRAM
framebuffers while Wi-Fi TX is also drawing peak current. Your `sdkconfig` has
`CONFIG_ESP_BROWNOUT_DET_LVL_SEL_7` — **level 7 is the highest/most sensitive threshold**,
so you trip earliest.

**Where / what to do, in order of preference:**

1. **Hardware (the real fix):** bulk capacitance across 3V3/GND at the module —
   10 uF minimum, 100–470 uF electrolytic preferred, plus 0.1 uF ceramic close to the pins.
   Camera modules are notorious for this. Also check the USB cable and regulator: thin
   cables cause exactly this failure on ESP32-CAM class hardware.
2. **Sequence the load:** stagger Wi-Fi bring-up and camera init rather than doing both
   during boot, and keep `esp_wifi_set_max_tx_power()` low until after `esp_camera_init()`
   returns. You already have `CONFIG_FTMCS_WIFI_BOOT_TX_POWER=52` (13 dBm, reduced from
   the 20 dBm max) and a `phy_reduce_after_brownout` counter in `camera_cmd.c` — that is
   the right instinct, already half-built.
3. **Do NOT simply disable the brownout detector.** It is protecting you from flash
   corruption during undervoltage. Lowering the threshold (level 7 → 4/5) is defensible
   *after* the capacitors are in; disabling it outright converts a clean reset into
   silent flash corruption.

**Expected gain:** eliminates a whole class of reset, which for a 4-node synchronized rig
means eliminating the resync storm that follows one node rebooting.

**Risk:** lowering the detector threshold without fixing supply quality trades visible
resets for invisible corruption.

**Sources:** <https://arduino.stackexchange.com/questions/76690/esp32-brownout-detector-was-triggered-upon-wifi-begin>;
ESP-IDF brownout API —
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/system/misc_system_api.html>

---

### P10 — PSRAM allocation failures and framebuffer count

**What:** you run octal PSRAM at 80 MHz (`CONFIG_SPIRAM_MODE_OCT`, `CONFIG_SPIRAM_SPEED_80M`)
— already the correct maximum; esp32-camera's install guide explicitly says to set flash
and PSRAM to 80 MHz. `CONFIG_CAMERA_PSRAM_DMA` is **not set** in your config, and
`CONFIG_CAMERA_DMA_BUFFER_SIZE_MAX=32768`.

**Where:** `sdkconfig`; `cfg.fb_count` in `camera_capture.c` (QVGA JPEG currently 4).

**Notes and cautions:**

- esp32-camera warns that 2+ framebuffers is for **JPEG only** — your
  `FTMCS_TRACKING_CONTINUOUS_Y8` Kconfig help text already records this correctly and
  keeps continuous Y8 off by default. Good; leave it off.
- `grab_mode`: you use `CAMERA_GRAB_LATEST` for sync mode. That is right for a
  *triggered* rig — `CAMERA_GRAB_WHEN_EMPTY` would hand you a stale queued frame and
  silently break the trigger-to-frame correspondence that your whole sync design depends
  on. **Do not switch this to chase fps.**
- More framebuffers do not raise the *synchronized* rate; they only absorb jitter between
  capture and send. Beyond 3–4 at QVGA you are spending PSRAM for nothing.
- `CONFIG_CAMERA_PSRAM_DMA` can be toggled at runtime with `esp_camera_set_psram_mode()`
  if you want to A/B it without a rebuild.

**Expected gain:** none directly on fps; prevents init-time allocation failure and
`FB-OVF` under load.

**Source:** <https://github.com/espressif/esp32-camera> ("Important to Remember")

---

### P11 — Wi-Fi disconnect / reconnect storms

**What:** four nodes reconnecting simultaneously against a Windows ICS SoftAP is a
thundering herd, and Windows ICS is a weak AP: no QoS tuning, limited association
handling, and it is HT20-only in practice.

**Recommendations:**

- **Randomized reconnect backoff per node** (seed from `node_config_get_id()`), so four
  nodes never retry in lockstep. This is the highest-value item here and is a few lines.
- `CONFIG_ESP_WIFI_NVS_ENABLED=y` is currently set. For a fixed-config rig, `WIFI_STORAGE_RAM`
  via `esp_wifi_set_storage(WIFI_STORAGE_RAM)` avoids an NVS write on every Wi-Fi config
  change — marginally faster reconnect and, more importantly, **less flash wear** across
  thousands of reconnect cycles.
- Consider moving off Windows ICS entirely to a dedicated AP on a **clean, manually
  chosen 2.4 GHz channel** (1/6/11), or to 5 GHz if the modules support it. The ESP32-S3
  is 2.4 GHz only, so pick the quietest of 1/6/11 by survey. This is likely worth more for
  p95 latency than any firmware change in this document.
- Keep `WIFI_BW_HT20`. HT40 on 2.4 GHz doubles your collision surface for no useful gain
  at 12 % utilisation and is widely unreliable in crowded bands.

**Expected gain:** removes correlated multi-node dropout; directly targets your 39 ms
max-spread outlier.

**Sources:** <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-guides/wifi-driver/station-scenarios.html>;
<https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/network/esp_wifi.html>

---

## 2. Answers to the specific questions asked

**What actually limits FPS at QVGA?** The sensor timing envelope `HTS*VTS` at the
programmed SYSCLK, divided by your 2.5x trigger-headroom rule. Concretely
`96e6/(1896*984)/2.5 = 20.6 fps`. Not Wi-Fi (4–12 % utilised), not JPEG encode, not PSRAM.

**XCLK:** yours is pinned at 20 MHz and `Kconfig.projbuild` enforces `range 20 20`. That is
a sound decision and I would not change it — the OV5640 PLL register tiers in
esp32-camera's `set_framesize()` are hardcoded per-XCLK, so changing XCLK silently
re-scales every downstream clock. The OV5640 accepts 6–27 MHz input.

**PCLK:** ESP32-S3 documented ceiling **40 MHz**; you are at 48 MHz. See P2.

**Stock driver behaviour worth knowing:** esp32-camera's `set_framesize()` targets only
~10–11 MHz PCLK for JPEG (`sys_mul` 160/180/200 → PCLK 10.0/11.25/12.5 MHz), i.e. roughly
22 fps at QVGA with the stock 2060x984 envelope. Your firmware already overrides this,
which is why you are ahead of stock — the remaining gain is in the envelope, not the PLL.

**fb_count / grab_mode:** covered in P10. Current settings are correct for a triggered rig;
do not change `CAMERA_GRAB_LATEST`.

**Theoretical max for OV5640 at 320x240:** the datasheet advertises **QVGA 120 fps** as a
maximum image transfer rate. That is a sensor-silicon figure assuming an interface that can
absorb it; you will not reach it through an 8-bit DVP into an ESP32-S3 at a 40 MHz PCLK
ceiling with JPEG encode in the path. A realistic well-tuned target for your rig is
**75–90 fps sensor / 30–35 fps synchronized cadence**, per the P1 table.
Source: <https://cdn.sparkfun.com/datasheets/Sensors/LightImaging/OV5640_datasheet.pdf>

**Realistic sustained UDP TX per node:** Espressif measures 30 Mbit/s over the air in a
lab, 98 Mbit/s shielded, single station. With 4 nodes sharing one AP, treat ~20–30 Mbit/s
as the **aggregate** ceiling, not per-node — CSMA/CA means they divide airtime, not
multiply it. Your current need is ~3.5 Mbit/s aggregate at 30 fps.

---

## 3. Suggested experiment order

Each step is independently reversible; measure slot yield, p95 spread and frame size after
each. Do not batch them — you will not know which one moved the number.

1. **P2 first** (`0x3824=0x03`, PCLK 48→32 MHz, in spec). Expect *no* fps change. If
   stability improves, you have confirmed the out-of-spec PCLK was a real problem.
2. **P1 step A**: HTS 1896 → 1556. Predicted 51.5 → 62.7 fps sensor, cadence 20.6 → 25.1.
3. **P1 step B**: VTS 984 → 800. Predicted 77.1 fps sensor, cadence ~30.8. Re-check exposure
   headroom (13.0 ms) against your strobe width.
4. **P4 + P5** (two sdkconfig lines). Measure p95 spread, not fps.
5. **P7** pacer retune, now that frames arrive faster.
6. **P3 last, and only as a flagged experiment** — the 2.5x rule is load-bearing and the
   subharmonic-collapse failure it prevents is documented in your own tree.

**Validation gate for every step:** full slots, 100 % yield, median inter-camera spread
under ~100 us, and **no `FB-OVF` log lines**, sustained over a run long enough to reach
thermal steady state.

---

## 4. Honest uncertainty

- The 1556 HTS figure is transplanted from the Zephyr/Y8 geometry your tree already cites.
  It is well-founded but **not measured on your JPEG path**. Treat the P1 table as
  predictions from a model validated at one point (51.5 fps), not as measurements.
- P3 is genuinely speculative. Sources cannot tell you whether FREX triggering removes the
  phase beat; only your rig can.
- The 30 Mbit/s over-air number is Espressif's lab figure with one station and an ASUS
  RT-N66U. A Windows ICS SoftAP will do meaningfully worse. Since you need ~3.5 Mbit/s,
  the margin absorbs this comfortably.
- Sources disagree on OV5640 max QVGA fps (120 fps datasheet headline vs much lower
  real-world DVP results). The datasheet figure is sensor-internal and not achievable
  through this interface.
- I did not find an authoritative Espressif statement on **aggregate** multi-station
  ESP32-S3 throughput; the "4 nodes share the single-node ceiling" claim is standard
  CSMA/CA reasoning, not a cited Espressif measurement.
