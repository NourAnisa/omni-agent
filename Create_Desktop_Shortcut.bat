@echo off
title Omni Agent — Create Desktop Shortcut
set "ROOT=%~dp0"
powershell -NoProfile -Command "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut([Environment]::GetFolderPath('Desktop') + '\Omni Agent.lnk'); $s.TargetPath = '%ROOT%Start_Omni_Desktop.bat'; $s.WorkingDirectory = '%ROOT%'; $s.IconLocation = '%ROOT%assets\logo.ico,0'; $s.Description = 'Omni Agent — Unified Rust AI Desktop'; $s.Save()"
echo [OK] Shortcut "Omni Agent" dengan logo asli sudah dibuat di Desktop kamu!
pause
