@echo off
title Omni Agent Desktop
cd /d "%~dp0"

:: Auto-start local Bansos Router (port 17070) if installed next to omni-agent and not yet running
if exist "..\bansos-router-main\dist\cli\index.js" (
    netstat -ano | findstr ":17070 " >nul 2>&1
    if errorlevel 1 (
        echo [Omni] Starting local Bansos Router in background...
        start "" /B /D "..\bansos-router-main" node dist\cli\index.js daemon >nul 2>&1
        timeout /t 2 /nobreak >nul
    )
)

if exist "bin\omni-desktop.exe" (
    "bin\omni-desktop.exe" %*
) else if exist "target\release\omni-desktop.exe" (
    "target\release\omni-desktop.exe" %*
) else (
    cargo run --release -p agent-server --bin omni-desktop -- %*
)
pause
