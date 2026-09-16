"""Offline regression of benchmark qualification; no hardware access."""
from io import BytesIO
import struct
import unittest
from PIL import Image
from pipeline_frame_metrics import validate_frame, summarize_frames, health_regressions


def envelope(marker=b'U', dimensions=(320, 240), payload=None):
    if payload is None:
        output = BytesIO()
        Image.new('RGB', dimensions, (10, 20, 30)).save(output, format='JPEG')
        payload = output.getvalue()
    return marker + struct.pack('<IIQQ', *dimensions, 0, 0) + payload


class FrameTests(unittest.TestCase):
    def test_all_requested_resolutions(self):
        for name, dimensions in [('qvga', (320,240)), ('vga',(640,480)),
                                 ('hd',(1280,720)), ('sxga',(1280,1024)), ('fhd',(1920,1080))]:
            self.assertEqual(validate_frame(envelope(dimensions=dimensions), name), dimensions)

    def test_wrong_resolution_even_with_valid_jpeg(self):
        with self.assertRaises(ValueError):
            validate_frame(envelope(), 'hd')

    def test_wrong_payload_geometry(self):
        raw = bytearray(envelope())
        struct.pack_into('<II', raw, 1, 640, 480)
        with self.assertRaises(ValueError):
            validate_frame(bytes(raw), 'vga')

    def test_corruption_truncation_and_format(self):
        for raw in [b'', envelope()[:-4], envelope(payload=b'\xff\xd8nonsense\xff\xd9'), envelope(marker=b'J')]:
            with self.assertRaises((ValueError, OSError)):
                validate_frame(raw, 'qvga')

    def test_raw_exact_length(self):
        raw = envelope(b'V', payload=bytes(320*240))
        self.assertEqual(validate_frame(raw, 'qvga', True), (320,240))
        for invalid in [raw[:-1], raw+b'0']:
            with self.assertRaises(ValueError):
                validate_frame(invalid, 'qvga', True)

    def test_window_duplicates_wrap_restart_and_loss(self):
        def sample(t, seq, generation=1):
            return {'observed_monotonic':t, 'bytes':100,
                    'headers':{'X-Ftmcs-Stream-Generation':str(generation), 'X-Ftmcs-Source-Sequence':str(seq)}}
        samples = [sample(9, 55), sample(10, 0xfffffffe), sample(10.1, 0xffffffff),
                   sample(10.2, 0), sample(10.3, 0), sample(10.4, 3),
                   sample(10.5, 0, 2), sample(10.6, 1, 2), sample(11, 2, 2)]
        result = summarize_frames(samples, 10, 11)
        self.assertEqual(result['unique_fps'], 6)
        self.assertEqual(result['duplicate_responses'], 1)
        self.assertEqual(result['sequence_gaps'], 2)
        self.assertEqual(result['generations'], 2)
        self.assertEqual(result['valid_envelope_bytes'], 600)

    def test_missing_identity_cannot_count_as_a_frame(self):
        result = summarize_frames([{'observed_monotonic':1, 'bytes':100, 'headers':{}}], 0, 2)
        self.assertEqual(result['unique_frames'], 0)
        self.assertEqual(result['missing_identity'], 1)

    def test_reboot_within_one_preview_session_has_distinct_identity(self):
        samples=[{'observed_monotonic':i,'bytes':100,'headers':{
            'x-ftmcs-stream-generation':'5','x-ftmcs-source-generation':str(i),
            'x-ftmcs-source-sequence':'0'}} for i in (1,2)]
        result=summarize_frames(samples,0,3)
        self.assertEqual(result['unique_frames'],2)
        self.assertEqual(result['generations'],2)

    def test_reset_hidden_by_larger_final_uptime(self):
        before = dict(uptime_us=10_000_000, recovery_count=0, build_id='same',
                      request_start_monotonic=100, request_end_monotonic=100.01)
        after = dict(before, uptime_us=70_000_000, request_start_monotonic=160, request_end_monotonic=160.01)
        self.assertEqual(health_regressions(before,after), [])
        # Reboot 20s into a 60s run: final uptime is 40s, greater than 10s.
        after['uptime_us'] = 40_000_000
        self.assertTrue(health_regressions(before,after))
        self.assertTrue(health_regressions({},after))

    def test_new_sequences_cannot_hide_reused_camera_frames(self):
        samples=[{'observed_monotonic':i,'bytes':100,'capture_us':stamp,'headers':{
            'x-ftmcs-source-generation':'1','x-ftmcs-source-sequence':str(i)}}
            for i,stamp in enumerate((100,200,200,150,0))]
        result=summarize_frames(samples,0,5)
        self.assertEqual(result['duplicate_capture_timestamps'],1)
        self.assertEqual(result['reordered_capture_timestamps'],1)
        self.assertEqual(result['missing_capture_timestamp'],1)

    def test_capture_epoch_may_restart_with_source_generation(self):
        samples=[{'observed_monotonic':i,'bytes':100,'capture_us':100,'headers':{
            'x-ftmcs-source-generation':str(i),'x-ftmcs-source-sequence':'1'}} for i in (1,2)]
        result=summarize_frames(samples,0,3)
        self.assertEqual(result['duplicate_capture_timestamps'],0)
        self.assertEqual(result['reordered_capture_timestamps'],0)


if __name__ == '__main__':
    unittest.main()
