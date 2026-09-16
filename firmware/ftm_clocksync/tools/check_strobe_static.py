"""Capture deliberately constant GPIO41 levels to check acquisition-start edges."""
import csv
import json
from datetime import datetime
from pathlib import Path
from saleae import automation
from run_timing_methods import api, screenshot
from urllib.parse import quote

root = (Path('test-output/timing-static') / datetime.now().strftime('%Y%m%d-%H%M%S')).resolve()
root.mkdir(parents=True)
nodes = sorted(api('nodes/refresh', {}), key=lambda n: n.get('node_id', -1))
nodes = [n for n in nodes if n.get('node_id') in [0, 1, 2, 3] and n.get('online')]
if [n['node_id'] for n in nodes] != [0, 1, 2, 3]:
    raise RuntimeError('Need four unique online nodes')
def fleet(cmd):
    return {str(n['node_id']): api('nodes/' + quote(n['port'], safe='') + '/command', {'cmd': cmd}) for n in nodes}
results = {}
try:
    results['stopped'] = fleet('mode off --nomesh')
    with automation.Manager.connect(address='127.0.0.1', port=10430) as manager:
        devices = manager.get_devices(include_simulation_devices=False)
        if len(devices) != 1:
            raise RuntimeError('Expected one analyzer')
        for level in ['low', 'high']:
            folder = root / level
            folder.mkdir()
            replies = fleet('timing pin ' + level)
            results[level] = {'commands': replies}
            if any('ERROR' in str(reply) for reply in replies.values()):
                raise RuntimeError(str(replies))
            with manager.start_capture(device_id=devices[0].device_id,
                    device_configuration=automation.LogicDeviceConfiguration(
                        enabled_digital_channels=[0, 1, 2, 3], digital_sample_rate=16000000),
                    capture_configuration=automation.CaptureConfiguration(
                        capture_mode=automation.TimedCaptureMode(duration_seconds=3))) as cap:
                cap.wait()
                cap.save_capture(filepath=str(folder / 'capture.sal'))
                cap.export_raw_data_csv(directory=str(folder), digital_channels=[0, 1, 2, 3])
                screenshot(folder, 'logic-completed')
            with (folder / 'digital.csv').open() as f:
                results[level]['rows'] = list(csv.DictReader(f))
finally:
    results['restored_low'] = fleet('timing pin low')
    (root / 'result.json').write_text(json.dumps(results, indent=2))
    print(root, flush=True)
