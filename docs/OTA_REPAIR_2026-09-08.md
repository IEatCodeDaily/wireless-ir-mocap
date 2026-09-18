# OTA stack-overflow repair — 8 September 2026

## Root cause and scope

On node 0 (COM12, ESP32-S3 rev 0.2, 16 MB flash, 8 MB PSRAM), the September 2
build `a5807c07371e8dae` received all 1,032,016 image bytes, then printed:

```text
***ERROR*** A stack overflow in task httpd has been detected.
```

It reset before acknowledging/selecting the new image. The old `ota_0` image
remained active. This explains the prior full-transfer/reset failures; it was not
a bad network password or a missing OTA partition. Nodes 1 and 2 exhibited the
same transport outcome, but only node 0's crash was observed over UART.

`ota_handler` put a 4096-byte receive buffer on the HTTP task's 8192-byte stack,
leaving insufficient headroom for finalization. Both values already existed in
commit `c297a93` (2 September), and in the exact `build-lan` image running on
nodes 0–2. Thus this is a pre-existing bug in the OTA implementation, not a
regression introduced by the 8 September strobe/MLAN fixes. There is no retained
passing pre-change OTA trace here to establish the first release that regressed.

## Repair

- Move the receive block to static storage, safe because this HTTP server runs
  handlers serially in one task. Keep request reads bounded by the actual array
  size, not `sizeof(pointer)`.
- Increase the HTTP task stack to 12 KiB and log its minimum free stack before
  and after image finalization.
- Point the supported Studio UART bundle at the canonical `build-perf` artifacts,
  matching the build helper and portable kit. Keep exact-image validation intact.
  The previous `build-lan` path embedded the September 2 image even after rebuilding
  the current firmware.

Repair build ID: `c22e614ca42e170d`.
Application SHA-256:
`c37fb20585dad3109114880799dd6620d78d5276684372dee0f3b54a864b7bf4`.
Size: 1,031,904 bytes.

## Hardware evidence

Node 0 first received the repair via UART, preserving NVS/ID/Wi-Fi settings. Its
first subsequent HTTP OTA transferred the exact repair image into `ota_1`, returned
HTTP 200 after 42.10 seconds, rebooted from offset `0x420000`, and logged
`OTA image marked valid`. Minimum free HTTP stack was 9004 bytes before finalization
and 8380 bytes afterward. No stack overflow occurred.

This same-image OTA checks the receiver, flash write/validation, slot switch,
reboot and acceptance. It does not establish compatibility of arbitrary future
images. Retain both the successful response and boot log; build ID alone is not
proof of a same-image update.

Local evidence directories (relative to repository):

- Failure: `test-output/ota-uart/1788853529249550000`.
- First repaired OTA: `test-output/ota-uart/1788853753593086600`.
- Second repaired OTA: `test-output/ota-uart/1788853892788886300`.

The second cycle returned HTTP 200 after 42.07 seconds, switched `ota_1` back to
`ota_0`, and again marked the image valid. It retained the same 8380-byte stack
margin. Both cycles transmitted 1,031,904 bytes and exercised both OTA slots.

The firmware build, Studio release build and UART exact-image validation test passed.
Node 1 subsequently passed UART installation and a complete OTA cycle from
`ota_0` to `ota_1`, with boot validation and its ID/role preserved. Evidence:
`test-output/uart-watch/1788854534760440000-COM7/verified.json` and adjacent logs.
The background watcher in `docs/UART_WATCHER.md` is ready for sequential boards.
Node 2 also passed UART and OTA verification (`ota_0` to `ota_1`), retaining its
RESPONDER role: `test-output/uart-watch/1788855351945876200-COM13/verified.json`.
Node 3 passed the same UART and OTA checks after retrying an initial busy-port
failure: `test-output/uart-watch/1788855530123906700-COM69/verified.json`.
The watcher had interpreted Studio's plain-text health response as JSON and
therefore skipped pausing discovery. It now accepts plain-text health responses;
the successful retry ran with Studio paused and restored afterward.

All four nodes have individual successful OTA evidence. At the final 15:21 local
preflight, nodes 1–3 were reachable on build `c22e614ca42e170d`, initiators 1 and 3
had valid sync models, and node 2 retained its responder role. Node 0 was absent,
so the full experiment was not yet ready. Pulses remained OFF. Evidence:
`test-output/timesync-preflight/20260908-152122-113478/preflight.json`.
