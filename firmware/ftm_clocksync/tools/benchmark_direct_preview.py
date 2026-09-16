"""Compatibility entry point: benchmark preview exclusively through Studio UDP.

The earlier direct-TCP diagnostic is retained with its historical test evidence.
"""
import argparse
import subprocess
import sys
from pathlib import Path

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--resolution',choices=['qvga','vga','hd','sxga','fhd'],required=True)
p.add_argument('--seconds',type=float,default=30)
a=p.parse_args()
raise SystemExit(subprocess.call([sys.executable,str(Path(__file__).with_name('test_live_pipeline.py')),
    '--mode','preview','--transport','udp','--no-analyzer','--resolution',a.resolution,
    '--seconds',str(a.seconds)]))
