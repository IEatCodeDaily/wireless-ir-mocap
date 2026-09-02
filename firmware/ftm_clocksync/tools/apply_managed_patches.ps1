$ErrorActionPreference = "Continue"

$projectRoot = Split-Path -Parent $PSScriptRoot
$patchPaths = @(
    (Join-Path $projectRoot "patches\tinyusb-uvc-recovery.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-frame-safety.patch")
)

Push-Location $projectRoot
try {
    foreach ($patchPath in $patchPaths) {
        if (-not (Test-Path -LiteralPath $patchPath)) {
            throw "Missing managed-component patch: $patchPath"
        }
        & git apply --check --ignore-space-change --directory=firmware/ftm_clocksync $patchPath 2>$null
        if ($LASTEXITCODE -eq 0) {
            & git apply --ignore-space-change --directory=firmware/ftm_clocksync $patchPath
            if ($LASTEXITCODE -ne 0) {
                throw "Failed to apply $patchPath"
            }
            Write-Host "[managed-patches] applied $(Split-Path -Leaf $patchPath)"
            continue
        }
        & git apply --reverse --check --ignore-space-change --directory=firmware/ftm_clocksync $patchPath 2>$null
        if ($LASTEXITCODE -eq 0) {
            Write-Host "[managed-patches] $(Split-Path -Leaf $patchPath) already applied"
            continue
        }
        throw "Managed sources match neither base nor patched state for $patchPath. Re-resolve dependencies."
    }
}
finally {
    Pop-Location
}
