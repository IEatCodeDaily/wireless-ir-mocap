@echo off
REM Start the camtest web UI and keep it running.
REM Double-click this, or run it from a terminal. Ctrl-C stops it.
cd /d "%~dp0"
py -3.11 -u webui.py %*
pause
