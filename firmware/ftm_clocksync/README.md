# FTM-assisted clock synchronisation firmware (ESP32-S3)

Wi-Fi FTM (Fine Timing Measurement) based clock synchronisation for the thesis
*"Fully Wireless Asynchronous Infrared Multi-Camera Tracking Using Wi-Fi FTM
-Assisted Clock Synchronization and Sliding-Window Spatiotemporal Estimation."*

This is **Phase 4** of `research_focus.md`: a standalone clock-sync milestone
that does not yet include camera capture, centroid detection, or the
reconstruction estimator. One ESP-IDF project, two runtime roles:

| Role | Wi-Fi | FTM | Purpose |
|---|---|---|---|
| **HUB** | SoftAP, fixed channel, `WIFI_PS_NONE` | **Responder** (`ap.ftm_responder=true`) | Master clock reference |
| **NODE** | Station joined to hub, `WIFI_PS_NONE` | **Initiator** (`esp_wifi_ftm_initiate_session`) | Fits affine model to hub clock |

Designed for **1 hub + up to 8 nodes**; demonstrated on **2 boards** (1 hub + 1 node).

## Status: working on hardware

Verified 2026-08-08 on two ESP32-S3 boards (COM6 hub, COM7 node), ESP-IDF v5.3.2.
Representative measured output (boards ~0.7 m apart, line of sight):

```
session 7:  frames=30 good=30 status=0 rtt_est=5ns dist=0.75m -> inliers=45 resid_std=7.2ns drift=1.38ppm
session 8:  frames=30 good=30 status=0 rtt_est=7ns dist=1.05m -> inliers=64 resid_std=9.1ns drift=1.35ppm
```

* FTM sessions complete reliably (e.g. 31/31 valid readings per session).
* Raw RTT ≈ 5–7 ns; RSSI ≈ −38 dBm at close range.
* **Affine-fit residual std ≈ 7–10 ns, R² = 1.000000.** This is the clock-model
  quality metric. It is ~100 000× better than the 1 ms sub-millisecond goal and
  ~1 000× better than 1 µs. **Caveat:** fit residual is model quality, *not* the
  true end-to-end sync error; the true error is measured with the GPIO pulse
  (see *Verification*).
* Estimated oscillator drift ≈ 1.2–1.4 ppm, in the expected range for an ESP32
  crystal, and tracked session-to-session.

> **Naming note (per `research_focus.md`):** call this *FTM-**assisted***
> synchronisation. FTM is specified for ranging; its synchronisation
> performance is demonstrated here experimentally, not guaranteed.

## How the clock model works

Each FTM frame yields the four raw timestamps `T1,T2,T3,T4` in picoseconds
(`wifi_ftm_report_entry_t`, ESP-IDF v5.3). For frame `i`:

```
rtt_i    = (T4 - T1) - (T3 - T2)      # round-trip path time (ps)
remote_i = T1 + rtt_i/2               # hub clock at the instant of node RX
local_i  = T2                         # node clock at that instant
```

A sliding window of recent `(local, remote)` pairs is kept (default 64). Before
fitting, a robust line-of-sight filter rejects frames whose `rtt` is a
median-absolute-deviation (MAD) outlier. Ordinary least squares on the centred
inliers gives the affine model:

```
hub_time = a * node_time + b          # a ≈ 1 + drift
```

Outputs per session: slope `a`, offset `b`, drift ppm, **residual std (ns)**,
residual max (ns), R², RTT median/p95, inlier count. See `clock_model.c`.

This is the same proven recipe used by the open-source `abbbe/fts` project
(see *Provenance*).

## Repository layout

```
firmware/ftm_clocksync/
  CMakeLists.txt            top-level (includes ESP-IDF project.cmake)
  sdkconfig.defaults        common config: FTM on, BT off, 16 MB flash, quiet wifi
  sdkconfig.hub             HUB role DEFAULTS (role=hub; seeds build-hub/sdkconfig)
  sdkconfig.node            NODE role DEFAULTS (role=node; seeds build-node/sdkconfig)
  main/
    app_main.c              entry: init order + role dispatch
    wifi_setup.c/.h         AP (hub) / STA (node) bring-up, PS_NONE
    ftm_sync.c/.h           FTM session loop + WIFI_EVENT_FTM_REPORT handler
    clock_model.c/.h        affine regression + MAD LOS filter + mapping fns
    node_config.c/.h        runtime node_id in NVS + console commands
    console_cmd.c/.h        UART0 command REPL (node_id / status / restart)
    telemetry.c/.h          serial CSV rows + per-session UDP model packet
    sync_pulse.c/.h         model-driven 1 Hz GPIO pulse (scope verification)
    Kconfig.projbuild       all runtime knobs (role, SSID, channel, FTM params...)
  tools/
    build_flash.bat         build+flash both roles (see Usage)
    ftmcs_env.bat           self-contained ESP-IDF v5.3 env (no system python)
    collect.py              PC collector: serial + UDP -> timestamped CSV
  logs/                     gitignored collector output
```

## Dynamic node id (no per-board reflashing)

`node_id` is **runtime and persistent** (NVS), not compiled in. Flash the same
node firmware image to every camera node, then assign each its id once over USB:

```
ftmcs> node_id            # show current id
node_id = 1  (hub=0)
ftmcs> node_id 3          # persist a new id
node_id set to 3. Run 'restart' to apply.
ftmcs> restart
... reboots ...
I (540) node_config: loaded node_id=3 from NVS
```

The id survives reboots and power cycles. `CONFIG_FTMCS_NODE_ID` in Kconfig is
only the **fallback default** used to seed NVS on the very first boot. The id
drives telemetry tagging and FTM-session staggering across nodes.

Console commands (type `help` at the `ftmcs>` prompt):
- `node_id [N]` — show or set the node id (0..15; hub=0)
- `status` — role, node id, SSID/channel, and current clock-model summary
- `restart` — reboot (applies a new node id / re-scan)

> Per-frame `F,T1..T4` CSV rows are OFF by default because their ~30 Hz rate
> makes the console unreadable; the per-session `S` summary (1/s) is always
> printed. For full dataset capture, enable `CONFIG_FTMCS_TELEMETRY_PER_FRAME`
> in menuconfig (then don't use the console during capture). The collector
> script works either way.

## Hardware

* 2× ESP32-S3, 8 MB octal PSRAM, 16 MB flash, CH343 USB-serial.
  * HUB  → COM6, MAC `e0:72:a1:d3:80:50`
  * NODE → COM7, MAC `e0:72:a1:d3:7c:f4`
* (For 4 nodes: add 2 more boards, set a distinct `CONFIG_FTMCS_NODE_ID` per
  node via a copied sdkconfig, and rebuild into `build-node2`, etc.)

## Prerequisites

* ESP-IDF **v5.3** at `C:\tmp\esp-idf` (verified). The FTM API and the
  `t1..t4` fields in `wifi_ftm_report_entry_t` are confirmed in the v5.3
  headers. `tools/ftmcs_env.bat` hard-codes the matching toolchain paths under
  `C:\Users\raisa\.espressif`; edit it if your install lives elsewhere.
* `pyserial` for `collect.py`: `pip install pyserial`.
* Builds **must run under `cmd.exe`**, not MSys/Git-Bash (ESP-IDF refuses MSys).
  The ZCode/bash shell invokes the `.bat` files through `cmd /c` internally.

## Usage

### 1. Build and flash both roles

From a Windows `cmd` window (or via the build helpers which call `cmd`):

```bat
cd E:\OneDrive\College\Thesis v2\firmware\ftm_clocksync
tools\build_flash.bat           :: build HUB+NODE, flash COM6 + COM7
tools\build_flash.bat build     :: build only
tools\build_flash.bat hub       :: build+flash hub only
tools\build_flash.bat node      :: build+flash node only
```

Override ports with env vars: `set HUB_PORT=COM10 && tools\build_flash.bat`.

### 2. Collect timing data

```bat
python tools\collect.py --port COM6 COM7 --udp 0.0.0.0:7777 -o logs
```

This writes one timestamped CSV per serial source plus `udp_models_*.csv`, and
on Ctrl-C prints the latest model per node. To receive UDP model packets the PC
must join the hub SoftAP (`FTMCS-HUB` / `ftmcs-sync`); the DHCP pool starts at
`192.168.4.2`, which is the configured `CONFIG_FTMCS_TELEMETRY_UDP_HOST`.

### 3. Watch the serial console directly

Any serial monitor at 115200 baud shows the boot, Wi-Fi join, and per-session
summary lines. The telemetry rows are tagged:

```
# comment / schema header lines
F,<role>,<node_id>,<session>,<frame>,<T1>,<T2>,<T3>,<T4>,<rtt_ps>,<remote_ps>,<local_ps>,<rssi>
S,<role>,<node_id>,<session>,<n>,<n_inlier>,<a>,<b>,<offset_ps>,<resid_ns_std>,<resid_ns_max>,<r2>,<rtt_med_ns>,<rtt_p95_ns>,<model_rev>,<valid>
M,<role>,<node_id>,<model_rev>,<drift_ppm>,<resid_ns_std>,<resid_ns_max>,<rtt_med_ns>,<age_us>   (UDP only)
```

## Verification (ground truth)

Two complementary methods, per the project decision:

1. **Fit-residual reporting (now).** The `S` rows give residual std/max in ns.
   This proves the *clock model* fits the FTM data cleanly. It does **not** by
   itself prove the true sync error because the model and the truth share the
   same FTM data. Use it for characterisation and dataset collection today.
2. **Synchronised GPIO pulse + scope/LA (when hardware is available).** Each
   board toggles `CONFIG_FTMCS_SYNC_PULSE_GPIO` (default GPIO4) once per
   *predicted global second*. The hub pulses on its own clock; a node maps the
   next hub second back to its local clock via the affine model and toggles
   then. The measured skew between hub and node rising edges on a 2-channel
   scope or logic analyser is the **true end-to-end sync error** — the figure
   that actually proves the sub-millisecond (indeed sub-microsecond) claim.

   `sync_pulse.c` schedules with `esp_timer` (software timer, ~tens of µs
   jitter), which is already far below 1 ms. A GPTimer/MCPWM hardware-disciplined
   variant (<100 ns, as in `abbbe/fts`) is the documented upgrade path and is
   **not** built here.

## Scaling to 4+ nodes

* Flash the **same node firmware image** to every camera node, then assign each a
  distinct id over USB with `node_id N` + `restart` (see *Dynamic node id*). Each
  node offsets its FTM session start by `node_id * interval / 8`, so multiple
  initiators do not collide on the shared channel (`ftm_sync.c`).
* Hub `max_connection = 8`; the responder handles multiple staggered initiators
  on one fixed channel.
* `collect.py` auto-detects multiple serial streams and UDP sources and
  partitions by `node_id`.

## Configuration (menuconfig)

All knobs are under *FTM Clock Sync* in `make menuconfig` / `idf.py menuconfig`:
role, node id, SSID/password, channel, FTM frame count & burst period, session
interval, sliding-window size, UDP telemetry enable/host/port, sync-pulse GPIO.
Sensible defaults are baked into `sdkconfig.defaults` and the role files.

## Risks and fallbacks (from `research_focus.md`)

* **FTM sessions stalling after minutes** (community-reported): the node loop
  retries on failure, ends the session on timeout, and still logs an `S` row so
  the dataset records every attempt.
* **UDP/FTM coexistence**: UDP is one packet per session (default ~1/s) and can
  be disabled (`CONFIG_FTMCS_TELEMETRY_UDP_ENABLE=n`) for an A/B comparison of
  the residual with and without the extra airtime.
* **Serial is always-on and network-independent**: telemetry never depends on
  UDP stability, so collection works with zero network setup.

## Out of scope (deliberate)

Camera capture, on-device centroid detection (exists in Python under
`indoor-infrared-mocap-main`), open Wi-Fi UDP coordination, the timestamp-aware
sliding-window bundle-adjustment estimator, and IR optics. This is the
standalone clock-sync milestone.

## Provenance

Honours `References/IMPLEMENTATION_PROVENANCE.md`. Supporting sources:

* **FTS-PROJECT** — `abbbe/fts` (GitHub), ESP32 Wi-Fi FTM time sync. The affine
  least-squares model over `(T1 + rtt/2, T2)` pairs with a sliding window is the
  engineering lead; this firmware is an independent ESP-IDF v5.3 implementation
  of the same approach. Cite as software/project, not peer-reviewed evidence.
* **ESP-IDF-FTM** — Espressif Wi-Fi FTM documentation and the v5.3
  `esp_wifi_types_generic.h` header (verified verbatim: `wifi_ftm_initiator_cfg_t`,
  `wifi_ftm_report_entry_t` with `t1..t4`, `wifi_event_ftm_report_t`).
* See `References/REFERENCE_REGISTRY.md` (FTS-PROJECT, ESP-IDF-FTM rows).

Record for every future result: firmware path + command, config (channel, frame
count, interval, window), schema, RSSI/distance, duration, ESP-IDF version,
and the source links above.
