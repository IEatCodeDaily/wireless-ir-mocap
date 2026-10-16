$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$patchPaths = @(
    (Join-Path $projectRoot "patches\tinyusb-uvc-recovery.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-frame-safety.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-task-placement.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-frame-guard.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-jpeg-dma-batch.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-cooperative-stop.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-raw-dma-control.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-dma-cache-alignment.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-raw-dma-ring.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-pipeline-counters.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-eof-trace.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-checked-teardown.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-deferred-eof.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-deferred-content.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-startup-vsync.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-teardown-disconnect.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-dma-before-start.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-real-vsync-start.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-guard-diag.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-row-progress.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-vsync-hw-stamp.patch"),
    (Join-Path $projectRoot "patches\esp32-camera-static-dma-ring.patch")
)

# Validate overlapping layers in a temporary copy before writing any source.
# The IDF environment provides Python; no git reset or dependency re-resolution.
$helper = Join-Path $PSScriptRoot "managed_patch_layers.py"
& python $helper --project-root $projectRoot --patches @patchPaths
if ($LASTEXITCODE -ne 0) {
    throw "Managed patch layer validation/installation failed; inspect the reported conflict."
}
