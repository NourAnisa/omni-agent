@echo off
title Omni Agent — Install Windows Autostart
setlocal
set "ROOT=%~dp0"
set "BIN=%ROOT%bin\omni-server.exe"
if not exist "%BIN%" set "BIN=%ROOT%omni-server.exe"
if not exist "%BIN%" set "BIN=%ROOT%target\release\omni-server.exe"

if not exist "%BIN%" (
    echo [ERROR] omni-server.exe not found. Please build first with: cargo build --release --workspace
    pause
    exit /b 1
)

set "STARTUP=%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\OmniAgentDaemon.vbs"
echo Set WshShell = CreateObject("WScript.Shell") > "%STARTUP%"
echo WshShell.Run """%BIN%"" --workspace ""%USERPROFILE%""", 0, False >> "%STARTUP%"

echo [OK] Installed silent autostart at:
echo      %STARTUP%
echo Starting Omni Agent background daemon now...
wscript.exe "%STARTUP%"
echo [OK] Omni Agent daemon is now running at http://127.0.0.1:18790/
echo      It will start automatically every time Windows boots.
pause
