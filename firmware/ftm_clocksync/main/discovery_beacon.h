#ifndef DISCOVERY_BEACON_H
#define DISCOVERY_BEACON_H

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Start the low-rate LAN discovery beacon. The task broadcasts node identity
 * independently of capture/telemetry mode so Studio can always learn the
 * current source IP without probing every address in the hotspot subnet. */
bool discovery_beacon_start(void);

#ifdef __cplusplus
}
#endif
#endif /* DISCOVERY_BEACON_H */
