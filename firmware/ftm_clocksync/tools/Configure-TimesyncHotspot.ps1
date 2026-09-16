param([string]$ConfigPath, [string]$BackupPath, [switch]$ExportOnly)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
function Await-Operation($operation, [Type]$resultType) {
    $method = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 } | Select-Object -First 1
    $task = $method.MakeGenericMethod($resultType).Invoke($null, @($operation))
    if (-not $task.Wait(30000)) { throw 'Hotspot operation timed out.' }
    $task.Result
}
function Await-Action($action) {
    $method = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and -not $_.IsGenericMethod -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' } | Select-Object -First 1
    $task = $method.Invoke($null, @($action))
    if (-not $task.Wait(30000)) { throw 'Hotspot configuration timed out.' }
}
[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.NetworkOperatorTetheringAccessPointConfiguration,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
[Windows.Networking.NetworkOperators.TetheringWiFiBand,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime] | Out-Null
$profile = [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile()
if (-not $profile) {
    # Some Windows sessions report no preferred profile while the Ethernet
    # profile itself still reports InternetAccess. Use it only when unique.
    $connected = @([Windows.Networking.Connectivity.NetworkInformation]::GetConnectionProfiles() | Where-Object { [string]$_.GetNetworkConnectivityLevel() -eq 'InternetAccess' })
    if ($connected.Count -eq 1) { $profile = $connected[0] }
}
if (-not $profile) { throw 'Connect this laptop to Wi-Fi or Ethernet first; Windows needs an internet connection profile for Mobile Hotspot.' }
$manager = [Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager]::CreateFromConnectionProfile($profile)
$current = $manager.GetCurrentAccessPointConfiguration()
if ($ExportOnly) {
    @{ssid=$current.Ssid; password=$current.Passphrase; band='TwoPointFourGigahertz'; source='original laptop hotspot'} | ConvertTo-Json | Set-Content -LiteralPath $ConfigPath -Encoding UTF8
    Write-Host 'Saved private hotspot configuration (credentials not printed).'
    return
}
$wanted = Get-Content -LiteralPath $ConfigPath -Raw | ConvertFrom-Json
if (-not $wanted.ssid -or $wanted.password.Length -lt 8) { throw 'Invalid private network configuration.' }
if ($BackupPath -and -not (Test-Path -LiteralPath $BackupPath)) {
    @{ssid=$current.Ssid; password=$current.Passphrase; band=[string]$current.Band; wasOn=($manager.TetheringOperationalState -eq 'On')} | ConvertTo-Json | Set-Content -LiteralPath $BackupPath -Encoding UTF8
}
if ($current.Ssid -ne $wanted.ssid -or $current.Passphrase -ne $wanted.password -or [string]$current.Band -ne 'TwoPointFourGigahertz') {
    if ($manager.TetheringOperationalState -eq 'On') {
        $result = Await-Operation ($manager.StopTetheringAsync()) ([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult])
        if ($result.Status -ne 'Success') { throw "Cannot stop existing hotspot: $($result.Status)" }
    }
    $config = New-Object Windows.Networking.NetworkOperators.NetworkOperatorTetheringAccessPointConfiguration
    $config.Ssid = $wanted.ssid
    $config.Passphrase = $wanted.password
    $config.Band = [Windows.Networking.NetworkOperators.TetheringWiFiBand]::TwoPointFourGigahertz
    Await-Action ($manager.ConfigureAccessPointAsync($config))
}
if ($manager.TetheringOperationalState -ne 'On') {
    $result = Await-Operation ($manager.StartTetheringAsync()) ([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult])
    if ($result.Status -ne 'Success') { throw "Cannot start 2.4 GHz hotspot: $($result.Status). Check adapter support and Windows internet-sharing policy." }
}
$verified = $manager.GetCurrentAccessPointConfiguration()
if ($verified.Ssid -ne $wanted.ssid -or $verified.Passphrase -ne $wanted.password -or [string]$verified.Band -ne 'TwoPointFourGigahertz') { throw 'Hotspot configuration readback mismatch.' }
Write-Host 'Test hotspot is on at 2.4 GHz. Uplink and IP addresses are selected on this laptop.'
