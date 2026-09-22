"""Offline raw-chunk profile gates; never imports the hardware evaluator."""
import ast
import copy
import sys
import unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'firmware/ftm_clocksync/tools'))
from audit_fps_profiles import audit, audit_raw_chunk, parse_profile_fields

class RawChunkTests(unittest.TestCase):
    def profile(self,chunk=7680,ring=32):
        settings=dict(nodes=[2],mode='tracking',resolution='qvga',raw_dma='off',raw_chunk=chunk,raw_ring=ring,expected_raw_chunk=chunk or 15360)
        fields=dict(initialized='1',pending='0',raw_chunk_requested=str(chunk),raw_ring_kib=str(ring),direct_dma='0',dma_chunk=str(chunk or 15360),dma_buffer=str(((ring or 32)*1024//(chunk or 15360))*(chunk or 15360)))
        return settings,fields
    def test_all_supported_chunks_and_rings(self):
        for chunk in (0,3840,7680):
            for ring in (0,32,48,64):
                s,f=self.profile(chunk,ring)
                self.assertEqual(audit_raw_chunk(s,f),[])
                self.assertEqual(audit(dict(settings=s,camera_stats={'2':'camera profile: '+' '.join(k+'='+v for k,v in f.items())})),[])
    def test_rejects_malformed_numeric_tokens(self):
        s,f=self.profile()
        valid=' '.join(k+'='+v for k,v in f.items())
        for invalid in ('7680oops','7680.0','+7680','7680=1','7680,'):
            text=valid.replace('dma_chunk=7680','dma_chunk='+invalid)
            with self.subTest(invalid=invalid):
                with self.assertRaises(ValueError):parse_profile_fields(text)
                self.assertTrue(audit(dict(settings=s,camera_stats={'2':'camera profile: '+text})))
    def test_rejects_duplicate_even_when_final_value_matches(self):
        s,f=self.profile()
        valid=' '.join(k+'='+v for k,v in f.items())
        for token in ('dma_chunk=15360','dma_chunk=7680','raw_chunk_requested=3840'):
            text=token+' '+valid
            with self.subTest(token=token):
                with self.assertRaises(ValueError):parse_profile_fields(text)
                self.assertTrue(audit(dict(settings=s,camera_stats={'2':'camera profile: '+text})))
    def test_legacy_signed_core_and_whitespace(self):
        self.assertEqual(parse_profile_fields('initialized=1 pending=0 task_core=-1  buffers=2'),
                         dict(initialized='1',pending='0',task_core='-1',buffers='2'))
        for text in ('','unknown','dma_chunk =7680'):
            with self.assertRaises(ValueError):parse_profile_fields(text)
    def test_requested_not_actual(self):
        s,f=self.profile();f['dma_chunk']='15360';self.assertTrue(audit_raw_chunk(s,f))
    def test_actual_not_requested(self):
        s,f=self.profile();f['raw_chunk_requested']='3840';self.assertTrue(audit_raw_chunk(s,f))
    def test_missing_request_readback(self):
        s,f=self.profile();del f['raw_chunk_requested'];self.assertTrue(audit_raw_chunk(s,f))
    def test_capacity_rounding(self):
        s,f=self.profile();f['dma_buffer']='32768';self.assertTrue(audit_raw_chunk(s,f))
    def test_conflicting_expected_or_ring(self):
        s,f=self.profile();s['expected_raw_chunk']=3840;self.assertTrue(audit_raw_chunk(s,f))
        s,f=self.profile();f['raw_ring_kib']='64';self.assertTrue(audit_raw_chunk(s,f))
    def test_nonzero_scope_and_direct_dma(self):
        for key,value in [('mode','preview'),('resolution','vga'),('raw_dma','on')]:
            s,f=self.profile();s[key]=value;self.assertTrue(audit_raw_chunk(s,f))
        s,f=self.profile();f['direct_dma']='1';self.assertTrue(audit_raw_chunk(s,f))
    def test_legacy_omitted_unchanged(self):
        self.assertEqual(audit_raw_chunk({},{}),[])
        self.assertEqual(audit(dict(settings={'nodes':[2]},camera_stats={'2':'camera profile: initialized=1 pending=0'})),[])
    def test_consistent_high_resolution_measurement_clock(self):
        source=(ROOT/'firmware/ftm_clocksync/tools/test_live_pipeline.py').read_text()
        tree=ast.parse(source)
        clocks=[n.func.attr for n in ast.walk(tree) if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute) and isinstance(n.func.value,ast.Name) and n.func.value.id=='time']
        self.assertNotIn('monotonic',clocks)
        self.assertGreater(clocks.count('perf_counter'),10)
        self.assertIn("'measurement_clock'",source)
        self.assertIn("time.get_clock_info('perf_counter')",source)
    def test_hardware_sources_parse_without_import(self):
        for name in ('test_live_pipeline.py','check_raw_sensor_matrix.py'):
            tree=ast.parse((ROOT/'firmware/ftm_clocksync/tools'/name).read_text())
            calls=[n for n in ast.walk(tree) if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute) and n.func.attr=='add_argument' and n.args and isinstance(n.args[0],ast.Constant) and n.args[0].value=='--raw-chunk']
            self.assertEqual(len(calls),1)
            self.assertEqual(ast.literal_eval(next(k.value for k in calls[0].keywords if k.arg=='choices')),[0,3840,7680])

if __name__=='__main__':unittest.main()
