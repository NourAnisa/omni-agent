@echo off
title Omni Agent — Uninstall Windows Autostart
set "STARTUP=%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\OmniAgentDaemon.vbs"
if exist "%STARTUP%" (
    del /f /q "%STARTUP%"
    echo [OK] Removed Omni Agent autostart entry.
) else (
    echo [INFO] No Omni Agent autostart entry found.
)
pause
