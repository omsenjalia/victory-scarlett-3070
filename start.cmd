@echo off
rem victory-scarlett-3070: one entry point, every mode.
rem
rem   start.cmd                  the menu
rem   start.cmd 1 .. 6           a mode directly
rem   start.cmd check            paths, files, settings; nothing starts
rem   start.cmd prewarm          prepare shaders and pipelines, then stop
rem   start.cmd 1 "D:\MyDump"    a mode, with the game folder the first time
rem
rem Anything after the mode is handed to scripts\play.ps1 unchanged, so the
rem switches there work here too, for example:
rem   start.cmd 1 -RayTracing -Hooks
rem   start.cmd 2 -Set VICTORY_LOG=debug
rem   start.cmd 1 -Preset scarlett -Console series-x
setlocal EnableExtensions
cd /d "%~dp0"

set "PS1=%~dp0scripts\play.ps1"
if not exist "%PS1%" (
  echo Not found: %PS1%
  pause
  exit /b 1
)
set "PSH=powershell"
where pwsh >nul 2>nul && set "PSH=pwsh"

rem Vendor DLLs: shared from VIctory-NVIDIA when it sits beside this folder.
if not defined VICTORY_FIDELITYFX_DIR set "VICTORY_FIDELITYFX_DIR=%~dp0..\VIctory-NVIDIA\amd-sdk\FidelityFX\bin"
if not defined VICTORY_STREAMLINE_DIR set "VICTORY_STREAMLINE_DIR=%~dp0..\VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64"
if not defined VICTORY_CACHE_DIR     set "VICTORY_CACHE_DIR=%~dp0..\victory-cache-scarlett-3070-fg"

set "PICK=%~1"
if /i "%PICK%"=="check"   goto :check
if /i "%PICK%"=="prewarm" goto :prewarm
if not "%PICK%"=="" goto :run

:menu
cls
echo ================================================================
echo   GTA VI - victory-scarlett-3070
echo   DLSS Super Resolution + AMD FSR 3 Frame Generation
echo ================================================================
echo   1. Series S + DLSS Quality + FSR 3 FG 2x     (recommended)
echo   2. Series S + DLSS Quality, no frame generation
echo   3. Series S + DLSS Performance + FSR 3 FG 2x (more FPS)
echo   4. Series S + DLSS Balanced + FSR 3 FG 2x
echo   5. Series X + DLSS Quality + FSR 3 FG 2x     (better picture)
echo   6. No DLSS, no frame generation              (plain)
echo   C. Check paths and settings, start nothing
echo   P. Prepare shaders and pipelines only
echo   Q. Quit
echo.
choice /c 123456CPQ /n /m "Choose 1-6, C, P or Q: "
if errorlevel 9 goto :end
if errorlevel 8 goto :prewarm
if errorlevel 7 goto :check
if errorlevel 6 (set "PICK=6") else if errorlevel 5 (set "PICK=5") else if errorlevel 4 (set "PICK=4") else if errorlevel 3 (set "PICK=3") else if errorlevel 2 (set "PICK=2") else (set "PICK=1")

:run
if "%PICK%"=="1" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss quality -FrameGen %2 %3 %4 %5 %6 %7 %8 %9
if "%PICK%"=="2" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss quality -NoFrameGen %2 %3 %4 %5 %6 %7 %8 %9
if "%PICK%"=="3" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss performance -FrameGen %2 %3 %4 %5 %6 %7 %8 %9
if "%PICK%"=="4" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss balanced -FrameGen %2 %3 %4 %5 %6 %7 %8 %9
if "%PICK%"=="5" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-x -Dlss quality -FrameGen %2 %3 %4 %5 %6 %7 %8 %9
if "%PICK%"=="6" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset plain -Dlss off -NoFrameGen %2 %3 %4 %5 %6 %7 %8 %9
goto :after

:check
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Check %2 %3 %4 %5 %6 %7 %8 %9
goto :after

:prewarm
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -OnlyPrewarm -Prewarm yes %2 %3 %4 %5 %6 %7 %8 %9
goto :after

:after
if errorlevel 1 pause
:end
endlocal
