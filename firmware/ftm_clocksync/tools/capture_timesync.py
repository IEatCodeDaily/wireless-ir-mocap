"""Background Saleae capture, optionally identify one node during acquisition."""
import argparse
from datetime import datetime
import json
from pathlib import Path
import time
from urllib.parse import quote
from urllib.request import Request, urlopen
from saleae import automation

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--seconds', type=float, default=35)
parser.add_argument('--identify', type=int)
parser.add_argument('--rate', type=int, default=24_000_000)
parser.add_argument('--channels', type=int, nargs='+', default=[0,1,2,3])
parser.add_argument('--out', type=Path, default=Path('test-output/timesync-captures'))
args = parser.parse_args()
folder = args.out.resolve() / (datetime.now().strftime('%Y%m%d-%H%M%S') +
                             (f'-identify{args.identify}' if args.identify is not None else '-sync'))
folder.mkdir(parents=True)
with automation.Manager.connect(address='127.0.0.1', port=10430, connect_timeout_seconds=4) as manager:
    devices = manager.get_devices(include_simulation_devices=False)
    if len(devices) != 1:
        raise RuntimeError('Expected exactly one physical analyzer')
    config = automation.LogicDeviceConfiguration(enabled_digital_channels=args.channels, digital_sample_rate=args.rate)
    with manager.start_capture(device_id=devices[0].device_id, device_configuration=config,
            capture_configuration=automation.CaptureConfiguration(
                capture_mode=automation.TimedCaptureMode(duration_seconds=args.seconds))) as capture:
        if args.identify is not None:
            with urlopen('http://127.0.0.1:3001/api/nodes', timeout=10) as response:
                nodes = json.load(response)
            node = next(n for n in nodes if n['node_id'] == args.identify)
            time.sleep(.3)
            request = Request('http://127.0.0.1:3001/api/nodes/' + quote(node['port'], safe='') + '/command',
                              data=b'{"cmd":"identify"}', headers={'Content-Type': 'application/json',
                                                                        'x-mocap-studio': '1'})
            with urlopen(request, timeout=10) as response:
                (folder / 'command.txt').write_bytes(response.read())
        capture.wait()
        capture.save_capture(filepath=str(folder / 'capture.sal'))
        capture.export_raw_data_csv(directory=str(folder), digital_channels=args.channels)
(folder / 'capture.json').write_text(json.dumps(dict(device=devices[0].device_id,
    rate=args.rate, seconds=args.seconds, channels=args.channels, identify_node=args.identify), indent=2))
print(folder, flush=True)
