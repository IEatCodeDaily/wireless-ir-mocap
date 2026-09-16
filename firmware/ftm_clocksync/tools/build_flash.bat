@echo off
REM ============================================================================
REM  build_flash.bat -- build and flash the UNIFIED ftm_clocksync image.
REM
REM  One firmware for every board. Role is elected dynamically: the lowest
REM  live node_id becomes the hub. This builds one image
REM  and flashes it to one or more ports.
REM
REM  Usage (from an ESP-IDF CMD window, or it sources ftmcs_env.bat itself):
REM     build_flash.bat                  build only
REM     build_flash.bat flash COM6       build + flash to COM6
REM     build_flash.bat flash COM6 COM7  build + flash to COM6 and COM7
REM     build_flash.bat flash            build + flash to the default ports
REM
REM  Defaults: COM6 COM7 (override by passing ports after 'flash').
REM  After flashing, assign each board a node_id over its serial console:
REM     ftmcs> node_id 0     (or any unique id; lowest live id is elected hub)
REM     ftmcs> restart
REM     ftmcs> node_id 1     (on each initiator)
REM     ftmcs> restart
REM ============================================================================

setlocal enabledelayedexpansion

if "%IDF_PATH%"=="" (
    echo [build_flash] IDF_PATH not set; sourcing tools\ftmcs_env.bat
    call "%~dp0ftmcs_env.bat"
)
if "%IDF_PATH%"=="" (
    echo [build_flash] ERROR: could not set up ESP-IDF environment.
    echo              Edit tools\ftmcs_env.bat to point at your IDF/tools install.
    exit /b 1
)

set "ACTION=%~1"
if "%ACTION%"=="" set "ACTION=build"
set "BUILD_DIR=build-perf"

cd /d "%~dp0\.."
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0apply_managed_patches.ps1"
if errorlevel 1 (
    echo [build_flash] MANAGED COMPONENT PATCH FAILED
    exit /b 1
)

echo ===== build (unified image) =====
REM Use the canonical project sdkconfig. Pointing SDKCONFIG inside build\ made
REM IDF preserve a stale generated copy. The checked-in root configuration is
REM the canonical source for the qualified 20 MHz camera XCLK, bulk UVC mode,
REM and the per-resolution descriptor limits.
REM Windows intermittently terminates parallel Xtensa compiler children without
REM diagnostics (the same symptom as the reported missing-DLL errors). Configure
REM through IDF, then invoke Ninja with one job for deterministic compilation.
REM Refresh Kconfig even for an existing build directory; new pin options must
REM not compile against a stale generated sdkconfig.h.
python "%IDF_PATH%\tools\idf.py" -B "%BUILD_DIR%" -DSDKCONFIG="sdkconfig" -DSDKCONFIG_DEFAULTS="sdkconfig.defaults" -DIDF_TARGET=esp32s3 reconfigure
if errorlevel 1 (
    echo [build_flash] CONFIGURE FAILED
    exit /b 1
)
ninja -C "%BUILD_DIR%" -j 1 all
if errorlevel 1 (
    echo [build_flash] BUILD FAILED
    exit /b 1
)

if /I not "%ACTION%"=="flash" goto :done

REM collect ports: remaining args, else default COM6 COM7
set "PORTS=%2"
if "%PORTS%"=="" set "PORTS=COM6 COM7"
REM (shift handling for >1 port is awkward in batch; read remaining args)
set "PORTS="
set /a _i=0
:argloop
set "_a=%2"
if defined _a (
    set "PORTS=!PORTS! %_a%"
    shift
    goto :argloop
)
if "%PORTS%"=="" set "PORTS=COM6 COM7"

for %%P in (%PORTS%) do (
    echo ===== flash to %%P =====
    idf.py -B "%BUILD_DIR%" -p %%P flash
    if errorlevel 1 (
        echo [build_flash] FLASH FAILED on %%P
    ) else (
        echo [build_flash] flashed %%P  (now run: node_id N  +  restart)
    )
)

:done
if errorlevel 1 (
    echo.
    echo [build_flash] finished with errors.
) else (
    echo.
    echo [build_flash] done.
    echo  Build dir: %BUILD_DIR%\
    echo  To flash:      tools\build_flash.bat flash COM6 COM7
    echo  Assign IDs:    ftmcs^> node_id N  ^(unique per board^) then ftmcs^> restart
)
endlocal
