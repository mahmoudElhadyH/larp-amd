@echo off
setlocal
where powershell.exe >nul 2>nul
if errorlevel 1 (echo Windows PowerShell was not found.& pause & exit /b 1)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0launcher-ui.ps1"
endlocal
