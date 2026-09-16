import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import analyze_timesync as analyzer
import prepare_timesync as prepare


class AnalysisTests(unittest.TestCase):
    def test_initial_high_is_not_an_observed_rising_edge(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'capture.csv'
            path.write_text('time,value\n0,1\n0.05,0\n1,1\n1.05,0\n')
            self.assertEqual(analyzer.parse_edges(path, None), [1.0])

    def run_capture(self, offset, count=40, period=1):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, shift in [('a', 0), ('b', offset)]:
                (root / f'{name}.csv').write_text('time,value\n' + ''.join(
                    f'{i * period + shift},1\n{i * period + shift + .05},0\n' for i in range(count)))
            args = ['analyzer', '--channel', f'a={root / "a.csv"}', '--channel', f'b={root / "b.csv"}']
            with patch.object(sys, 'argv', args), contextlib.redirect_stdout(io.StringIO()):
                return analyzer.main()

    def test_half_millisecond_passes_correct_units(self):
        self.assertEqual(self.run_capture(.0005), 0)

    def test_two_milliseconds_fails(self):
        self.assertEqual(self.run_capture(.002), 1)

    def test_missing_data_is_inconclusive(self):
        self.assertEqual(self.run_capture(.0005, count=2), 2)

    def test_old_fifty_second_pulse_cadence_fails(self):
        self.assertEqual(self.run_capture(.0005, period=51), 1)


class PreflightTests(unittest.TestCase):
    def run_preflight(self, missing=False, invalid=False, fail_arm=False, check_build=False, wrong_build=False, reference=False, bad_bridge=False):
        calls = []
        modes = {0: 'OFF', 1: 'OFF', 2: 'OFF'}
        def fake(base, route, body=None):
            calls.append((route, body))
            if route == 'health': return 'ok'
            if route == 'nodes/refresh':
                return [{'node_id': n, 'port': str(n), 'ip_address': f'192.168.137.{n+2}'} for n in range(2 if missing else 3)]
            n = int(route.split('/')[1])
            cmd = body['cmd']
            if cmd == 'status':
                role = 'RESPONDER' if n == 2 else 'NODE'
                return f'role={role} node_id={n}\nmodel: valid={0 if invalid or (reference and n == 2) else 1}'
            if cmd == 'mode':
                clock = f'\nclock_source=wifi_mac clock_ready={0 if bad_bridge else 1} reference={int(n == 2)}' if reference or bad_bridge else ''
                return 'mode: ' + modes[n] + clock
            if cmd == 'mode 1hz --nomesh':
                if fail_arm and n == 1: raise OSError('lost node')
                modes[n] = '1HZ'
            if cmd == 'mode off --nomesh': modes[n] = 'OFF'
            return 'ok'
        with tempfile.TemporaryDirectory() as tmp:
            args = ['prepare', '--expect', '0', '1', '2', '--measure', '0', '1', '--action', 'arm', '--out', tmp]
            # Explicit fixture identity also isolates tests from a packaged
            # firmware/identity.json next to the tools.
            args += ['--expected-build', 'expected']
            if reference:
                args += ['--measure', '0', '1', '2']
            def fake_health(url, **kwargs):
                node = int(url.split(':8082')[0].rsplit('.', 1)[1]) - 2
                return io.BytesIO(json.dumps({'node_id': node, 'build_id': 'old' if wrong_build else 'expected'}).encode())
            with patch.object(sys, 'argv', args), patch.object(prepare, 'api', fake), patch.object(prepare.urllib.request, 'urlopen', fake_health), contextlib.redirect_stdout(io.StringIO()):
                code = prepare.main()
            report = json.loads(next(Path(tmp).glob('*/preflight.json')).read_text())
        return code, calls, modes, report

    def test_arms_only_measured_nodes(self):
        code, _, modes, _ = self.run_preflight()
        self.assertEqual(code, 0)
        self.assertEqual(modes, {0: '1HZ', 1: '1HZ', 2: 'OFF'})

    def test_missing_or_invalid_nodes_prevent_arming(self):
        for options in ({'missing': True}, {'invalid': True}):
            code, calls, _, _ = self.run_preflight(**options)
            self.assertEqual(code, 2)
            self.assertFalse(any(body and body.get('cmd') == 'mode 1hz --nomesh' for _, body in calls))

    def test_partial_arm_rolls_back(self):
        code, _, modes, report = self.run_preflight(fail_arm=True)
        self.assertEqual(code, 2)
        self.assertEqual(modes, {0: 'OFF', 1: 'OFF', 2: 'OFF'})
        self.assertFalse(report['software_ready'])

    def test_firmware_mismatch_prevents_arming_even_with_valid_models(self):
        code, calls, modes, _ = self.run_preflight(check_build=True, wrong_build=True)
        self.assertEqual(code, 2)
        self.assertFalse(any(body and body.get('cmd') == 'mode 1hz --nomesh' for _, body in calls))
        self.assertEqual(modes, {0: 'OFF', 1: 'OFF', 2: 'OFF'})

    def test_matching_firmware_allows_arming(self):
        self.assertEqual(self.run_preflight(check_build=True)[0], 0)

    def test_responder_uses_ready_reference_without_fake_initiator_model(self):
        code, _, modes, report = self.run_preflight(reference=True)
        self.assertEqual(code, 0)
        self.assertEqual(modes[2], '1HZ')
        self.assertFalse(report['nodes'][2]['model_valid'])
        self.assertTrue(report['nodes'][2]['pulse_ready'])

    def test_invalid_clock_bridge_blocks_even_valid_model(self):
        code, _, modes, _ = self.run_preflight(bad_bridge=True)
        self.assertEqual(code, 2)
        self.assertEqual(modes, {0: 'OFF', 1: 'OFF', 2: 'OFF'})


if __name__ == '__main__':
    unittest.main()
