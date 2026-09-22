# Wi-Fi allocation canary

Status: design only; do not count as built or deployed. Test dynamic TX capacity
first; the PSRAM/static strategy below is a later alternative.

The442f shared preview has repeated sendto ENOMEM despite camera OFF recovery,
strong downlink RSSI and available PSRAM. Reducing offered byte rate did not
increase delivered HD FPS. ENOMEM does not identify the exact exhausted pool;
this experiment must distinguish an allocation strategy benefit from ordinary
radio variability.

Priority update: sampled HD baseline health230429 retained at least74,599 bytes
free internal and31,744 bytes largest DMA block on node0 despite ENOMEM. This
does not rule out short allocation troughs, but makes a queue-count limit worth
isolating before changing memory placement. First canary changes only dynamic
TX buffer limit32 to64. No extra buffers are reserved at boot; runtime memory
consumption can rise, so require the same memory/health/cleanup gates. Keep the
PSRAM preference OFF for this first candidate. If ineffective, restore32 before
testing the dependency-coupled PSRAM profile.

Current IDF5.5.5 config: dynamic TX32, Wi-Fi/LwIP PSRAM preference disabled,
malloc always-internal threshold16384, DMA/internal reserve32768. Camera buffers
already reside in PSRAM; post-capture luminance packing would not directly enlarge
the internal Wi-Fi DMA pool.

Candidate allocation strategy: enable SPIRAM_TRY_ALLOCATE_WIFI_LWIP, use16 static
TX DMA buffers with64 cached TX packets and the required RX BA window16. The
cache proposal was raised from32 to64 after the dynamicTX64 canary showed a
delivery gain but reduced retained internal-memory headroom to17,424 bytes.
Preserve CPU/PSRAM clocks, capture rings,
detector, JPEG quality, UDP1MB/s burst4 and volatile radio52. Resolve required
Kconfig dependencies explicitly and archive the exact non-secret config delta;
do not describe a dependency-coupled profile as a single buffer-count change.
Do not move task stacks or camera DMA rings into PSRAM.

Local sources: components/esp_wifi/Kconfig, components/esp_psram/Kconfig.spiram.common
and components/esp_wifi/esp32s3/esp_adapter.c in C:/tmp/esp-idf-5.5.1.
Primary reference: https://docs.espressif.com/projects/esp-idf/en/v5.5.3/esp32s3/api-guides/wifi.html#wi-fi-buffer-usage
The guide distinguishes application/LwIP/Wi-Fi TX copies and DMA buffer storage;
the local Kconfig documents the static TX/cache dependency when PSRAM preference
is enabled. This is a hypothesis, not a claim that dynamic32 caused the failures.

Procedure: finish442f sustained checks, archive rollback image/config, build then
OTA node0 only at8KiB/s. Confirm identity, OFF and memory headroom. Run native
patterns at all raw resolutions and JPEG QVGA/HD/SXGA, then matched three-node
preview with only node0 changed. Keep nodes1/2 as concurrent environmental
controls, and separately compare node0 raw tracking against442f. Abort on reboot,
new recovery fault, allocation/init failure, malformed frame or failed OFF.
If beneficial, alternate back to442f before repeating the candidate. No timing
qualification without an analyzer, no optical accuracy claims without a target.

Further diagnostic only: FTM initiators request32 frames with a1000ms inter-session delay. Radio occupancy may temporarily prevent video TX queues draining, which a larger queue only masks. If TX64 is insufficient, instrument FTM-active intervals and send failures before considering cooperative video pacing around ranging. Do not reduce ranging frequency or claim timing equivalence without independent measurement.
