@echo off
rem Runs what needs the fonts, DirectWrite and window manager of a real Windows:
rem     tests\on_windows.cmd [folder with the programs]
rem The programs are built elsewhere; the folder is target\weasel-ui\run unless given.
rem Takes about two minutes. The windows are 30000 pixels to the right of the desktop and are
rem never activated. Reports and pictures go to crates\weasel-ui\out.
setlocal
cd /d "%~dp0..\..\.."
set "BIN=%~1"
if "%BIN%"=="" set "BIN=%CD%\target\weasel-ui\run"
set "OUT=%CD%\crates\weasel-ui\out"
if not exist "%OUT%" mkdir "%OUT%"
set FAILED=
call :run belownormal weasel_ui --test-threads=1 --nocapture
call :run belownormal window --test-threads=1 --nocapture
call :run belownormal stress --nocapture
call :run belownormal against_cpp --test-threads=1 --nocapture
call :run belownormal render
rem What a key costs is measured at the priority programs have.
call :run normal bench 1000 4
if exist "%BIN%\bench_timed.exe" call :run normal bench_timed 400 4
if exist "%BIN%\bench_timed.exe" call :run normal bench_timed lab
echo.
if defined FAILED (echo FAILED:%FAILED%) else echo everything passed
if defined FAILED exit /b 1
exit /b 0

:run
set "PRIORITY=%1"
set "NAME=%2"
set "ARGS=%3 %4 %5"
set "LOG=%OUT%\%NAME%.txt"
if "%3"=="lab" set "LOG=%OUT%\lab.txt"
if not exist "%BIN%\%NAME%.exe" (
  echo %NAME%.exe is missing
  set "FAILED=%FAILED% %NAME%"
  exit /b 0
)
start "" /b /wait /%PRIORITY% cmd /d /c ""%BIN%\%NAME%.exe" %ARGS% > "%LOG%" 2>&1"
if errorlevel 1 (
  echo %NAME% %ARGS% failed, see %LOG%
  set "FAILED=%FAILED% %NAME%"
) else echo %NAME% %ARGS% passed
exit /b 0
