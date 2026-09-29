# Build a portable Mocap Studio folder + zip: one exe that serves the API and the UI.
#   powershell -ExecutionPolicy Bypass -File mocap\studio\package-portable.ps1
# Output: mocap\studio\target\portable\mocap-studio\ (run mocap-studio.exe) and mocap-studio-windows.zip
# ponytail: smoke test at the end runs the packaged exe from its own folder; it is the regression check.
$ErrorActionPreference = "Stop"
$studio = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $studio "target\portable\mocap-studio"

Push-Location (Join-Path $studio "frontend")
if (-not (Test-Path node_modules)) { npm ci; if ($LASTEXITCODE) { throw "npm ci failed" } }
npm run build; if ($LASTEXITCODE) { throw "frontend build failed" }
Pop-Location
Push-Location $studio
cargo build --release -p studio-server; if ($LASTEXITCODE) { throw "server build failed" }
Pop-Location

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force (Join-Path $out "frontend") | Out-Null
Copy-Item (Join-Path $studio "target\release\studio-server.exe") (Join-Path $out "mocap-studio.exe")
Copy-Item -Recurse (Join-Path $studio "frontend\dist") (Join-Path $out "frontend\dist")
# No calibrations/extrinsics: each rig is calibrated on site; intrinsics are re-read from the cameras.

# Smoke test: packaged exe (--headless) must serve the UI and API from its own folder.
$env:MOCAP_SERVER_ADDR = "127.0.0.1:3097"
$p = Start-Process -FilePath (Join-Path $out "mocap-studio.exe") -ArgumentList "--headless" -WorkingDirectory $env:TEMP -PassThru -WindowStyle Hidden
try {
    Start-Sleep 6
    $ui = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:3097/"
    $api = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:3097/api/health" -Headers @{ "x-mocap-studio" = "1" }
    $cal = Invoke-RestMethod "http://127.0.0.1:3097/api/calibration" -Headers @{ "x-mocap-studio" = "1" }
    if ($ui.Content -notmatch "<div id=`"root`"" -or $api.StatusCode -ne 200) { throw "smoke test failed" }
    if ($cal.intrinsics.Count -ne 0 -or $null -ne $cal.extrinsics) { throw "package leaked this machine's calibration" }
    Write-Host "smoke test ok: UI + API served from $out"
} finally { Stop-Process -Id $p.Id -Force; Remove-Item Env:MOCAP_SERVER_ADDR }

$zip = Join-Path $studio "target\portable\mocap-studio-windows.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path $out -DestinationPath $zip
Write-Host "packaged $zip"
