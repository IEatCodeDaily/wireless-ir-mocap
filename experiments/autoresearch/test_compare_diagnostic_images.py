"""Offline structural regression fixtures; no hardware or report rewrites."""
import unittest
from compare_diagnostic_images import EXPECTED, normalize_settings, options, pair_rows


class DiagnosticComparisonTests(unittest.TestCase):
    def rows(self, build='a' * 16):
        return [dict(mode=mode, resolution=res, node=0, build_id=build,
                     device_identity={'node_id': 0, 'ip_address': '192.0.2.1', 'role': 'NODE'},
                     normalized_options={'--seconds': ['30'], '--raw-vco': ['0']},
                     settings={'mode': mode, 'resolution': res, 'nodes': [0], 'seconds': 30,
                               'raw_vco': 0, 'expected_build_id': build}) for mode, res in EXPECTED]

    def test_pair_by_mode_resolution_allow_build_only(self):
        pairs = pair_rows(self.rows(), list(reversed(self.rows('b' * 16))))
        self.assertEqual([(a['mode'], a['resolution']) for a, _ in pairs], EXPECTED)
        self.assertEqual(len(pairs), 8)

    def test_missing_duplicate_or_foreign_mode_fails(self):
        for rows in [self.rows()[:-1], self.rows() + [self.rows()[0]],
                     self.rows()[:-1] + [dict(self.rows()[-1], resolution='uxga')]]:
            with self.subTest(rows=len(rows)):
                with self.assertRaises(ValueError):
                    pair_rows(self.rows(), rows)

    def test_settings_and_plan_controls_cannot_normalize_away(self):
        self.assertEqual(normalize_settings({'expected_build_id': 'x', 'raw_vco': 0}), {'raw_vco': 0})
        for target in ['settings', 'normalized_options']:
            rows = self.rows()
            rows[0][target]['raw_vco' if target == 'settings' else '--raw-vco'] = 360
            with self.assertRaises(ValueError):
                pair_rows(self.rows(), rows)

    def test_node_ip_role_and_within_plan_build_consistency(self):
        for field, value in [('node', 1), ('build_id', 'b' * 16)]:
            rows = self.rows()
            rows[0][field] = value
            with self.assertRaises(ValueError):
                pair_rows(self.rows(), rows)
        for field, value in [('ip_address', '192.0.2.2'), ('role', 'RESPONDER')]:
            rows = self.rows()
            rows[0]['device_identity'][field] = value
            with self.assertRaises(ValueError):
                pair_rows(self.rows(), rows)

    def test_argv_duplicate_and_orphan_rejected(self):
        self.assertEqual(options(['--nodes', '0', '--no-analyzer']), {'--nodes': ['0'], '--no-analyzer': []})
        for argv in [['0', '--nodes'], ['--nodes', '0', '--nodes', '1']]:
            with self.assertRaises(ValueError):
                options(argv)


if __name__ == '__main__':
    unittest.main()
