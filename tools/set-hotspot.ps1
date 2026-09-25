# set-hotspot.ps1 -Ssid <name> -PassFile <path> : reconfigure Windows Mobile Hotspot and restart it.
param([string]$Ssid, [string]$PassFile)
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
  Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 } | Select-Object -First 1
function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(30000) | Out-Null; $task.Result }
[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
$m = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager]::CreateFromConnectionProfile(
  [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile())
$c = $m.GetCurrentAccessPointConfiguration()
$c.Ssid = $Ssid
$c.Passphrase = (Get-Content $PassFile -Raw).Trim()
$action = [System.WindowsRuntimeSystemExtensions].GetMethods() |
  Where-Object { $_.Name -eq 'AsTask' -and -not $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 } | Select-Object -First 1
$action.Invoke($null, @($m.ConfigureAccessPointAsync($c))).Wait(30000) | Out-Null
if ($m.TetheringOperationalState -eq 'On') { Await ($m.StopTetheringAsync()) ([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult]) | Out-Null; Start-Sleep 3 }
$r = Await ($m.StartTetheringAsync()) ([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult])
"ssid=$($m.GetCurrentAccessPointConfiguration().Ssid) start=$($r.Status) state=$($m.TetheringOperationalState)"
