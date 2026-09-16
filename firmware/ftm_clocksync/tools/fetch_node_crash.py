"""Download a stored crash over authenticated Wi-Fi; never erase or reset it."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import time
from urllib.request import Request, urlopen


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--node', type=int, required=True)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[3]
    with urlopen('http://127.0.0.1:3001/api/nodes', timeout=5) as response:
        nodes = json.load(response)
    matches = [n for n in nodes if n.get('node_id') == args.node and n.get('online')]
    if len(matches) != 1:
        raise RuntimeError('Requested node must be uniquely online')
    ip = matches[0]['ip_address']
    with urlopen(f'http://{ip}:8082/health', timeout=5) as response:
        health = json.load(response)
    if health.get('node_id') != args.node:
        raise RuntimeError('Health identity differs from discovery')
    config = (repo/'firmware/ftm_clocksync/sdkconfig').read_text()
    token = json.loads(re.search(r'^CONFIG_FTMCS_OTA_TOKEN=(.+)$', config, re.M)[1])
    request = Request(f'http://{ip}:8082/crash', headers={'X-OTA-Token': token})
    with urlopen(request, timeout=20) as response:
        raw = response.read(65537)
    if not 20 <= len(raw) <= 65536 or int.from_bytes(raw[:4], 'little') != len(raw):
        raise RuntimeError('Crash dump length does not match partition/header bounds')
    output = repo/'test-output/crashes'/f'{time.time_ns()}-node{args.node}'
    output.mkdir(parents=True)
    (output/'coredump.bin').write_bytes(raw)
    (output/'health.json').write_text(json.dumps(health, indent=2))
    (output/'manifest.json').write_text(json.dumps({
        'node': args.node, 'bytes': len(raw), 'sha256': hashlib.sha256(raw).hexdigest(),
        'note': 'Stored dump may predate the running image. Decode with its matching archived ELF; validate checksum with esp-coredump.'
    }, indent=2))
    print(output)


if __name__ == '__main__':
    main()
