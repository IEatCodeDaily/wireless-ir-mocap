# Time-sync test: laptop handoff (8 September 2026)

**OTA repair update:** The kit now contains build `c22e614ca42e170d`, which fixes
the HTTP-task stack overflow in earlier OTA receivers. Node 0 has been updated
over UART and passed a real OTA cycle. Nodes 1–3 need a one-time UART installation
before their OTA path can be qualified. See [the repair evidence](OTA_REPAIR_2026-09-08.md).
The packaged preflight verifies every expected node against firmware/identity.json
and refuses to arm a mixed/older fleet. A green clock model alone is insufficient.

## One-command setup on a different network

Transfer **timesync-laptop-kit-20260908-one-command.zip** to the other Windows x64
laptop (OneDrive or USB), extract the entire ZIP, and run:

```powershell
.\RUN.cmd
```

Or paste the kit's **CODEX-PROMPT.txt** into Codex on that laptop. This does not
require access to the original PC. A local file link in the old conversation is
not an internet download link: transfer/sync the ZIP first.

RUN.cmd verifies all kit hashes, runs tests using bundled Python, copies the kit
outside OneDrive into `%LOCALAPPDATA%\MocapTimesync\<kit-version>`, and requests
Windows administrator access for hotspot/firewall setup. Accept that Windows
prompt. It recreates the original test hotspot at 2.4 GHz using private-config/network.json,
selecting the **new laptop's current internet connection** as uplink. The venue's
Wi-Fi name, password and IP subnet can differ; no old PC IP or drive letter is used.
The nodes still join their familiar test SSID. Keep the original hotspot off when
both laptops are nearby to avoid two access points with the same test SSID.

The launcher saves the laptop's previous hotspot settings privately under runs,
adds a Studio-only UDP 7778/7779 inbound rule restricted to LocalSubnet, starts
Studio, discovers nodes, and waits for models. It arms nodes 0 and 1 only after
preflight passes for nodes 0, 1 and responder 2. Rerunning the same command reuses
the local kit directory and retains evidence. Results and failures are printed
and saved under runs; no hardware means a nonzero not-ready result, not a pass.

No Python, Node, Rust or ESP-IDF installation/download is needed for setup and
analysis. For commands later in this guide, replace `py -3` with
`.\python\python.exe` when using the bundled runtime. The exception is pip/esptool:
firmware flashing uses a full Python installation as described below and is not
automatically attempted on unidentified COM ports. The corrected firmware must
still be flashed before a qualified capture. The Codex prompt explicitly carries
that unfinished hardware step forward.

Requirements that a command cannot supply: a supported Wi-Fi adapter, Windows
Mobile Hotspot allowed by laptop policy, an active Wi-Fi/Ethernet internet profile,
powered/configured nodes, and your analyzer's driver/application and wiring.
If any are unavailable, setup reports the blocker. Captive-portal login, Windows
administrator approval and physical connections remain user actions. Cross-network
behavior has been implemented, but cannot be physically verified until that laptop
is available.

For a read-only package test without network changes:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Setup-Timesync.ps1 -ValidateOnly
```

Implementation references: [Windows hotspot configuration API](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager.configureaccesspointasync?view=winrt-26100),
[hotspot band selection](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringaccesspointconfiguration.band?view=winrt-26100),
and [bundled Python 3.12.4 Windows embeddable distribution](https://www.python.org/downloads/release/python-3124/).
The runtime is pinned to the version used for these offline tools; it is not a
system Python installation.

## What is ready

The portable kit contains a Windows x64 Studio server, its frontend, Python
standard-library preflight and analysis tools, firmware images, SHA-256 manifest,
and a copy of this guide. Python is included for the tools. Rust, Node and
ESP-IDF are unnecessary to run the kit. Use a Windows x64 laptop; another OS or
CPU architecture requires a separate server build. Hardware has not been qualified
in this preparation session: the user will assemble it on the other laptop.

The new firmware fixes a 50 ms strobe delay that previously became about 50 seconds,
and fixes ANNOUNCE byte 9 so Studio accepts and relays the designated responder's
packet. The analyzer now uses 1,000,000 ns for its 1 ms criterion and refuses
insufficient data. Studio accepts MOCAP_FRONTEND_DIR for relocation.

## Manual setup fallback

1. Copy and extract the entire kit to a local directory outside OneDrive, such as
   `C:\mocap-timesync`. Preserve the directory layout. Install Python 3.10+ with
   the Windows `py` launcher if absent. Run `py -3 --version`.
2. Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\Verify-Kit.ps1`.
3. Configure Windows Mobile Hotspot with the SSID and password already stored on
   the nodes, using 2.4 GHz. The kit does not export Wi-Fi passwords in this guide.
   Existing node NVS settings survive the targeted flash below. Use the original
   laptop's Mobile Hotspot settings to retrieve the credentials privately.
   The exact compiled defaults are in `private-config/sdkconfig` in the kit
   (`CONFIG_FTMCS_STA_SSID` and `CONFIG_FTMCS_STA_PASS`). Existing NVS can override
   these defaults. Firmware binaries may contain network defaults; keep the kit private.
4. Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\Start-Timesync.ps1`.
   This starts the existing hotspot launcher and opens `http://127.0.0.1:3001`.
   Logs go to the normal Studio process; test evidence is stored under `runs`.
   Allow the server through Windows Firewall on the trusted test network if prompted.
   UDP 7778 discovery and UDP 7779 relay must reach Studio; nodes accept TCP 8081.
   Keep Studio running for the MLAN relay; do not start Tracking or camera preview.
5. If node Wi-Fi settings need to change, use the repository's ESP-IDF configuration
   and rebuild, or the previously established provisioning process. Do not assume
   changing the hotspot alone reconfigures the nodes.

## Firmware update before measuring

The kit's corrected image is in `firmware`. It is verified on node 0; GPIO/optical
timing remains unmeasured. The refreshed Studio UART bundle now uses the same
build-perf artifacts. Use the updated kit's server and image together; older
Studio executables still embed the stale build-lan bundle.

Install the version used to build/flash this image:

```powershell
py -3 -m pip install esptool==4.12.0
```

Close Studio and serial terminals before flashing. Identify the actual UART COM
port for each board; the following COM12 is only an example. From the kit's
`firmware` directory, repeat this explicit command once per board:

```powershell
py -3 -m esptool --chip esp32s3 --port COM12 --baud 460800 --before default_reset --after hard_reset write_flash --flash_mode dio --flash_freq 80m --flash_size 16MB 0x0 bootloader/bootloader.bin 0x8000 partition_table/partition-table.bin 0xf000 ota_data_initial.bin 0x20000 ftm_clocksync.bin
```

These offsets come from this build's flash_args. They are for this ESP32-S3/16 MB
profile only; do not reuse them on a different board or partition layout. This
command writes the image partitions and does not erase the entire flash/NVS.

Using a serial console at 115200 baud (one owner per COM port), configure unique
IDs and exactly one responder. The console accepts role **names**, not numbers:

```text
# Board 0
node_id 0
ftm_role initiator
boot_mode off
restart
# Board 1
node_id 1
ftm_role initiator
boot_mode off
restart
# Board 2
node_id 2
ftm_role responder
boot_mode off
restart
```

Send only the actual commands, not the comment lines. Close the serial console,
restart the portable Studio, power all boards, and allow 30–60 seconds for models.
Inspect `status` and `mode` through Studio's node command interface if needed.

## Preflight and arm

The initial experiment measures **initiators 0 and 1**, with node 2 supplying the
FTM reference. The responder's own GPIO is not a qualified reference: current code
requires a valid affine model even on the responder, which may never obtain one.
Do not treat its flat channel as a failed analyzer or bypass this gate. Comparing
initiators measures relative GPIO scheduling agreement, not absolute master error.

From the kit root:

```powershell
py -3 tools/prepare_timesync.py --expect 0 1 2 --measure 0 1
py -3 tools/prepare_timesync.py --expect 0 1 2 --measure 0 1 --action arm
```

Every invocation saves dated raw node status/mode text and preflight.json under
`runs`. Exit 2 means a missing node, failed command, role problem or invalid model.
Arming requires all expected nodes reachable and measured nodes model-valid, then
confirms `mode: 1HZ` separately on each target. Partial arming triggers best-effort
stop on all targets. A successful preflight is software readiness, not proof of edges.

## Logic analyzer / oscilloscope settings

- Wire GPIO2 from node 0 to D0 and GPIO2 from node 1 to D1; connect analyzer GND
  to the nodes' common ground. Verify physical pin labels and 3.3 V input compatibility.
  GPIO2 is the strobe pin in the supplied build; it may also drive the board LED.
- Use **one analyzer and one simultaneous capture** for both channels. Separate
  machines/devices with unrelated acquisition clocks cannot directly establish skew.
- A **24 MS/s** analyzer samples every **41.7 ns** and is ample for a 1 ms criterion.
  For 60 seconds, start at **1–2 MS/s** (1–0.5 us/sample). A 24 MS/s capture is useful
  for shorter closeups but produces more data. Confirm the rate with both channels
  enabled and inspect the software for dropped samples/buffer overflow.
- If 24 MHz describes an oscilloscope's analog bandwidth, it does not specify its
  sample rate or record length. Check those separately. The required signal is a
  slow digital pulse; simultaneous acquisition and sufficient record length matter.
- Capture at least **60 seconds**, after model warmup. Expect approximately 1 Hz
  rising edges and 50 ms high pulses. First verify both channels have this cadence.
  Trigger on D0 rising or use free-run with adequate pretrigger; acquisition must
  contain both channels throughout. Keep laptop awake/on AC during the capture.
- Optionally connect both channels to the same GPIO for a short sanity capture to
  check channel mapping and measurement floor, then restore the two-node wiring.

## Export and analyze

Save the native acquisition project and export **a separate two-column CSV per
channel**, both from the same capture and with the same time origin. Use seconds
in column 1 and digital 0/1 in column 2, for example:

```csv
Time [s],Channel 0
0.0,0
1.000000,1
1.050000,0
2.000000,1
2.050000,0
```

The analyzer chooses the last digital column; do not pass the same multi-channel
CSV twice. If your software exports one multi-channel file, split its time+D0
and time+D1 columns without changing timestamps. Avoid spreadsheet rounding.
An already-high initial row can look like an edge: start the analyzed window after
that partial pulse using --window-start and --window-end if necessary.

```powershell
py -3 tools/analyze_timesync.py --channel node0=runs/node0.csv --channel node1=runs/node1.csv --json runs/skew.json
```

Require at least 30 edges per channel and comparable pairs. Exit codes are 0 for
observed ~1 Hz cadence and all measured pairwise skew below 1 ms, 1 for a failed
criterion, and 2 for insufficient comparison data. Nearest-edge matching has a
0.25 second bound and reports absolute skew; inspect edge counts and traces for
dropouts. This periodic test cannot resolve an integer-second epoch offset.
For thesis evidence retain the full 60-second trace, not only a passing cropped window.

Record post-capture health and stop:

```powershell
py -3 tools/prepare_timesync.py --expect 0 1 2 --measure 0 1
py -3 tools/prepare_timesync.py --expect 0 1 2 --measure 0 1 --action stop
```

Keep the kit manifest, flashed image hashes, node IDs/IPs/roles, wiring map, sample
rate, acquisition software/version, native trace, CSVs, pre/post status and report.
Do not translate GPIO results into optical exposure synchronization: FTM timestamps
versus esp_timer mapping, rolling shutter, and optical timing remain unvalidated.

## Troubleshooting and handing back to Codex

Healthy Studio with zero nodes usually means hotspot, credentials, node power,
firewall, or wrong network. USB-only reachability does not establish Wi-Fi/FTM
readiness. Invalid models mean stop and inspect responder announcements and FTM
logs; the relay fix must be on the flashed firmware. Discovery is a snapshot;
rerun preflight immediately before and after acquisition. No pulses with a valid
mode requires checking model validity, actual GPIO and flashed firmware identity.

Tell Codex on the other laptop: "Open this kit's docs/TIMESYNC_LAPTOP_GUIDE.md,
verify MANIFEST.json, run the preflight for expected nodes 0 1 2 and measured nodes
0 1, then help collect and analyze the logic-analyzer capture. Preserve the raw
data. Do not claim optical synchronization from GPIO traces."

For source development, the repository is https://github.com/IEatCodeDaily/wireless-ir-mocap.
The kit's source snapshot contains the local tracked files plus new handoff tools
and docs, including existing uncommitted edits; it is not a clean upstream release.
The manifest records its base revision. Firmware/Studio builds, seven Python
regression tests and two Rust relay tests passed on the original Windows machine.
The relocated kit launcher, UI and API were smoke-tested there. Repeat runtime and
hardware checks on the new laptop. Source snapshot builds require restoring the
private sdkconfig and dependencies.lock into firmware/ftm_clocksync and setting
up the ESP-IDF/toolchain paths in tools/ftmcs_env.bat for that laptop; the original
build reported ESP-IDF v5.5.5-dirty despite its directory name ending in 5.5.1.
