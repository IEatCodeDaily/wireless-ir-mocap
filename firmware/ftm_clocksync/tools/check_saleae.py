"""Query Saleae's local API; optionally acquire an unwired USB smoke capture.

Requires logic2-automation. Enable Automation Server in the existing Logic app.
Does not launch/close Logic, activate windows, or inject desktop input.
"""
import argparse
from dataclasses import asdict
from datetime import datetime, timezone
import json
from pathlib import Path
import sys

from saleae import automation


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', type=int, default=10430)
    parser.add_argument('--smoke', action='store_true', help='Capture one second on D0-D2; not a synchronization test')
    parser.add_argument('--rate', type=int, default=2_000_000)
    parser.add_argument('--device-id')
    parser.add_argument('--out', type=Path, default=Path('test-output/saleae-checks'))
    args = parser.parse_args()
    folder = args.out.resolve() / datetime.now().strftime('%Y%m%d-%H%M%S-%f')
    folder.mkdir(parents=True)
    report = {'time_utc': datetime.now(timezone.utc).isoformat(), 'probe_wiring': 'not connected',
              'synchronization_test': False, 'errors': []}
    try:
        with automation.Manager.connect(address='127.0.0.1', port=args.port, connect_timeout_seconds=4) as manager:
            report['app'] = asdict(manager.get_app_info())
            devices = manager.get_devices(include_simulation_devices=False)
            report['devices'] = [asdict(device) for device in devices]
            if not devices:
                raise RuntimeError('No physical analyzer returned by Logic')
            if args.smoke:
                candidates = [d for d in devices if not args.device_id or d.device_id == args.device_id]
                if len(candidates) != 1:
                    raise RuntimeError('Choose one physical analyzer with --device-id')
                config = automation.LogicDeviceConfiguration(enabled_digital_channels=[0, 1, 2], digital_sample_rate=args.rate)
                with manager.start_capture(device_id=candidates[0].device_id,
                                           device_configuration=config,
                                           capture_configuration=automation.CaptureConfiguration(
                                               capture_mode=automation.TimedCaptureMode(duration_seconds=1))) as capture:
                    capture.wait()
                    capture.save_capture(filepath=str(folder / 'unwired-usb-smoke.sal'))
                    capture.export_raw_data_csv(directory=str(folder), digital_channels=[0, 1, 2])
                report['usb_capture_completed'] = True
                report['digital_sample_rate'] = args.rate
                report['note'] = 'Unwired input levels/noise are not timing evidence. Acquisition and export only.'
    except Exception as error:
        report['errors'].append(f'{type(error).__name__}: {error}')
    encoded = json.dumps(report, indent=2, default=str)
    (folder / 'check.json').write_text(encoded, encoding='utf-8')
    print(encoded)
    print('Saved:', folder)
    return 1 if report['errors'] else 0


if __name__ == '__main__':
    sys.exit(main())
