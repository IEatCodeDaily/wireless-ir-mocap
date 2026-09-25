# hotspot-watchdog.ps1 - turn Windows Mobile Hotspot back on if it went off.
# The camera nodes live on this hotspot; when Windows drops it every node vanishes
# at once (seen 2026-09-25, PeerlessTimeoutEnabled already 0). Run every minute:
#   schtasks /create /tn "mocap hotspot watchdog" /sc minute /mo 1 /f /tr ^
#     "wscript.exe //B E:\Projects\wireless-ir-mocap\tools\hotspot-watchdog.vbs"
# Log: %TEMP%\hotspot-watchdog.log (only written when it had to act).
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
  Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 } |
  Select-Object -First 1
[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
$log = Join-Path $env:TEMP 'hotspot-watchdog.log'
$profile = [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile()
if (-not $profile) { "$(Get-Date -Format s) no upstream connection; cannot start hotspot" | Add-Content $log; exit 1 }
$manager = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager]::CreateFromConnectionProfile($profile)
if ($manager.TetheringOperationalState -eq 'On') { exit 0 }
$task = $asTask.MakeGenericMethod([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult]).Invoke($null, @($manager.StartTetheringAsync()))
$task.Wait(30000) | Out-Null
"$(Get-Date -Format s) hotspot was $($manager.TetheringOperationalState) before; start status=$($task.Result.Status)" | Add-Content $log
