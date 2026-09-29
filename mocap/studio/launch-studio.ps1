$ErrorActionPreference = "Stop"

$studioRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$frontend = Join-Path $studioRoot "frontend\dist\index.html"
$release = Join-Path $studioRoot "target\release\studio-server.exe"
$debug = Join-Path $studioRoot "target\debug\studio-server.exe"
$server = if (Test-Path -LiteralPath $release) { $release } else { $debug }

function Start-StudioHotspot {
    # The nodes use Windows Mobile Hotspot as their control/camera LAN. Windows
    # may turn it off after a period with no clients, which previously left the
    # Studio healthy on :3001 but made every node look dead. Windows PowerShell
    # can access the WinRT tethering API directly; failure is non-fatal so the
    # web UI can still start and report the missing network dependency.
    $hotspotScript = @'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
function Await-WinRt($operation, [Type]$resultType) {
    $method = [System.WindowsRuntimeSystemExtensions].GetMethods() |
        Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 } |
        Select-Object -First 1
    $task = $method.MakeGenericMethod($resultType).Invoke($null, @($operation))
    $task.Wait()
    $task.Result
}
[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
$profile = [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile()
if ($null -eq $profile) { throw 'No Internet connection profile is available' }
$manager = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager]::CreateFromConnectionProfile($profile)
if ($manager.TetheringOperationalState -ne 'On') {
    $result = Await-WinRt ($manager.StartTetheringAsync()) ([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult])
    if ($result.Status -ne 'Success') {
        throw "Mobile Hotspot failed: $($result.Status) $($result.AdditionalErrorMessage)"
    }
}
'@
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($hotspotScript))
    $windowsPowerShell = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
    & $windowsPowerShell -NoProfile -NonInteractive -EncodedCommand $encoded | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Could not start Windows Mobile Hotspot; Studio will still start."
    }
}

if (-not (Test-Path -LiteralPath $frontend)) {
    throw "Frontend build missing at $frontend. Run pnpm build in frontend first."
}
if (-not (Test-Path -LiteralPath $server)) {
    throw "Studio server missing. Run cargo build -p studio-server first."
}

Start-StudioHotspot

# Ask the previous server to close its DirectShow graphs before exiting. A
# forced parent kill can otherwise orphan ffmpeg.exe with the UVC handle open.
$previous = @(Get-Process -Name "studio-server" -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith((Join-Path $studioRoot "target")) })
if ($previous.Count -gt 0) {
    try {
        Invoke-WebRequest "http://127.0.0.1:3001/api/server/shutdown" `
            -Method Post -Headers @{ "X-Mocap-Studio" = "1" } -UseBasicParsing -TimeoutSec 3 | Out-Null
    } catch {
        try {
            Invoke-WebRequest "http://127.0.0.1:3001/api/camera/stop" `
                -Method Post -Headers @{ "X-Mocap-Studio" = "1" } -UseBasicParsing -TimeoutSec 3 | Out-Null
        } catch {}
    }
    for ($attempt = 0; $attempt -lt 30 -and ($previous | Where-Object { -not $_.HasExited }); $attempt++) {
        Start-Sleep -Milliseconds 100
        $previous | ForEach-Object { $_.Refresh() }
    }
    $previous | Where-Object { -not $_.HasExited } | Stop-Process -Force
}

$process = Start-Process -FilePath $server -ArgumentList "--headless" `
    -WorkingDirectory $studioRoot `
    -WindowStyle Hidden `
    -PassThru

$ready = $false
for ($attempt = 0; $attempt -lt 100; $attempt++) {
    Start-Sleep -Milliseconds 100
    $process.Refresh()
    if ($process.HasExited) {
        throw "Mocap Studio server exited during startup with code $($process.ExitCode)."
    }
    try {
        if ((Invoke-WebRequest "http://127.0.0.1:3001/api/health" -UseBasicParsing -TimeoutSec 1).StatusCode -eq 200) {
            $ready = $true
            break
        }
    } catch {}
}
if (-not $ready) {
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    throw "Mocap Studio did not become ready on port 3001 within 10 seconds."
}

Start-Process "http://127.0.0.1:3001/"
Write-Host "Mocap Studio is running at http://127.0.0.1:3001/ (PID $($process.Id))"
