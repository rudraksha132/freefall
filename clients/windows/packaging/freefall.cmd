@echo off
rem Freefall (the Start menu entry): launch the native Windows desktop app
rem (system tray Drop icon, floating chat popover, Settings dialog, and flying
rem companion overlay). Pass --cli <flags> to run freefall-windows.exe in CLI
rem mode (for example --cli --fake or --cli --text "open Notepad").
setlocal EnableExtensions DisableDelayedExpansion
set "HERE=%~dp0"
set "CLIENT=%HERE%bin\freefall-windows.exe"

if not exist "%CLIENT%" goto no_client
if /i "%~1"=="--cli" goto cli_mode

start "" "%CLIENT%" --ui
exit /b 0

:cli_mode
set "ARGS="
shift
:cli_loop
if "%~1"=="" goto cli_run
set "ARGS=%ARGS% %1"
shift
goto cli_loop
:cli_run
if defined ARGS (
    "%CLIENT%"%ARGS%
) else (
    "%CLIENT%" --help
)
exit /b %errorlevel%

:no_client
echo Freefall cannot start: the Windows client is missing:
echo   "%CLIENT%"
echo Reinstall Freefall to put it back.
pause
exit /b 1
