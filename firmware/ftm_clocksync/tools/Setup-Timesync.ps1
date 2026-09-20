param([switch]$ValidateOnly, [switch]$InPlace, [switch]$Elevated)
$ErrorActionPreference = 'Stop'
try {
    $kit = $PSScriptRoot
    & (Join-Path $kit 'Verify-Kit.ps1')
    $python = Join-Path $kit 'python/python.exe'
    $networkPath = Join-Path $kit 'private-config/network.json'
    $network = Get-Content -LiteralPath $networkPath -Raw | ConvertFrom-Json
    if (-not $network.ssid -or $network.password.Length -lt 8) { throw 'Invalid private hotspot configuration.' }
    & $python -m unittest discover -s (Join-Path $kit 'tools') -p test_timesync_tools.py
    if ($LASTEXITCODE -ne 0) { throw 'Bundled Python/tool self-test failed.' }
    if ($ValidateOnly) {
        Write-Host 'Kit, network configuration and bundled runtime validated. No system settings changed.'
        exit 0
    }
    if (-not $InPlace) {
        $version = (Get-FileHash -LiteralPath (Join-Path $kit 'MANIFEST.json')).Hash.Substring(0,12)
        $destination = Join-Path $env:LOCALAPPDATA "MocapTimesync\$version"
        New-Item -ItemType Directory -Path $destination -Force | Out-Null
        # Copy the manifest inventory only; never copy old recordings or delete user data.
        $manifest = Get-Content -LiteralPath (Join-Path $kit 'MANIFEST.json') -Raw | ConvertFrom-Json
        foreach ($entry in $manifest.files) {
            $target = Join-Path $destination $entry.path
            New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
            Copy-Item -LiteralPath (Join-Path $kit $entry.path) -Destination $target -Force
        }
        Copy-Item -LiteralPath (Join-Path $kit 'MANIFEST.json') -Destination $destination -Force
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $destination 'Setup-Timesync.ps1') -InPlace
        exit $LASTEXITCODE
    }
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) {
        if ($Elevated) { throw 'Administrator access was not granted.' }
        $arguments = '-NoProfile -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" -InPlace -Elevated'
        $child = Start-Process powershell.exe -Verb RunAs -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
        $summary = Join-Path $kit 'runs/setup-result.txt'
        if (Test-Path -LiteralPath $summary) { Get-Content -LiteralPath $summary }
        Write-Host "Logs and captures: $kit\runs"
        exit $child.ExitCode
    }
    New-Item -ItemType Directory -Path (Join-Path $kit 'runs') -Force | Out-Null
    $log = Join-Path $kit ('runs/setup-' + (Get-Date -Format yyyyMMdd-HHmmss) + '.log')
    Start-Transcript -Path $log | Out-Null
    Write-Host 'Configuring the test hotspot using this laptop current connection...'
    & (Join-Path $kit 'tools/Configure-TimesyncHotspot.ps1') -ConfigPath $networkPath -BackupPath (Join-Path $kit 'runs/previous-hotspot.private.json')
    $server = Join-Path $kit 'studio/target/release/studio-server.exe'
    $ruleName = 'MocapTimesync-DiscoveryRelay-' + (Get-FileHash -LiteralPath $server).Hash.Substring(0,12)
    if (-not (Get-NetFirewallRule -Name $ruleName -ErrorAction SilentlyContinue)) {
        New-NetFirewallRule -Name $ruleName -DisplayName 'Mocap time-sync discovery and relay' -Direction Inbound -Action Allow -Program $server -Protocol UDP -LocalPort 7778,7779 -RemoteAddress LocalSubnet -Profile Any | Out-Null
    } else {
        Get-NetFirewallRule -Name $ruleName | Set-NetFirewallRule -Enabled True -Action Allow -Program $server | Out-Null
    }
    $env:MOCAP_FRONTEND_DIR = Join-Path $kit 'studio/frontend/dist'
    $env:MOCAP_RECORDING_DIR = Join-Path $kit 'runs/recordings'
    # Do not accidentally connect to an unrelated process already using our API port.
    $listener = Get-NetTCPConnection -LocalPort 3001 -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($listener) {
        $owner = Get-Process -Id $listener.OwningProcess
        if ($owner.ProcessName -ne 'studio-server') { throw 'Port 3001 belongs to another application.' }
        Invoke-RestMethod http://127.0.0.1:3001/api/server/shutdown -Method Post -Headers @{ 'X-Mocap-Studio' = '1' } -TimeoutSec 5 | Out-Null
        for ($i=0; $i -lt 30 -and -not $owner.HasExited; $i++) { Start-Sleep -Milliseconds 100; $owner.Refresh() }
        if (-not $owner.HasExited) { throw 'Previous Studio did not stop. See setup log.' }
    }
    $process = Start-Process -FilePath $server -WorkingDirectory (Join-Path $kit 'studio') -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $kit 'runs/studio.stdout.log') -RedirectStandardError (Join-Path $kit 'runs/studio.stderr.log')
    $ready = $false
    for ($i=0; $i -lt 30; $i++) {
        $process.Refresh()
        if ($process.HasExited) { throw 'Studio exited; inspect runs/studio.stderr.log.' }
        try { $ready = (Invoke-RestMethod http://127.0.0.1:3001/api/health -TimeoutSec 1) -eq 'ok' } catch {}
        if ($ready) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $ready) { throw 'Studio API did not become ready.' }
    Start-Process 'http://127.0.0.1:3001/'
    $networkState = Get-NetIPAddress -AddressFamily IPv4 | Select-Object InterfaceAlias,IPAddress,PrefixLength
    $networkState | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $kit 'runs/network-addresses.json')
    Write-Host 'Studio is online. Waiting up to about 90 seconds for nodes and models...'
    $deadline = (Get-Date).AddSeconds(90)
    $passed = $false
    do {
        & $python (Join-Path $kit 'tools/prepare_timesync.py') --expect 0 1 2 --measure 0 1 --out (Join-Path $kit 'runs')
        if ($LASTEXITCODE -eq 0) { $passed = $true; break }
        if ((Get-Date) -ge $deadline) { break }
        Start-Sleep -Seconds 5
    } while ($true)
    $message = 'SOFTWARE STARTED; HARDWARE NOT READY. See runs/preflight evidence and the guide. Do not capture a passing result yet.'
    $code = 2
    if ($passed) {
        & $python (Join-Path $kit 'tools/prepare_timesync.py') --expect 0 1 2 --measure 0 1 --action arm --out (Join-Path $kit 'runs')
        if ($LASTEXITCODE -eq 0) {
            $message = 'READY FOR GPIO CAPTURE: nodes 0 and 1 armed. Use one analyzer, 1-2 MS/s, 60 seconds. Confirm 1 Hz edges. Firmware identity and optical timing are not validated by this check.'
            $code = 0
        }
    }
    $message | Set-Content -LiteralPath (Join-Path $kit 'runs/setup-result.txt')
    Write-Host $message
    Write-Host "Working directory: $kit"
    Stop-Transcript | Out-Null
    exit $code
} catch {
    $message = 'SETUP FAILED: ' + $_.Exception.Message
    Write-Host $message -ForegroundColor Red
    if ($InPlace) {
        New-Item -ItemType Directory -Path (Join-Path $PSScriptRoot 'runs') -Force | Out-Null
        $message | Set-Content -LiteralPath (Join-Path $PSScriptRoot 'runs/setup-result.txt')
    }
    try { Stop-Transcript -ErrorAction SilentlyContinue | Out-Null } catch {}
    exit 1
}
