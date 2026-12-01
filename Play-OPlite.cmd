@echo off
rem OP-lite: start the game with the best settings. Usage: Play-OPlite.cmd "D:\Games\YourGameFolder"
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-best.ps1" -Game "%~1"
rem After the game closes: preload the pipelines this session used, so the next start does not compile them while you play.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play-best.ps1" -Game "%~1" -Preload
