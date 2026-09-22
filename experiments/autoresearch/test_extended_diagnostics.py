"""Host-only adversarial fixtures for saved diagnostic readbacks."""
import unittest
from summarize_extended_diagnostics import parse_snapshot


COUNTERS = ('capture counters: enabled=1 time_us=1234 vsync_events=12 eof=15 '
            'event_overflow=0 started=11 no_buffer=0 raw_size_reject=3 queue_replace=0 returned=8')
REJECTS = ('capture rejects: last_bytes=61440 expected_bytes=76800 chunk_bytes=15360 '
           'eof_chunks=4 empty=1 short_one_chunk=2 other=0')
AGES = ('track: running=1 frames=10\ntrack source: saved source statistics\n'
        'track timing us: saved timing statistics\n'
        'track age us: ready=200/300/150.00 send_start=300/400/250.00 samples=9 invalid=1 '
        '(last/max/mean; software capture-start to task milestones, not exposure or delivery)')


class ExtendedDiagnosticsTests(unittest.TestCase):
    def snapshot(self, counters=COUNTERS, rejects=REJECTS, ages=AGES):
        return parse_snapshot('\n'.join((counters, rejects, ages)))

    def test_valid_unclipped_ages_and_reject_class(self):
        result = self.snapshot(ages=AGES.replace('200/300/150.00', '70000/90000/75000.00')
                               .replace('300/400/250.00', '80000/100000/85000.00'))
        self.assertEqual(result['errors'], [])
        self.assertEqual(result['tracking_age']['ready_us']['last'], 70000)
        self.assertEqual(result['capture']['last_classification'], 'short_one_chunk')

    def test_older_firmware_is_absent_not_zero(self):
        result = parse_snapshot('camera profile: initialized=1\n' + COUNTERS)
        self.assertEqual(result['errors'], [])
        self.assertEqual(result['capture']['status'], 'absent_on_older_build')
        self.assertNotIn('ready_us', result['tracking_age'])
        self.assertTrue(parse_snapshot('')['errors'])

    def test_reject_total_is_modular_and_same_snapshot(self):
        result = self.snapshot(counters=COUNTERS.replace('raw_size_reject=3', 'raw_size_reject=1'),
                               rejects=REJECTS.replace('empty=1', 'empty=4294967295'))
        self.assertEqual(result['errors'], [])
        self.assertTrue(self.snapshot(counters=COUNTERS + '\nother snapshot')['errors'])
        self.assertTrue(self.snapshot(rejects=REJECTS.replace('other=0', 'other=1'))['errors'])

    def test_reject_geometry_and_classes(self):
        self.assertEqual(self.snapshot(rejects=REJECTS.replace('last_bytes=61440', 'last_bytes=0'))
                         ['capture']['last_classification'], 'empty')
        for replacement in ['last_bytes=76800', 'last_bytes=-1', 'last_bytes=1.0']:
            self.assertTrue(self.snapshot(rejects=REJECTS.replace('last_bytes=61440', replacement))['errors'])
        self.assertTrue(self.snapshot(rejects=REJECTS.replace('chunk_bytes=15360', 'chunk_bytes=0'))['errors'])

    def test_zero_initial_reject_snapshot(self):
        rejects = 'capture rejects: last_bytes=0 expected_bytes=0 chunk_bytes=0 eof_chunks=0 empty=0 short_one_chunk=0 other=0'
        result = self.snapshot(counters=COUNTERS.replace('raw_size_reject=3', 'raw_size_reject=0'), rejects=rejects)
        self.assertEqual(result['errors'], [])
        self.assertEqual(result['capture']['last_classification'], 'no_recorded_rejection')

    def test_malformed_duplicate_unknown_or_missing_fields(self):
        for rejects in [REJECTS + ' other=0', REJECTS + ' extra=0', REJECTS.replace(' other=0', ''),
                        REJECTS.replace('other=0', 'other=0junk'), REJECTS + '\n' + REJECTS,
                        REJECTS.replace(': ', ':'), REJECTS.replace('empty=1', 'empty=4294967296')]:
            with self.subTest(rejects=rejects):
                self.assertTrue(self.snapshot(rejects=rejects)['errors'])
        self.assertTrue(self.snapshot(counters=COUNTERS + '\n' + COUNTERS)['errors'])

    def test_age_order_bounds_samples_and_format(self):
        for old, new in [('200/300/150.00', '500/600/550.00'),
                         ('200/300/150.00', '200/300/301.00'),
                         ('200/300/150.00', '400/300/150.00'),
                         ('200/300/150.00', '200/300/nan'),
                         ('200/300/150.00', '-1/300/150.00'),
                         ('samples=9', 'samples=8'), ('samples=9', 'samples=4294967296'),
                         ('invalid=1', 'invalid=-1'), ('invalid=1', 'invalid=1 invalid=1'),
                         ('frames=10', 'frames=10 frames=10'),
                         ('track timing us:', 'interrupted snapshot:'),
                         ('track age us: ', 'track age us:')]:
            with self.subTest(old=old, new=new):
                self.assertTrue(self.snapshot(ages=AGES.replace(old, new))['errors'])
        self.assertTrue(self.snapshot(ages=AGES + '\n' + AGES)['errors'])

    def test_zero_samples_and_invalid_frames(self):
        ages = AGES.replace('samples=9 invalid=1', 'samples=0 invalid=10')
        self.assertTrue(self.snapshot(ages=ages)['errors'])
        ages = ages.replace('200/300/150.00', '0/0/0.00').replace('300/400/250.00', '0/0/0.00')
        self.assertEqual(self.snapshot(ages=ages)['errors'], [])

    def test_stopped_tracking_age_is_explicitly_historical(self):
        result = self.snapshot(ages=AGES.replace('running=1', 'running=0'))
        self.assertEqual(result['errors'], [])
        self.assertFalse(result['tracking_age']['running'])
        self.assertIn('historical', result['tracking_age']['scope'])
        self.assertTrue(self.snapshot(ages=AGES.replace('running=1', 'running=2'))['errors'])


if __name__ == '__main__':
    unittest.main()
