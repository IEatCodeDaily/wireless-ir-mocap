# Sequential UART repair on this laptop

Start the background watcher from the repository root:

```powershell
./firmware/ftm_clocksync/tools/Watch-UartNodes.ps1
```

Plug one board at a time. Wait for `DONE node N` in
`test-output/uart-watch/watcher.log` before unplugging it and inserting the next.
The current repair batch allows IDs 1, 2 and 3; node 0 was already repaired and
qualified separately. The watcher remains running until stopped.

It recognizes CH343 USB UART adapters, confirms the firmware's node ID and role,
checks ESP32-S3 / 16MB hardware, installs the pinned repair bundle, and performs
a real OTA upload. Success requires the expected build, a changed OTA partition,
boot validation and unchanged node ID/role. NVS is preserved. Studio is briefly
stopped while each UART is owned and restarted in the background afterward.
Each attempt has UART, flash and OTA logs plus a `verified.json` on success.
On reconnection, a matching USB serial, UART ID/role, prior successful receipt
and live health/build check let an already repaired board skip another flash.
The repair image and partition artifacts are hash-pinned; rebuilding firmware
requires deliberately updating the bundle pins before using this repair script.
The current pins select build `a12710b93010e136` (GPIO41 strobe, GPIO2 identify,
FTM epoch repair, MCPWM load monitor and bounded fault recovery).
The watcher was stopped during the logic-analyzer experiment to avoid disrupting
Studio or a capture when boards reconnect. Start it explicitly when UART work
is needed again.

If an attempt fails, inspect its logs; unplug/replug to retry. Do not unplug during
`FLASHING` or OTA verification. This script does not provision unknown boards.

```powershell
# Follow progress (Ctrl+C exits the log viewer, not the watcher).
Get-Content ./test-output/uart-watch/watcher.log -Wait
# Gracefully stop after the active board finishes.
./firmware/ftm_clocksync/tools/Watch-UartNodes.ps1 -Stop
```

For UART logging without flashing, stop the repair watcher first, then start with
`-LogOnly`. Raw serial output is recorded in each attempt's `serial.log` until
the board is disconnected or a stop is requested. Python's CLI defaults to this
logging-only behavior; the PowerShell launcher explicitly enables the repair batch.
