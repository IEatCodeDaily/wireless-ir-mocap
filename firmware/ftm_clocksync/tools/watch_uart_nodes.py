"""Watch CH343 UART boards; optionally install and qualify the pinned OTA repair.

Run with ESP-IDF Python (pyserial/esptool installed). Default is logging only.
--flash authorizes installation on --nodes; unplug/replug to retry a failed board.
Create test-output/uart-watch/STOP to exit after the active board completes.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import urllib.request

import serial
from serial.tools import list_ports

ROOT = Path(__file__).resolve().parents[3]
BUILD = ROOT / 'firmware/ftm_clocksync/build-perf'
OUT = ROOT / 'test-output/uart-watch'
BUILD_ID = 'fdb0d3b4ab514a2d'
BUNDLE = [
    ('0x0', 'bootloader/bootloader.bin', 'da2c9c54ffab00547bc0d7a954ca0aeeea4e2e505d20ade54815c6bf776eba50'),
    ('0x8000', 'partition_table/partition-table.bin', '4dad35b65604422f321a52f832c17e16e8ff0f14255a42b2a970976756fc1a03'),
    ('0xf000', 'ota_data_initial.bin', '7d2c7ac4888bfd75cd5f56e8d61f69595121183afc81556c876732fd3782c62f'),
    ('0x20000', 'ftm_clocksync.bin', '08cdfdf5d3ab96ce163cebd86461dc42500f05e3b5d21bf6aff2754da49e948a'),
]


def say(message):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), message, flush=True)


def api(path, data=None):
    req = urllib.request.Request('http://127.0.0.1:3001' + path, data=data, headers={'x-mocap-studio': '1'})
    with urllib.request.urlopen(req, timeout=8) as response:
        body = response.read().decode()
        try:
            return json.loads(body)
        except json.JSONDecodeError:
            return body


def open_uart(port):
    uart = serial.Serial(port=None, baudrate=115200, timeout=0.1)
    uart.dtr = False
    uart.rts = False
    uart.port = port
    uart.open()
    return uart


def read_uart(uart, log, seconds):
    deadline = time.monotonic() + seconds
    chunks = []
    while time.monotonic() < deadline:
        chunk = uart.read(8192)
        if chunk:
            log.write(chunk)
            log.flush()
            chunks.append(chunk)
    return b''.join(chunks).decode(errors='replace')


def identity(text):
    match = re.search(r'role=(NODE|RESPONDER) node_id=(\d+) leader_id=', text)
    if not match:
        raise RuntimeError('No confirmed ftm_clocksync UART identity; no flash performed')
    return int(match[2]), match[1]


def health(ip, node_id):
    with urllib.request.urlopen(f'http://{ip}:8082/health', timeout=3) as response:
        result = json.load(response)
    if result.get('node_id') != node_id or result.get('build_id') != BUILD_ID:
        raise RuntimeError('Health identity/build does not match repaired firmware')
    return result


def start_studio():
    studio = ROOT / 'mocap/studio'
    env = dict(os.environ, MOCAP_FRONTEND_DIR=str(studio / 'frontend/dist'))
    with (OUT / 'studio.stdout.log').open('ab') as stdout, (OUT / 'studio.stderr.log').open('ab') as stderr:
        subprocess.Popen([str(studio / 'target/release/studio-server.exe')], cwd=studio,
                         env=env, stdout=stdout, stderr=stderr,
                         creationflags=subprocess.CREATE_NO_WINDOW)


def handle(port, args):
    run = OUT / f'{time.time_ns()}-{port.device}'
    run.mkdir()
    restart_studio = False
    try:
        try:
            api('/api/health')
        except Exception:
            pass
        else:
            # Discovery otherwise races this watcher for the COM port.
            restart_studio = True
            api('/api/server/shutdown', b'')
            time.sleep(3)
        with (run / 'serial.log').open('ab') as log:
            with open_uart(port.device) as uart:
                read_uart(uart, log, 5)
                uart.write(b'\nstatus\n')
                node_id, role = identity(read_uart(uart, log, 3))
                say(f'IDENTIFIED node {node_id} ({role}) on {port.device}; UART log: {run}')
                if not args.flash:
                    while not (OUT / 'STOP').exists():
                        read_uart(uart, log, 1)
                    return
                if node_id not in args.nodes:
                    raise RuntimeError(f'Node {node_id} is outside --nodes; left unchanged')
                for receipt in sorted(OUT.glob('*/verified.json'), reverse=True):
                    previous = json.loads(receipt.read_text())
                    if (previous.get('node_id') == node_id and previous.get('role') == role
                            and previous.get('usb_serial') == port.serial_number
                            and previous.get('build_id') == BUILD_ID
                            and previous.get('ota_verified')):
                        try:
                            health(previous['ip'], node_id)
                        except Exception:
                            continue
                        say(f'DONE node {node_id}: repaired build reachable; prior UART + OTA proof: {receipt}')
                        return
            # Pin all four artifacts, including the partition contract; never erase NVS.
            for _, name, digest in BUNDLE:
                if hashlib.sha256((BUILD / name).read_bytes()).hexdigest() != digest:
                    raise RuntimeError(f'Bundle hash mismatch: {name}; refusing flash')
            base = [sys.executable, '-m', 'esptool', '--chip', 'esp32s3', '--port', port.device]
            probe = subprocess.run(base + ['flash_id'], capture_output=True, text=True, timeout=45)
            (run / 'flash-id.log').write_text(probe.stdout + probe.stderr)
            if probe.returncode or 'Detected flash size: 16MB' not in probe.stdout:
                raise RuntimeError('Expected ESP32-S3 / 16MB flash was not confirmed')
            say(f'FLASHING node {node_id}; leave it plugged in')
            command = base + ['--baud', '460800', '--before', 'default_reset', '--after', 'hard_reset',
                              'write_flash', '--flash_mode', 'dio', '--flash_freq', '80m', '--flash_size', '16MB']
            for address, name, _ in BUNDLE:
                command.extend([address, str(BUILD / name)])
            with (run / 'flash.log').open('w') as flash_log:
                subprocess.run(command, stdout=flash_log, stderr=subprocess.STDOUT, timeout=180, check=True)
            with open_uart(port.device) as uart:
                boot = read_uart(uart, log, 25)
                uart.write(b'\nstatus\n')
                after = identity(read_uart(uart, log, 3))
                if after != (node_id, role):
                    raise RuntimeError(f'Identity/role changed: {(node_id, role)} -> {after}')
                ips = re.findall(r'sta ip: ([\d.]+)', boot)
                if not ips:
                    raise RuntimeError('UART flash succeeded but no Wi-Fi IP observed; verification incomplete')
                ip = ips[-1]
                before = health(ip, node_id)
                say(f'UART VERIFIED node {node_id} at {ip}, build {BUILD_ID}; testing OTA')
                token = json.loads(re.search(r'^CONFIG_FTMCS_OTA_TOKEN=(.+)$',
                                  (BUILD.parent / 'sdkconfig').read_text(), re.M)[1])
                # Keep authentication out of process arguments and all saved logs.
                config = 'header = ' + json.dumps('X-OTA-Token: ' + token) + '\n'
                with (run / 'ota-response.json').open('wb') as response, (run / 'ota-transport.log').open('wb') as transport:
                    proc = subprocess.Popen(['curl.exe', '--config', '-', '--http1.0', '--fail-with-body',
                        '--silent', '--show-error', '--connect-timeout', '5', '--max-time', '180',
                        '--limit-rate', '24k', '-H', 'Expect:', '-H', 'Content-Type: application/octet-stream',
                        '--data-binary', '@' + str(BUILD / 'ftm_clocksync.bin'), f'http://{ip}:8082/ota'],
                        stdin=subprocess.PIPE, stdout=response, stderr=transport)
                    proc.stdin.write(config.encode())
                    proc.stdin.close()
                    ota_boot = ''
                    while proc.poll() is None:
                        ota_boot += read_uart(uart, log, 1)
                    ota_boot += read_uart(uart, log, 25)
                if proc.returncode:
                    raise RuntimeError('OTA upload failed; inspect ota-transport.log and serial.log')
                accepted = json.loads((run / 'ota-response.json').read_text())
                after_health = health(ip, node_id)
                uart.write(b'\nstatus\n')
                if identity(read_uart(uart, log, 3)) != (node_id, role):
                    raise RuntimeError('Post-OTA identity/role mismatch')
                if (not accepted.get('ok') or accepted.get('build_id') != BUILD_ID
                        or before['partition'] == after_health['partition']
                        or 'OTA image marked valid' not in ota_boot):
                    raise RuntimeError('OTA acceptance, slot switch or boot validation not confirmed')
                result = dict(node_id=node_id, role=role, port=port.device, usb_serial=port.serial_number,
                              build_id=BUILD_ID, ip=ip, uart_verified=True, ota_verified=True,
                              before=before, after=after_health)
                (run / 'verified.json').write_text(json.dumps(result, indent=2))
                say(f'DONE node {node_id}: UART + OTA verified, ID/role preserved. Ready for next board.')
    finally:
        if restart_studio:
            start_studio()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--flash', action='store_true')
    parser.add_argument('--nodes', nargs='+', type=int, default=[0, 1, 2, 3])
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    # Exclusive lock prevents two watchers competing for a serial port.
    import msvcrt
    with (OUT / 'watcher.lock').open('a+b') as lock:
        lock.seek(0)
        msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        (OUT / 'watcher.pid').write_text(str(os.getpid()))
        say(f'Watching CH343 UART devices; flash={args.flash}, allowed nodes={args.nodes}')
        seen = set()
        while not (OUT / 'STOP').exists():
            ports = [p for p in list_ports.comports() if (p.vid, p.pid) == (0x1A86, 0x55D3)]
            present = {(p.device, p.serial_number) for p in ports}
            seen.intersection_update(present)
            for port in ports:
                key = (port.device, port.serial_number)
                if key in seen:
                    continue
                seen.add(key)
                say(f'DETECTED {port.device} USB {port.serial_number}')
                try:
                    handle(port, args)
                except Exception as exc:
                    say(f'FAILED {port.device}: {exc}. Unplug/replug to retry; no automatic retry loop.')
            time.sleep(1)
        say('Watcher stopped')


if __name__ == '__main__':
    main()
