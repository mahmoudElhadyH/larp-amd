@echo off
setlocal EnableExtensions EnableDelayedExpansion
rem Defaults can be overridden by the GUI launcher through inherited environment variables.
if not defined LARP_DSTORAGE_CACHE_DIR set "LARP_DSTORAGE_CACHE_DIR=C:\LARP-SSD-Cache"
if not defined LARP_DSTORAGE_CACHE_GB set "LARP_DSTORAGE_CACHE_GB=20"
if not defined LARP_DSTORAGE_CACHE set "LARP_DSTORAGE_CACHE=1"
if not defined LARP_DSTORAGE_HDD_MODE set "LARP_DSTORAGE_HDD_MODE=auto"
if not defined LARP_DSTORAGE_WORKERS set "LARP_DSTORAGE_WORKERS=4"
if not defined LARP_DSTORAGE_HDD_WORKERS set "LARP_DSTORAGE_HDD_WORKERS=3"
if not defined LARP_DSTORAGE_FILE_READS set "LARP_DSTORAGE_FILE_READS=1"
if not defined LARP_DSTORAGE_READAHEAD set "LARP_DSTORAGE_READAHEAD=full"
if not defined LARP_DSTORAGE_PRIORITY set "LARP_DSTORAGE_PRIORITY=-1"
if not defined LARP_DSTORAGE_RAW_CACHE set "LARP_DSTORAGE_RAW_CACHE=1"
if not defined LARP_DSTORAGE_RAW_CACHE_MAX_MB set "LARP_DSTORAGE_RAW_CACHE_MAX_MB=4"
if not defined LARP_DSTORAGE_IO set "LARP_DSTORAGE_IO=auto"

rem Leave at least 4 GiB free on the cache drive.
for %%D in ("%LARP_DSTORAGE_CACHE_DIR%") do set "CACHE_DRIVE=%%~dD"
for /f %%G in ('powershell -NoProfile -Command "$d=Get-PSDrive -Name '%CACHE_DRIVE:~0,1%'; [math]::Floor($d.Free / 1GB)" 2^>nul') do set "FREE_GB=%%G"
if defined FREE_GB if !FREE_GB! LEQ 24 (
  set /a LARP_DSTORAGE_CACHE_GB=FREE_GB-4
  if !LARP_DSTORAGE_CACHE_GB! LSS 1 set "LARP_DSTORAGE_CACHE_GB=1"
)
if not exist "%LARP_DSTORAGE_CACHE_DIR%" mkdir "%LARP_DSTORAGE_CACHE_DIR%"
if errorlevel 1 (echo [ERROR] Could not create cache folder.& pause & exit /b 1)
if not exist "%~dp0launcher.cmd" (echo [ERROR] launcher.cmd was not found beside this file.& pause & exit /b 2)
echo LARP HYDRA storage profile
echo Cache: %LARP_DSTORAGE_CACHE_DIR%  Cap: %LARP_DSTORAGE_CACHE_GB% GiB
echo I/O: %LARP_DSTORAGE_IO%  Read-ahead: %LARP_DSTORAGE_READAHEAD%
call "%~dp0launcher.cmd" %*
set "RESULT=%ERRORLEVEL%"
endlocal & exit /b %RESULT%
