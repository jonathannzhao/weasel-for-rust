@echo off
rem The tests that need the real text services framework, i.e. Windows itself. They are built on
rem Linux, see tests\collect.sh. Usage:
rem
rem     on_windows.cmd <folder with x64 and x86> <project folder>
rem
rem About two minutes, at low priority. No window becomes visible, the focus stays where it is, no key
rem is injected, nothing is registered. Files are written only to <project folder>\target\weasel-tsf.
rem The result is in <folder>\result.txt; the last line says how many programs failed.
setlocal enabledelayedexpansion
set "DIR=%~f1"
set "WEASEL_RS_ROOT=%~f2"
if not exist "%DIR%\x64\typing.exe" echo %DIR%\x64\typing.exe is missing & exit /b 2
if not exist "%WEASEL_RS_ROOT%\Cargo.toml" echo %WEASEL_RS_ROOT% is not the project folder & exit /b 2
set "OUT=%DIR%\result.txt"
set FAILED=0
echo started %DATE% %TIME% > "%OUT%"
for %%A in (x64 x86) do (
    set "WEASEL_TSF_DLL=%DIR%\%%A\weasel_tsf.dll"
    for %%T in (typing before uiless richedit real_window finished_dll registration real_engine leaks storm roundtrip) do (
        echo ==== %%A %%T >> "%OUT%"
        start "" /b /wait /low "%DIR%\%%A\%%T.exe" --include-ignored --nocapture --test-threads 4 >> "%OUT%" 2>&1
        set "CODE=!errorlevel!"
        rem not "if errorlevel 1": the code of a crash is negative
        if not "!CODE!"=="0" (
            set /a FAILED+=1
            echo ==== %%A %%T FAILED with code !CODE! >> "%OUT%"
        )
    )
)
echo finished %DATE% %TIME%, programs that failed: %FAILED% >> "%OUT%"
findstr /b /c:"====" /c:"test result" /c:"finished" /c:"tested" /c:"text service activated" "%OUT%"
exit /b %FAILED%
