"""Assemble a private Windows x64 handoff kit from existing verified builds."""
import argparse
import datetime
import hashlib
import json
from pathlib import Path
import shutil
import subprocess


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('destination', type=Path)
    ap.add_argument('--network-config', type=Path, required=True, help='Private exported original hotspot settings')
    ap.add_argument('--python-runtime', type=Path, required=True, help='Extracted Python 3.12.4 x64 embeddable package')
    args = ap.parse_args()
    root = Path(__file__).resolve().parents[3]
    kit = args.destination.resolve()
    kit.mkdir(parents=True, exist_ok=False)
    shutil.copytree(args.python_runtime, kit / 'python')
    (kit / 'python/python312._pth').write_text('python312.zip\n.\n../tools\n', encoding='utf-8')

    def copy(src, relative):
        target = kit / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root / src, target)

    studio = Path('mocap/studio')
    copy(studio / 'target/release/studio-server.exe', 'studio/target/release/studio-server.exe')
    for dll in (root / studio / 'target/release').glob('*.dll'):
        copy(dll, Path('studio/target/release') / dll.name)
    copy(studio / 'launch-studio.ps1', 'studio/launch-studio.ps1')
    shutil.copytree(root / studio / 'frontend/dist', kit / 'studio/frontend/dist')
    for name in ['prepare_timesync.py', 'analyze_timesync.py', 'test_timesync_tools.py']:
        copy(Path('firmware/ftm_clocksync/tools') / name, Path('tools') / name)
    copy('docs/TIMESYNC_LAPTOP_GUIDE.md', 'docs/TIMESYNC_LAPTOP_GUIDE.md')
    copy('docs/OTA_REPAIR_2026-09-08.md', 'docs/OTA_REPAIR_2026-09-08.md')
    copy('firmware/ftm_clocksync/tools/Setup-Timesync.ps1', 'Setup-Timesync.ps1')
    copy('firmware/ftm_clocksync/tools/Configure-TimesyncHotspot.ps1', 'tools/Configure-TimesyncHotspot.ps1')
    fw = Path('firmware/ftm_clocksync')
    for name in ['ftm_clocksync.bin', 'bootloader/bootloader.bin', 'partition_table/partition-table.bin',
                 'ota_data_initial.bin', 'flash_args', 'project_description.json']:
        copy(fw / 'build-perf' / name, Path('firmware') / name)
    # ESP-IDF's image descriptor stores the SHA-256 of the linked ELF file.
    elf_hash = hashlib.sha256((root / fw / 'build-perf/ftm_clocksync.elf').read_bytes()).hexdigest()
    (kit / 'firmware/identity.json').write_text(json.dumps({'build_id': elf_hash[:16], 'elf_sha256': elf_hash}, indent=2), encoding='utf-8')
    # Private, exact configuration, including network defaults; never publish kit.
    copy(fw / 'sdkconfig', 'private-config/sdkconfig')
    shutil.copy2(args.network_config, kit / 'private-config/network.json')
    if (root / fw / 'dependencies.lock').exists():
        copy(fw / 'dependencies.lock', 'private-config/dependencies.lock')
    tracked = subprocess.check_output(['git', 'ls-files', '-z'], cwd=root).decode().split('\0')
    added = ['docs/CURRENT_STATUS.md', 'docs/KNOWN_ISSUES.md', 'docs/TESTING.md',
             'docs/TIMESYNC_LAPTOP_GUIDE.md', 'docs/OTA_REPAIR_2026-09-08.md',
             *[str(Path('firmware/ftm_clocksync/tools') / n) for n in
               ['prepare_timesync.py', 'test_timesync_tools.py', 'package_timesync.py',
                'Setup-Timesync.ps1', 'Configure-TimesyncHotspot.ps1']]]
    for relative in set(tracked + added):
        if relative and (root / relative).is_file():
            copy(relative, Path('source') / relative)
    (kit / 'Start-Timesync.ps1').write_text('''$ErrorActionPreference = 'Stop'
$env:MOCAP_FRONTEND_DIR = Join-Path $PSScriptRoot 'studio/frontend/dist'
$env:MOCAP_RECORDING_DIR = Join-Path $PSScriptRoot 'runs/recordings'
& (Join-Path $PSScriptRoot 'studio/launch-studio.ps1')
''', encoding='utf-8')
    (kit / 'Verify-Kit.ps1').write_text('''$ErrorActionPreference = 'Stop'
$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'MANIFEST.json') -Raw | ConvertFrom-Json
foreach ($file in $manifest.files) {
    $path = Join-Path $PSScriptRoot $file.path
    if (-not (Test-Path -LiteralPath $path)) { throw "Missing: $($file.path)" }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLower() -ne $file.sha256) {
        throw "Hash mismatch: $($file.path)"
    }
}
Write-Host "Verified $($manifest.files.Count) kit files. Hardware readiness still requires preflight and capture."
''', encoding='utf-8')
    (kit / 'RUN.cmd').write_text('@echo off\r\npowershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Setup-Timesync.ps1"\r\nset "MOCAP_SETUP_EXIT=%ERRORLEVEL%"\r\necho Setup exit code: %MOCAP_SETUP_EXIT%\r\npause\r\nexit /b %MOCAP_SETUP_EXIT%\r\n', encoding='ascii')
    (kit / 'START-HERE.txt').write_text('PRIVATE KIT: includes firmware and network configuration.\nExtract the entire ZIP, then run RUN.cmd. Accept the Windows administrator prompt.\nNo Python/Node/Rust install required. See docs/TIMESYNC_LAPTOP_GUIDE.md.\nOTA receiver repair verified on node 0; nodes 1-3 need UART migration. See docs/OTA_REPAIR_2026-09-08.md.\n', encoding='utf-8')
    (kit / 'CODEX-PROMPT.txt').write_text('Set up my time-sync test on this Windows laptop using the attached or locally synced timesync-laptop-kit-20260908-one-command.zip. Locate it in Downloads or my OneDrive handoff folder, extract it if needed, read docs/TIMESYNC_LAPTOP_GUIDE.md, then run Setup-Timesync.ps1 with Windows PowerShell. The setup is authorized to copy the kit to LocalAppData, recreate the saved 2.4 GHz test hotspot using this laptop current uplink, add the scoped Studio firewall rule, start Studio, discover nodes 0 1 2, and arm measured nodes 0 1 only after preflight passes. Use the bundled Python. Do not rely on the original laptop, old drive letters, IP addresses, upstream network, or installed build tools. Preserve raw logs and captures. If Windows requires administrator approval, let me handle that prompt. If hardware or firmware is not ready, identify the exact blocker and continue software preparation; do not claim a completed physical test. The OTA receiver repair is verified on node 0; nodes 1-3 still need one-time UART migration. Verify current inventory before proceeding. Keep private-config and credentials private.\n', encoding='utf-8')
    manifest = {'created_utc': datetime.datetime.now(datetime.timezone.utc).isoformat(),
                'base_revision': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root).decode().strip(),
                'source': 'Local working snapshot including uncommitted edits; not upstream release',
                'hardware_verified': False, 'files': []}
    for path in sorted(kit.rglob('*')):
        if path.is_file():
            manifest['files'].append({'path': path.relative_to(kit).as_posix(), 'bytes': path.stat().st_size,
                                      'sha256': hashlib.sha256(path.read_bytes()).hexdigest()})
    (kit / 'MANIFEST.json').write_text(json.dumps(manifest, indent=2), encoding='utf-8')
    print(kit)


if __name__ == '__main__':
    main()
