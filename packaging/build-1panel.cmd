@echo off
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File "%~dp0build-1panel.ps1"
if errorlevel 1 (
  echo Build failed.
) else (
  start "" explorer.exe "%~dp0..\dist\1panel"
)
pause
