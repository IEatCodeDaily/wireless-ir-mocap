"""Pure fixtures only; never execute capture main or contact hardware."""
import struct
import unittest
import capture_stationary_squares as c


def envelope(capture=1):
    return b'V' + struct.pack('<IIQQ', 320, 240, 0, capture) + bytes(320 * 240)


def headers(sequence='1', generation='4', session='9'):
    return {'x-ftmcs-stream-generation': session, 'x-ftmcs-source-generation': generation,
            'x-ftmcs-source-sequence': sequence}


def stats(chunk=0, perf='on'):
    return ('camera profile: initialized=1 pending=0 perf=' + str(int(perf == 'on')) +
            ' qvga_div=8 raw_ring_kib=32 raw_chunk_requested=' + str(chunk) +
            ' direct_dma=0 dma_chunk=' + str(chunk or 15360) + ' dma_buffer=30720\n')


class PureTests(unittest.TestCase):
    def test_studio_json_and_plain_console_responses(self):
        self.assertEqual(c.decode_response(b'{"session":9}'), {'session': 9})
        self.assertEqual(c.decode_response(b'sensor test pattern squares: OK\n'), 'sensor test pattern squares: OK\n')

    def test_valid_identity_and_uint32_wrap(self):
        old = c.frame_identity(envelope(3), headers('4294967295'), 9)
        new = c.frame_identity(envelope(4), headers('0'), 9, old)
        self.assertEqual(new['sequence'], 0)

    def test_bad_identity_tokens(self):
        for value in (None, '-1', '1suffix', '1.0', '4294967296', True):
            with self.subTest(value=value), self.assertRaises(ValueError):
                c.frame_identity(envelope(), headers(value), 9)

    def test_repeated_restarted_and_reordered(self):
        old = c.frame_identity(envelope(5), headers('10'), 9)
        for capture, h in ((6, headers('10')), (6, headers('9')), (6, headers('11', '5')),
                           (5, headers('11')), (0, headers('11')), (6, headers('11', session='8'))):
            with self.subTest(capture=capture, headers=h), self.assertRaises(ValueError):
                c.frame_identity(envelope(capture), h, 9, old)

    def test_incomplete_or_wrong_format(self):
        for raw in (b'', envelope()[:-1], b'U' + envelope()[1:], b'V' + struct.pack('<I', 640) + envelope()[5:]):
            with self.assertRaises(ValueError):
                c.frame_identity(raw, headers(), 9)

    def test_profile_exact_geometry(self):
        for chunk in (0, 3840):
            for perf in ('on', 'off'):
                self.assertEqual(c.profile(stats(chunk, perf), chunk, perf)['dma_buffer'], '30720')

    def test_profile_malformed_duplicate_missing_mismatch(self):
        for text in (stats() + stats(), stats().replace('pending=0', 'pending=0x'),
                     stats().replace('pending=0', 'pending=0 pending=1'),
                     stats().replace('dma_buffer=30720', 'dma_buffer=32768'),
                     stats().replace('direct_dma=0', 'direct_dma=1'), ''):
            with self.subTest(text=text), self.assertRaises(ValueError):
                c.profile(text, 0, 'on')

    def test_off_readback(self):
        c.mode_off('mode: OFF (threshold=220)\n')
        c.profile('camera profile: initialized=0 pending=1\n', 0, 'on', 0)
        for text in ('', 'mode: LIVE_TRACK (x)\n', 'mode: OFF (x)\nmode: LIVE_TRACK (x)\n'):
            with self.assertRaises(ValueError): c.mode_off(text)

    def test_control_error_cannot_hide_behind_ok(self):
        c.command_ok('sensor test pattern squares: OK\n')
        c.command_ok('cam rawchunk 3840: OK (volatile)\r\n', 'cam rawchunk 3840')
        c.command_ok('sensor test pattern squares: OK\n', 'cam pattern squares')
        with self.assertRaises(ValueError):
            c.command_ok('sensor test pattern on: OK\n', 'cam pattern squares')
        for text in ('OK', 'FAILED\nother: OK\n', {'ok': True}, 'Error: rejected\nx: OK\n'):
            with self.assertRaises(ValueError): c.command_ok(text)

    def test_node_uniqueness(self):
        node = dict(node_id=2, online=True, port='net@192.168.1.2', ip_address='192.168.1.2')
        self.assertEqual(c.select_node([node], 2), node)
        for nodes in ([], [node, node], [node, dict(node, node_id=3)], [dict(node, online=False)]):
            with self.assertRaises(ValueError): c.select_node(nodes, 2)

    def test_health_identity_types(self):
        health = dict(ok=True, node_id=2, build_id='0123456789abcdef', uptime_us=3,
                      recovery_count=0, safe_boot=False)
        c.validate_health(health, 2, health['build_id'])
        for delta in ({'node_id': 1}, {'build_id': 'wrong'}, {'uptime_us': -1},
                      {'recovery_count': True}, {'safe_boot': True}):
            with self.assertRaises(ValueError): c.validate_health(health | delta, 2, health['build_id'])

    def test_exact_two_axis_comparison(self):
        reference = bytes((x // 40 + y // 30) % 8 * 30 for y in range(240) for x in range(320))
        result = c.compare_saved(reference, reference)
        self.assertTrue(result['matches_reference'])
        self.assertFalse(result['hardware_qualified'])
        changed = bytearray(reference); changed[99 * 320 + 17] ^= 1
        result = c.compare_saved(changed, reference)
        self.assertEqual(result['mismatching_pixels'], 1)
        self.assertEqual(result['mismatching_rows'], [99])
        swapped = reference[30*320:] + reference[:30*320]
        self.assertFalse(c.compare_saved(swapped, reference)['matches_reference'])

    def test_one_axis_cannot_be_reference(self):
        bars = bytes(x // 40 * 30 for y in range(240) for x in range(320))
        with self.assertRaises(ValueError): c.compare_saved(bars, bars)


if __name__ == '__main__':
    unittest.main()
