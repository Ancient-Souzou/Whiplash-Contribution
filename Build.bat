@echo off
rem Local wrapper only. Execution-policy override applies to this process, not system settings.
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\Build-Diagnostics.ps1" %*
set "RC=%errorlevel%"
echo.
if not "%RC%"=="0" echo Build failed. Copy the FIRST error above for troubleshooting.
pause
exit /b %RC%
