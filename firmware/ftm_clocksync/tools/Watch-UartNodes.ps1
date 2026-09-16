param([switch]$Stop, [switch]$LogOnly)
$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$outputDir = Join-Path $repoRoot 'test-output/uart-watch'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
$stopFile = Join-Path $outputDir 'STOP'
if ($Stop) {
    Set-Content -LiteralPath $stopFile -Value 'Stop after current board completes'
    Write-Output 'Stop requested; any active flash and verification will finish first.'
    exit
}
$pythonPath = Get-ChildItem -Path "$env:USERPROFILE/.espressif/python_env/*/Scripts/python.exe" |
    Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
if (-not $pythonPath) { throw 'ESP-IDF Python with pyserial and esptool is required.' }
$pidFile = Join-Path $outputDir 'watcher.pid'
if (Test-Path $pidFile) {
    $existingPid = [int](Get-Content $pidFile)
    $existing = Get-CimInstance Win32_Process -Filter "ProcessId=$existingPid"
    if ($existing -and $existing.CommandLine -like '*watch_uart_nodes.py*') {
        Write-Output "Watcher already running (PID $existingPid). Log: $outputDir/watcher.log"
        exit
    }
}
Remove-Item -LiteralPath $stopFile -ErrorAction SilentlyContinue
$watchArgs = '-u firmware/ftm_clocksync/tools/watch_uart_nodes.py'
if (-not $LogOnly) { $watchArgs += ' --flash --nodes 1 2 3' }
$process = Start-Process -FilePath $pythonPath -ArgumentList $watchArgs -WorkingDirectory $repoRoot -WindowStyle Hidden -PassThru -RedirectStandardOutput "$outputDir/watcher.log" -RedirectStandardError "$outputDir/watcher-errors.log"
Write-Output "UART watcher started (PID $($process.Id)). Log: $outputDir/watcher.log"
