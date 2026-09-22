"""Apply the explicit dependency-coupled Wi-Fi allocation experiment."""
import json
import re
import shutil
from pathlib import Path

config = Path('firmware/ftm_clocksync/sdkconfig')
source = config.read_text()
assert 'CONFIG_ESP_WIFI_DYNAMIC_TX_BUFFER_NUM=64' in source
assert '# CONFIG_SPIRAM_TRY_ALLOCATE_WIFI_LWIP is not set' in source
output = Path('test-output/fps-max/wifi-psram-config')
output.mkdir(exist_ok=True)
shutil.copy2(config, output/'sdkconfig.before-tx64')
settings = {'CONFIG_SPIRAM_TRY_ALLOCATE_WIFI_LWIP': 'y'}
for prefix in ['CONFIG_ESP_WIFI_', 'CONFIG_ESP32_WIFI_']:
    settings.update({prefix+'STATIC_TX_BUFFER': 'y', prefix+'DYNAMIC_TX_BUFFER': None,
                     prefix+'TX_BUFFER_TYPE': '0', prefix+'DYNAMIC_TX_BUFFER_NUM': None,
                     prefix+'STATIC_TX_BUFFER_NUM': '16', prefix+'CACHE_TX_BUFFER_NUM': '64',
                     prefix+'RX_BA_WIN': '16'})
for key, value in settings.items():
    pattern = r'^(?:' + re.escape(key) + r'=.*|# ' + re.escape(key) + r' is not set)$'
    replacement = f'{key}={value}' if value is not None else f'# {key} is not set'
    if re.search(pattern, source, flags=re.M):
        source = re.sub(pattern, replacement, source, flags=re.M)
    elif value is not None:
        source += '\n' + replacement + '\n'
config.write_text(source)
(output/'requested-settings.json').write_text(json.dumps(settings, indent=2)+'\n')
print('Prepared PSRAM-preferred Wi-Fi/LwIP, static TX16/cache64, required RX BA16; build and delta audit pending')
