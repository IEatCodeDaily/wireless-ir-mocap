import struct
import unittest

from centroid_viewer import IRP1_MAGIC, MARKER_FMT, parse_packet


def fixture(version: int, boot_nonce: int) -> bytes:
    common = (IRP1_MAGIC, version, 3, 1, 1, 0x10203040,
              0x0102030405060708, 11, 12, 13, 14, 15)
    if version == 1:
        header = struct.pack("<IBBBBIQHHHHHH", *common, boot_nonce)
    else:
        header = struct.pack("<IBBBBIQHHHHHI", *common, boot_nonce)
    return header + struct.pack(MARKER_FMT, 321, 654, 87, 245, 2)


class IrpViewerProtocolTests(unittest.TestCase):
    def assert_fixture(self, version: int, nonce: int) -> None:
        frame = parse_packet(fixture(version, nonce))
        self.assertIsNotNone(frame)
        assert frame is not None
        self.assertEqual(frame.cam_id, 3)
        self.assertEqual(frame.seq, 0x10203040)
        self.assertEqual(frame.capture_us, 0x0102030405060708)
        self.assertEqual(frame.boot_nonce, nonce)
        self.assertEqual(frame.markers, [(321, 654, 87, 245, 2)])

    def test_v1_marker_offset(self) -> None:
        self.assert_fixture(1, 0x1234)

    def test_v2_marker_offset_and_u32_nonce(self) -> None:
        self.assert_fixture(2, 0xA55A1234)

    def test_rejects_truncated_and_trailing_datagrams(self) -> None:
        packet = fixture(2, 1)
        self.assertIsNone(parse_packet(packet[:-1]))
        self.assertIsNone(parse_packet(packet + b"\x00"))


if __name__ == "__main__":
    unittest.main()
