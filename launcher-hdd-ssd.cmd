@echo off
setlocal EnableExtensions EnableDelayedExpansion

rem HDD remains the game drive. Put the persistent DirectStorage cache on the SSD.
set "LARP_DSTORAGE_CACHE_DIR=C:\LARP-SSD-Cache"
set "LARP_DSTORAGE_CACHE_GB=20"
set "LARP_DSTORAGE_CACHE=1"

rem Conservative HDD streaming defaults for a 16 GiB RAM / 6-core CPU system.
set "LARP_DSTORAGE_HDD_MODE=auto"
set "LARP_DSTORAGE_WORKERS=4"
set "LARP_DSTORAGE_HDD_WORKERS=3"
set "LARP_DSTORAGE_FILE_READS=1"
set "LARP_DSTORAGE_READAHEAD=full"
set "LARP_DSTORAGE_PRIORITY=-1"
set "LARP_DSTORAGE_RAW_CACHE=1"
rem Cache raw HDD reads up to 4 MiB (configurable 1..16 MiB) on the SSD.
set "LARP_DSTORAGE_RAW_CACHE_MAX_MB=4"
set "LARP_DSTORAGE_IO=buffered"

rem Keep at least 4 GiB free on C:. Reduce the cache cap if less than 24 GiB is free.
for /f %%G in ('powershell -NoProfile -Command "[math]::Floor((Get-PSDrive -Name C).Free / 1GB)" 2^>nul') do set "FREE_GB=%%G"
if defined FREE_GB if !FREE_GB! LEQ 24 (
    set /a LARP_DSTORAGE_CACHE_GB=FREE_GB-4
    if !LARP_DSTORAGE_CACHE_GB! LSS 1 set "LARP_DSTORAGE_CACHE_GB=1"
)

if not exist "%LARP_DSTORAGE_CACHE_DIR%" mkdir "%LARP_DSTORAGE_CACHE_DIR%"
if errorlevel 1 (
    echo [ERROR] Could not create the SSD cache folder: %LARP_DSTORAGE_CACHE_DIR%
    pause
    exit /b 1
)

echo.
echo LARP HDD + SSD cache configuration
echo Game files: HDD (unchanged)
echo Cache:      %LARP_DSTORAGE_CACHE_DIR%
echo Cache cap:  %LARP_DSTORAGE_CACHE_GB% GiB
echo HDD mode:   %LARP_DSTORAGE_HDD_MODE%
echo.
echo Direct I/O stays buffered for compatibility. The engine's sector-aligned
echo Direct I/O mode remains an optional A/B test, not a forced setting.
echo.

if not exist "%~dp0launcher.cmd" (
    echo [ERROR] launcher.cmd was not found beside this file.
    pause
    exit /b 2
)

call "%~dp0launcher.cmd" %*
set "RESULT=%ERRORLEVEL%"
endlocal & exit /b %RESULT%
