"""Small deterministic fixtures for the saved-event audit, without hardware."""
import copy
import unittest
from audit_tracking_events import audit_session, summarize


class TrackingAuditTests(unittest.TestCase):
    def events(self):
        return [dict(event='centroids', observed_monotonic=10 + i * .1,
                     payload=dict(camera_id=0, capture_us=1000000 + i * 100000,
                                  sequence=i, boot_nonce=4, host_stream_generation=7,
                                  width=1280, height=720)) for i in range(3)]

    def audit(self, events):
        return summarize(events, 0, 10, 11, 1280, 720)

    def test_exact_window_and_camera_scope(self):
        events = self.events()
        excluded = copy.deepcopy(events[-1])
        excluded['observed_monotonic'] = 11
        events.append(excluded)
        excluded = copy.deepcopy(events[0])
        excluded['payload']['camera_id'] = 1
        events.append(excluded)
        result = self.audit(events)
        self.assertEqual(result['errors'], [])
        self.assertEqual(result['distinct_capture_fps'], 3)

    def test_duplicate_capture_and_sequence(self):
        events = self.events()
        events[1]['payload'] = copy.deepcopy(events[0]['payload'])
        result = self.audit(events)
        self.assertTrue(result['errors'])
        self.assertEqual(result['duplicate_captures'], 1)
        self.assertEqual(result['duplicate_sequences'], 1)

    def test_sequence_wrap_is_valid(self):
        events = self.events()
        for event, sequence in zip(events, [0xfffffffe, 0xffffffff, 0]):
            event['payload']['sequence'] = sequence
        self.assertEqual(self.audit(events)['errors'], [])

    def test_sequence_gap_is_reported(self):
        events = self.events()
        events[2]['payload']['sequence'] = 4
        result = self.audit(events)
        self.assertEqual(result['errors'], [])
        self.assertEqual(result['sequence_gaps'], 2)

    def test_sequence_reorder_is_rejected(self):
        events = self.events()
        events[2]['payload']['sequence'] = 0xffffffff
        self.assertTrue(self.audit(events)['errors'])

    def test_capture_reorder_is_rejected(self):
        events = self.events()
        events[2]['payload']['capture_us'] = 999999
        self.assertTrue(self.audit(events)['errors'])

    def test_boot_generation_geometry_and_identity_fail_closed(self):
        for field, value in [('boot_nonce', 8), ('host_stream_generation', 9),
                             ('width', 640), ('height', 480), ('capture_us', 0),
                             ('sequence', 0x100000000), ('sequence', None)]:
            with self.subTest(field=field, value=value):
                events = self.events()
                events[-1]['payload'][field] = value
                self.assertTrue(self.audit(events)['errors'])

    def test_constant_transport_delay_cancels(self):
        events = self.events()
        result = self.audit(events)
        self.assertAlmostEqual(result['delivery_residual_p95_minus_median_ms'], 0)
        events[-1]['observed_monotonic'] += .050
        result = self.audit(events)
        self.assertGreater(result['delivery_residual_p95_minus_median_ms'], 40)

    def test_malformed_samples_cannot_disappear_from_window(self):
        for extra in [None, [], dict(event='centroids', payload=None),
                      dict(event='centroids', payload={'camera_id': False})]:
            with self.subTest(extra=extra):
                self.assertTrue(self.audit(self.events() + [extra])['errors'])
        for value in [None, '10.1', True, float('nan'), float('inf')]:
            with self.subTest(observed=value):
                events = self.events()
                events[1]['observed_monotonic'] = value
                self.assertTrue(self.audit(events)['errors'])

    def test_interval_and_observation_order(self):
        for start, end in [(10, 10), (11, 10), (float('nan'), 11), (10, float('inf'))]:
            self.assertTrue(summarize(self.events(), 0, start, end, 1280, 720)['errors'])
        events = self.events()
        events[1]['observed_monotonic'] = 10.3
        self.assertIn('Host observation timestamps reordered', self.audit(events)['errors'])

    def test_fixed_width_identity_bounds(self):
        for field, value in [('capture_us', 1 << 64), ('boot_nonce', -1),
                             ('boot_nonce', 1 << 32), ('host_stream_generation', -1),
                             ('host_stream_generation', 1 << 64), ('width', True)]:
            with self.subTest(field=field, value=value):
                events = self.events()
                for event in events:
                    event['payload'][field] = value
                self.assertTrue(self.audit(events)['errors'])

    def test_session_readback_is_unique_and_exact(self):
        stats = 'track: running=1 format=Y8 measured=8.00 frames=10 acquired=11 capture_fail=0 detector_overflow=0 tx_drop=0'
        def audit(mode='mode: OFF (threshold=220 width=10us gpio=41)', text=stats):
            return audit_session({'final_modes': {'0': mode}, 'camera_stats': {'0': text}}, 0)
        self.assertEqual(audit()[0], [])
        for mode in ['', 'mode: OFFLINE', 'mode: OFF -> LIVE_TRACK',
                     'mode: OFF\nmode: LIVE_TRACK', 'mode: OFF\nmode: OFF']:
            with self.subTest(mode=mode):
                self.assertTrue(audit(mode=mode)[0])
        for text in ['', stats + '\n' + stats, stats + ' detector_overflow=0',
                     stats.replace('detector_overflow=0', 'detector_overflow=0.5'),
                     stats.replace('detector_overflow=0', 'detector_overflow=1'),
                     stats.replace('frames=10', 'frames=4294967296'),
                     stats.replace(' acquired=11', ''), stats.replace('running=1', 'running=0')]:
            with self.subTest(stats=text):
                self.assertTrue(audit(text=text)[0])


if __name__ == '__main__':
    unittest.main()
