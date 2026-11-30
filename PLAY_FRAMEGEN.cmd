@echo off
rem One-click GTA VI on victory-scarlett-3070-fg (DLSS SR + AMD FSR 3 frame generation).
rem   PLAY_FRAMEGEN.cmd        interactive menu
rem   PLAY_FRAMEGEN.cmd 1..4   start that mode directly
rem   PLAY_FRAMEGEN.cmd check  show paths and what is ready
setlocal
set "PS1=%~dp0scripts\play-3070-fg.ps1"
set "PSH=powershell"
where pwsh >nul 2>nul && set "PSH=pwsh"
if not exist "%PS1%" (
  echo Not found: %PS1%
  pause
  exit /b 1
)

rem SDK DLLs: shared from VIctory-NVIDIA (never copied, only pointed to).
rem Override by setting these before launching.
if not defined VICTORY_FIDELITYFX_DIR set "VICTORY_FIDELITYFX_DIR=%~dp0..\VIctory-NVIDIA\amd-sdk\FidelityFX\bin"
if not defined VICTORY_STREAMLINE_DIR set "VICTORY_STREAMLINE_DIR=%~dp0..\VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64"
if not defined VICTORY_CACHE_DIR     set "VICTORY_CACHE_DIR=%~dp0..\victory-cache-scarlett-3070-fg"

if /i "%~1"=="check" (
  echo Paths:
  echo   Play script : %PS1%
  echo   FidelityFX  : %VICTORY_FIDELITYFX_DIR%
  echo   Streamline  : %VICTORY_STREAMLINE_DIR%
  echo   Cache       : %VICTORY_CACHE_DIR%
  if exist "%VICTORY_FIDELITYFX_DIR%\amd_fidelityfx_framegeneration_dx12.dll" (echo   AMD FSR 3   : READY) else (echo   AMD FSR 3   : NOT FOUND in %VICTORY_FIDELITYFX_DIR%)
  if exist "%VICTORY_STREAMLINE_DIR%\sl.interposer.dll" (echo   DLSS        : READY) else (echo   DLSS        : NOT FOUND in %VICTORY_STREAMLINE_DIR%)
  pause
  exit /b 0
)

set "PICK=%~1"
if not "%PICK%"=="" goto :run

echo ================================================================
echo   GTA VI - victory-scarlett-3070-fg (RTX 3050 6GB)
echo   DLSS Super Resolution + AMD FSR 3 Frame Generation 2x
echo ================================================================
echo   1. Series S + DLSS Quality + FSR 3 FG 2x    (recommended)
echo   2. Series S + DLSS Quality, no frame gen
echo   3. Series S + DLSS Performance + FSR 3 FG 2x  (more FPS)
echo   4. Series S + DLSS Balanced + FSR 3 FG 2x
echo   Q. Quit
echo.
choice /c 1234Q /n /m "Choose 1-4 or Q: "
if errorlevel 5 goto :end
if errorlevel 4 (set "PICK=4") else if errorlevel 3 (set "PICK=3") else if errorlevel 2 (set "PICK=2") else (set "PICK=1")

:run
echo.
rem Find the game: VICTORY_GAME_DIR, or the first line of game_dir.txt next to this file, or search drives.
set "FIND_GAME_PS=
$d = $env:VICTORY_GAME_DIR
if (-not $d -or -not (Test-Path (Join-Path $d 'game_scarlett_master.exe'))) {
    $txt = '%~dp0game_dir.txt' -replace '\\\\','\\' -replace \"'\",\"''\";
    if (Test-Path $txt) { $d = (Get-Content $txt -TotalCount 1 -Encoding UTF8).Trim().Trim('\"') }
}
if (-not $d -or -not (Test-Path (Join-Path $d 'game_scarlett_master.exe'))) {
    foreach ($drv in (Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Free -ne $null })) {
        foreach ($c in @(Get-ChildItem $drv.Root -Directory -EA SilentlyContinue) +
                        @(Get-ChildItem $drv.Root -Directory -EA SilentlyContinue |
                          ForEach-Object { Get-ChildItem $_.FullName -Directory -EA SilentlyContinue })) {
            if (Test-Path (Join-Path $c.FullName 'game_scarlett_master.exe')) { $d = $c.FullName; break }
        }
        if ($d) { break }
    }
}
if (-not $d) { Write-Host 'Game folder not found. Put its path on the first line of game_dir.txt next to PLAY_FRAMEGEN.cmd.'; exit 1 }
Write-Host $d"
for /f "usebackq delims=" %%G in (`%PSH% -NoProfile -ExecutionPolicy Bypass -Command "%FIND_GAME_PS%"`) do set "GAMEDIR=%%G"
if not defined GAMEDIR (
  echo Game folder not found. Put its path on the first line of game_dir.txt next to PLAY_FRAMEGEN.cmd.
  pause
  exit /b 1
)

if "%PICK%"=="1" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Game "%GAMEDIR%" -Console series-s -Dlss quality
if "%PICK%"=="2" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Game "%GAMEDIR%" -Console series-s -Dlss quality -NoFrameGen
if "%PICK%"=="3" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Game "%GAMEDIR%" -Console series-s -Dlss performance
if "%PICK%"=="4" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Game "%GAMEDIR%" -Console series-s -Dlss balanced

:end
echo.
pause
