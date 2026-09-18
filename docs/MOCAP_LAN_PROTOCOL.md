# MLAN v1 coordination contract

Reviewed 5 September 2026. MLAN uses UDP port 7779 for presence, responder announcements and runtime commands. It replaces ESP-NOW coordination. Nodes associate to the server-managed hotspot; one node is explicitly designated with `ftm_role=1` to announce its FTM responder BSSID. Initiators use that announcement rather than range against the PC hotspot. Lowest-ID election is historical.

All integers are little-endian. CRC32 uses the IEEE polynomial and covers every byte before the final four-byte CRC.

| Offset | Size | Meaning |
|---:|---:|---|
| 0 | 4 | ASCII `MLAN` |
| 4 | 1 | Version 1 |
| 5 | 1 | Type: presence 1, announce 2, command 3, clock epoch 4 |
| 6 | 1 | Exact datagram size |
| 7 | 1 | Flags, zero |
| 8 | 1 | Sender node ID, 0 through 15 |
| 9 | 1 | Legacy leader field; implementations disagree, as detailed below |
| 10 | 2 | Reserved, zero |
| 12 | 4 | Per-boot sequence |
| 16 | 4 | Boot nonce |
| 20 | variable | Type payload |
| end minus 4 | 4 | CRC32 |

Presence is 24 bytes with no payload. Announce is 32 bytes: BSSID at 20 (6 bytes), channel at 26 and `master_captures` at 27. Command is 28 bytes: kind at 20, mode at 21 and value (u16) at 22.

## Confirmed implementation differences

The current firmware writes the sender ID at byte 9 for announce packets and `0xff` for other types, matching Studio's validation. Older firmware wrote `0xff` for announcements too and failed relay validation. On 9 September the relay was also updated to accept the exact 40-byte clock-epoch extension with zero reserved payload bytes and a valid CRC; older Studio releases discard it. Firmware and Studio must be deployed together before relying on AP-isolation relay support.

The firmware receives a different boot nonce as a new stream without retaining retired nonces in `packet_is_new`. It rejects repeated or backward sequences within the current nonce. The earlier documentation's blanket claim that MLAN rejects retired boots was stronger than the implementation. Do not confuse it with the separate IRP1 ingestion tests for retired boots.

The firmware accepts announcements from a live peer and does not authenticate designated-role ownership in the datagram. The protocol has integrity checking, not cryptographic authentication. Keep the network assumption explicit; an authenticated protocol revision is future work.

The Studio relay binds sender IDs to discovered IP addresses and forwards validated bytes unchanged. It is a relay and collector, not a source of optical timing truth. See [known issues](KNOWN_ISSUES.md) and [verification](TESTING.md).
# FTM epoch extension (8 September 2026)

Firmware timing experiments add packet type 4, length 40 bytes, while retaining
the existing type-1/2/3 layouts. The common 20-byte header includes the responder
node ID, sequence and boot nonce. Payload bytes 20–25 hold responder BSSID,
26–27 are reserved zero, and 28–35 hold the responder's extended Wi-Fi MAC time
in microseconds, unsigned little-endian. Bytes 36–39 contain the existing IEEE
CRC32 over bytes 0–35. Legacy consumers can ignore the new packet type.

This packet supplies **only a coarse epoch** for extending 48-bit picosecond FTM
timestamps, which wrap every 281.474976710656 seconds. Fine offset and drift
still come exclusively from FTM timestamps. Receivers require a fresh packet
(3.5 seconds) and matching BSSID and reset the fit when the peer boot nonce
changes. The original 32-byte responder announce is still transmitted, so
Studio discovery and existing command routing keep their original format.


## SCF1 UDP preview (8 September implementation)

Node-to-Studio image acquisition now uses UDP port 7780 exclusively. `mode udp <fps> <qvga|vga|hd|sxga|fhd> free --nomesh` selects free-running sensor JPEG; `mode udp <fps> qvga gray --nomesh` selects exact Y8 (maximum 5 FPS). `sync` retains the separate experimental synchronized QVGA path. The collector command selects the destination IP.

SCF1 version 1 has a 40-byte little-endian header: magic at 0, version at 4, node ID at 5, flags at 6, header length at 7, sequence u32 at 8, tick u64 at 12, local capture u64 at 20, total bytes u32 at 28, width/height u16 at 32/34 and fragment index/count u16 at 36/38. Datagrams are at most 1200 bytes. JPEG=0x01, synchronized=0x02, Y8=0x04; exactly one format flag is required. Free-running tick is zero and synchronized flag is clear. These timestamps do not establish optical exposure time.

The sender paces four-datagram bursts within 500 kB/s per node and retains only one pending frame plus one in flight. Frames expire after 500 ms in the sender and incomplete receiver assemblies after 600 ms from the first fragment. Maximum frame storage is 256 KiB. No frame retransmission or TCP fallback occurs. Loss drops whole incomplete frames. Studio validates JPEG dimensions or exact QVGA Y8 length, and publishes only complete, current-source/current-session frames. Its local browser response marker is U for UDP JPEG and V for UDP Y8.
