# Longer local retry qualification

The63eeb image preserves default4 retries. The volatile8-retry experiment changes only failed local-send handling on node0. It never repeats a datagram whose sendto call succeeded. The cumulative programmed backoff ceiling rises from15ms to255ms, with the existing500ms frame-age rejection between calls. This is not a proven hard deadline within the network driver itself.

Required evidence before choosing a release default:

- All six policy combinations pass native HD bars, with active policy readback; completed001359.
- Raw five-resolution integrity and QVGA/VGA tracking parity on the candidate; completed001518/001551.
- Three alternating60s shared HD pairs with peers, health, local failures, receiver expiry and cleanup included; running002353.
- At least300s shared load with the selected policy, followed by OFF/readback and tracking transition.
- QVGA/VGA/SXGA/FHD preview checks at established valid JPEG qualities; a benefit at HD alone does not qualify other resolutions.
- Explicit queue-age/send-call-duration telemetry before claiming unchanged preview latency. Current FPS/capture-identity checks establish cadence and integrity, not absolute frame latency. Longer retry delays could trade latency for completed frames.
- All present nodes receiving the policy is a separate shared-radio experiment; a node0-only canary cannot establish fleet scaling. Node3 and the external analyzer remain unavailable.

Socket API review: local IDF lwIP sockets.c has no SO_SNDBUF setter, and UDP do_send in api_msg.c does not use the TCP send_timeout field. The existing ignored socket-option returns and10ms queue-wait comment are not evidence of a48KiB UDP send queue or a10ms hard send bound. Follow-up instrumentation should retain actual option errors, per-call elapsed time, and completed-frame age from queue insertion on the same local clock. Use scalar bounded counters and retain original behavior while measuring both retry settings.
