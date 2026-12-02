@echo off
rem Low-spec profiles for this machine (scripts\play-lowspec.ps1): A is the settings
rem already here, B adds the submitting-thread switches, C the video-memory ones,
rem D is C through `victory play` with DLSS and AMD FSR 3 frame generation 2x.
rem
rem   Play-LowSpec.cmd B                       game from game_dir.txt or VICTORY_GAME_DIR
rem   Play-LowSpec.cmd C "D:\dump\game_scarlett_master.exe"
rem   Play-LowSpec.cmd D "D:\dump"             a folder with the title in it also works
rem
rem Each run writes runs\lowspec-<profile>-<stamp>.log and prints where the frame went.
rem Same save and same place for every profile, or the numbers mean nothing.
setlocal
cd /d "%~dp0"
set "PROFILE=%~1"
if "%PROFILE%"=="" set "PROFILE=B"

set "GAME=%~2"
if not "%GAME%"=="" if exist "%GAME%\game_scarlett_master.exe" set "GAME=%GAME%\game_scarlett_master.exe"
if not "%GAME%"=="" goto havegame
if defined VICTORY_GAME_DIR set "GAME=%VICTORY_GAME_DIR%\game_scarlett_master.exe"
if not "%GAME%"=="" goto havegame
if exist "%~dp0game_dir.txt" for /f "usebackq delims=" %%G in ("%~dp0game_dir.txt") do set "GAME=%%~G"
if not "%GAME%"=="" set "GAME=%GAME%\game_scarlett_master.exe"
:havegame
if not exist "%GAME%" (
  echo The title was not found.
  echo   Play-LowSpec.cmd ^<A^|B^|C^|D^> ["...\game_scarlett_master.exe"]
  echo Or put its folder on the first line of game_dir.txt next to this file.
  pause
  exit /b 1
)

echo Profile %PROFILE% - %GAME%
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-lowspec.ps1" -Game "%GAME%" -Profile %PROFILE% %3 %4 %5 %6 %7 %8 %9
if errorlevel 1 pause
