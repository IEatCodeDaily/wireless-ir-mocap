@echo off
REM ============================================================================
REM  build_flash.bat -- build and flash the UNIFIED ftm_clocksync image.
REM
REM  One firmware for every board. Role (FTM master vs initiator) is runtime,
REM  set by node_id in NVS via the serial console. So this just builds one image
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
REM     ftmcs> node_id 0     (on the board that will be the FTM master)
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

cd /d "%~dp0\.."

echo ===== build (unified image) =====
idf.py -B build -DSDKCONFIG="build/sdkconfig" -DSDKCONFIG_DEFAULTS="sdkconfig.defaults" -DIDF_TARGET=esp32s3 build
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
    idf.py -B build -p %%P flash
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
    echo  Build dir: build\
    echo  To flash:      tools\build_flash.bat flash COM6 COM7
    echo  Assign roles:  ftmcs^> node_id 0  ^(master^)  then  ftmcs^> restart
)
endlocal
