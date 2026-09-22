"""Synthetic adversarial fixtures, not asserted OV5640 output samples."""
import unittest
from raw_square_pattern_validator import compare, reference_summary


class SquarePatternPrototypeTests(unittest.TestCase):
    width, height = 32, 24

    def squares(self):
        # Deliberately asymmetric synthetic tiles; these intensities and this
        # layout are NOT claimed to match the OV5640 pattern generator.
        return bytes(20 + ((x // 4 + 3 * (y // 4)) % 8) * 28
                     for y in range(self.height) for x in range(self.width))

    def check(self, candidate):
        return compare(self.squares(), candidate, self.width, self.height)

    def test_exact_reference_matches_but_is_unqualified(self):
        result = self.check(self.squares())
        self.assertTrue(result['matches_reference'])
        self.assertFalse(result['hardware_qualified'])
        self.assertGreater(result['reference']['identical_row_pairs'], 0)

    def test_single_row_move_duplication_and_tile_band_swap(self):
        rows = [self.squares()[y * self.width:(y + 1) * self.width] for y in range(self.height)]
        cases = []
        changed = rows.copy(); changed[0], changed[4] = changed[4], changed[0]; cases.append(changed)
        changed = rows.copy(); changed[4] = changed[0]; cases.append(changed)
        changed = rows.copy(); changed[:4], changed[4:8] = changed[4:8], changed[:4]; cases.append(changed)
        for changed in cases:
            with self.subTest(rows=changed[:1]):
                self.assertFalse(self.check(b''.join(changed))['matches_reference'])

    def test_one_pixel_corruption_is_not_hidden_by_averages(self):
        changed = bytearray(self.squares()); changed[101] ^= 1
        result = self.check(changed)
        self.assertEqual(result['mismatching_pixels'], 1)
        self.assertFalse(result['matches_reference'])

    def test_orientation_is_not_guessed_or_aligned_away(self):
        rows = [self.squares()[y * self.width:(y + 1) * self.width] for y in range(self.height)]
        for changed in [b''.join(reversed(rows)), b''.join(row[::-1] for row in rows), self.squares()[1:] + self.squares()[:1]]:
            self.assertFalse(self.check(changed)['matches_reference'])

    def test_vertical_bars_are_uninformative_about_row_order(self):
        bars = bytes(x // 4 * 28 for x in range(self.width)) * self.height
        with self.assertRaises(ValueError):
            reference_summary(bars, self.width, self.height)
        with self.assertRaises(ValueError):
            reference_summary(bytes([128]) * len(bars), self.width, self.height)

    def test_identical_row_swaps_are_explicit_blind_spot(self):
        rows = [self.squares()[y * self.width:(y + 1) * self.width] for y in range(self.height)]
        rows[0], rows[1] = rows[1], rows[0]
        result = self.check(b''.join(rows))
        self.assertTrue(result['matches_reference'])
        self.assertIn('identical rows', result['limitations'])

    def test_incomplete_or_malformed_frame_rejected(self):
        for frame in [self.squares()[:-1], self.squares() + b'\x00', list(self.squares())]:
            with self.assertRaises(ValueError):
                self.check(frame)
        for width, height in [(True, 24), (32, 0), (1, 768)]:
            with self.assertRaises(ValueError):
                compare(self.squares(), self.squares(), width, height)


if __name__ == '__main__':
    unittest.main()
