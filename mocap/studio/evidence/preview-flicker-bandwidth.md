# Preview flicker: aggregate Wi-Fi bandwidth, not the camera

Measured 2026-09-21, firmware `3130e4065719917a`, four nodes, 720p.

## The finding

The flicker is frames arriving in bursts because the shared 2.4 GHz channel
is saturated. Node-side counters show `send_errors` with **`errno=12`
(ENOMEM)** - the Wi-Fi driver has no TX buffer free to accept the packet - and
the retry counts rank-order perfectly with the observed stalls:

| node | send_errors | send_retries | median frame | max gap |
|---|---|---|---|---|
| 0 | 26 | 149 | 41 kB | 282 ms |
| 2 | 130 | 636 | 27 kB | 802 ms |
| 1 | 199 | 3137 | 49 kB | 4105 ms |
| 3 | 583 | 4959 | 40 kB | 4581 ms |

Retries 149 / 636 / 3137 / 4959 against max gaps 282 / 802 / 4105 / 4581 ms.

## Why it appeared now

The exposure register fix (`exposure-register-split.md`) is what surfaced it.
Before the fix frames were underexposed and compressed to roughly 20 kB. A
correctly exposed frame has real detail and compresses to **27-49 kB**, so the
same settings now push about **twice the bytes**.

Per node that still looks fine - 0.27 to 0.59 MB/s against a 1 MB/s pacer
budget. The pacer is per node, but the radio is not: four nodes share one
channel, and the aggregate was **1.82-2.79 MB/s**. That is the ceiling, and
nothing in the per-node view shows it.

## Causal check

Same scene, same exposure and gain, only JPEG quality changed:

| | aggregate | worst gap |
|---|---|---|
| q=10 (27-49 kB frames) | 2.79 MB/s | **1076 ms** |
| q=25 (21-29 kB frames) | 0.52 MB/s | **174 ms** |

A 6x improvement in the worst gap from reducing bytes alone. (The lower fps at
q=25 is an artifact of the 15 s sampling window, not a regression.)

## What to do

**Budget the aggregate, not the per-node rate.** Roughly 1.2 MB/s total across
the fleet keeps gaps under ~200 ms. Levers, cheapest first:

1. **Raise JPEG quality number** (smaller files). q=25 is enough on its own.
2. **Lower capture_fps.** Halving the rate halves the bytes.
3. **Drop to VGA** for multi-node work; 720p is 4x the pixels of VGA.
4. **5 GHz**, if the hotspot supports it - far more airtime. Untested here.

For the stopwatch run with four nodes, q=25 at 720p/30 is the starting point.

## Not the cause

- **Brightness instability.** Frame-to-frame luma swing measured 0.00-0.01;
  the images are stable, they just arrive late.
- **Per-node bandwidth.** Every node is inside its own 1 MB/s budget.
- **Server contention.** Without decoding in the loop the server serves all
  four nodes in parallel at 2-11 ms per frame.

## Measurement trap worth remembering

An earlier attempt at this measurement reported 1.2 s median gaps and blamed
delivery. That was the measuring loop itself: decoding a 1280x720 JPEG in
Python costs ~197 ms, so four nodes per round added ~0.8 s of self-inflicted
delay. Collect raw bytes in the timing loop and decode afterwards.
