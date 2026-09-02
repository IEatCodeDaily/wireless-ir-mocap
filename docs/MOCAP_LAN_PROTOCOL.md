# MLAN v1: Wi-Fi LAN coordination

MLAN replaces the ESP-NOW coordination layer. It uses ordinary IPv4 UDP on
port `7779`, so ESP32, RP2040-class Wi-Fi modules, FPGA gateways, and desktop
software can implement the same protocol. FTM remains the clock-sync mechanism;
MLAN only elects and locates the FTM responder.

Nodes send each packet to `255.255.255.255:7779`. A relay may forward the exact
datagram unchanged to node IPs on port 7779. Mocap Studio does this because some
access points isolate wireless clients.

## Common envelope

All integers are unsigned little-endian. Packets have no padding.

| Offset | Size | Field | Rule |
|---:|---:|---|---|
| 0 | 4 | magic | ASCII `MLAN` |
| 4 | 1 | version | `1` |
| 5 | 1 | type | `1` presence, `2` FTM announce, `3` command |
| 6 | 1 | packet length | Exact UDP payload length |
| 7 | 1 | flags | `0` in v1 |
| 8 | 1 | sender node id | `0..15` |
| 9 | 1 | claimed leader id | `0..15`, or `255` before election |
| 10 | 2 | reserved | Zero |
| 12 | 4 | sequence | Monotonic per boot across all packet types |
| 16 | 4 | boot nonce | Random non-zero value generated at boot |
| 20 | N | payload | Depends on type |
| end-4 | 4 | CRC32 | IEEE CRC32 of all preceding bytes |

Receivers reject wrong versions, lengths, reserved fields, CRCs, node ranges,
duplicate/older sequences, and packets from retired boot nonces. Studio also
binds sender node IDs to their discovered source IP before relaying.

## Packet types

- Presence (`type=1`, 24 bytes): no payload.
- FTM announce (`type=2`, 32 bytes): BSSID `[6]`, channel `u8`,
  `master_captures u8`. Sender and claimed leader must match.
- Runtime command (`type=3`, 28 bytes): kind `u8`, mode `u8`, value `u16`.

The lowest node ID heard within 3.5 seconds is the leader. A 2.5-second boot
settle window reduces transient self-promotion. When leadership changes, the
node clock model is invalidated. Initiators only run FTM against a currently
valid leader announcement; they never range against the PC hotspot.

MLAN carries no credentials. WPA2/WPA3 protects the LAN association; provisioning
and OTA use the authenticated control paths. For operation on an untrusted LAN,
add a protocol v2 authentication tag rather than changing v1 semantics.
