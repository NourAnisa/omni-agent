@echo off
title Omni Agent Desktop
cd /d "%~dp0"
if exist "bin\omni-desktop.exe" (
    "bin\omni-desktop.exe" %*
) else if exist "target\release\omni-desktop.exe" (
    "target\release\omni-desktop.exe" %*
) else (
    cargo run --release -p agent-server --bin omni-desktop -- %*
)
pause
