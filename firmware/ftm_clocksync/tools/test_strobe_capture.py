import csv
from pathlib import Path
import tempfile
import unittest
from analyze_strobe_capture import analyze


class CaptureMetricsTests(unittest.TestCase):
    def test_explicit_startup_guard_retains_raw_counts_and_later_outlier(self):
        with tempfile.TemporaryDirectory() as temp:
            path=Path(temp)/'digital.csv'
            path.write_text('Time [s],Channel 0,Channel 1\n'
                '0,0,0\n0.000128,1,1\n0.045,0,0\n'
                '1,1,0\n1.00001,1,1\n1.05,0,1\n1.05001,0,0\n'
                '2,1,0\n2.005,1,1\n2.05,0,1\n2.055,0,0\n')
            raw=analyze(path,[0,1]); guarded=analyze(path,[0,1],.001)
            self.assertEqual(raw['channels']['0']['qualified_pulses'],3)
            self.assertEqual(guarded['channels']['0']['raw_rising_edges'],3)
            self.assertEqual(guarded['channels']['0']['qualified_pulses'],2)
            self.assertEqual(guarded['startup_excluded_complete_high_pulses'][0],1)
            self.assertAlmostEqual(guarded['pairs']['0-1']['offset_b_minus_a_us']['maximum'],5000)

    def test_known_offset_and_glitch_are_reported_separately(self):
        events=[(0,0,0)]
        for second in range(1,5):
            events += [(second,0,1),(second+.050,0,0),
                       (second+.000010,1,1),(second+.050010,1,0)]
        events += [(4.2,1,1),(4.200001,1,0)]
        with tempfile.TemporaryDirectory() as temp:
            path=Path(temp)/'digital.csv'
            values=[0,0]
            with path.open('w',newline='') as f:
                writer=csv.writer(f);writer.writerow(['Time [s]','Channel 0','Channel 1'])
                for t,ch,value in sorted(events):
                    values[ch]=value;writer.writerow([t,*values])
            result=analyze(path,[0,1])
        self.assertEqual(result['channels']['1']['qualified_pulses'],4)
        self.assertEqual(result['channels']['1']['rejected_high_pulses'],1)
        self.assertFalse(result['signal_clean'])
        self.assertAlmostEqual(result['pairs']['0-1']['offset_b_minus_a_us']['mean'],10,places=6)
        self.assertAlmostEqual(result['pairs']['0-1']['detrended_jitter_us']['std'],0,places=6)


if __name__=='__main__': unittest.main()
