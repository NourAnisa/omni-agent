@echo off
title Omni Agent Desktop
cd /d "%~dp0"
if exist "target\release\omni-desktop.exe" (
    "target\release\omni-desktop.exe" %*
) else (
    cargo run --release -p agent-server --bin omni-desktop -- %*
)
pause
