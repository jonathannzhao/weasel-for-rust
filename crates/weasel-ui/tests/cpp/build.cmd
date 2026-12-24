@echo off
rem Builds reference.exe from the original sources into target\weasel-ui\cpp.
rem Nothing is written below upstream\. Needs Visual Studio 2022 with ATL.
setlocal
set "HERE=%~dp0"
set "ROOT=%HERE%..\..\..\.."
set "OUT=%ROOT%\target\weasel-ui\cpp"
if not exist "%OUT%" mkdir "%OUT%"
call "%ProgramFiles%\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
set "SRC=%ROOT%\upstream\weasel\WeaselUI"
cd /d "%OUT%" || exit /b 1
rc /nologo /fo reference.res "%HERE%reference.rc" || exit /b 1
cl /nologo /utf-8 /MP4 /O2 /EHsc /MT /std:c++17 /W0 /DUNICODE /D_UNICODE /DINITGUID ^
  /I "%HERE%shim" /I "%ROOT%\upstream\weasel\include" /I "%SRC%" ^
  /Fo"%OUT%\\" /Fe"%OUT%\reference.exe" ^
  "%HERE%reference.cpp" "%SRC%\d2d.cpp" "%SRC%\Layout.cpp" "%SRC%\StandardLayout.cpp" ^
  "%SRC%\VerticalLayout.cpp" "%SRC%\HorizontalLayout.cpp" "%SRC%\VHorizontalLayout.cpp" ^
  "%SRC%\FullScreenLayout.cpp" "%SRC%\WeaselUI.cpp" ^
  reference.res /link user32.lib gdi32.lib shell32.lib advapi32.lib ole32.lib d2d1.lib dwrite.lib ^
  dxgi.lib d3d11.lib dcomp.lib windowscodecs.lib shcore.lib dwmapi.lib shlwapi.lib || exit /b 1
