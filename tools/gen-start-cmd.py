import re

INNER = 70  # visible columns between the two border characters

TOK = re.compile(r'%[A-Z]%')

def vis(s):
    """Visible length of a batch line: colour tokens take no columns."""
    return len(TOK.sub('', s))

def B(x):            # coloured segment
    return '%C%' + x + '%Z%'

def rule(l, m, r):
    return '%C%' + l + m * INNER + r + '%Z%'

def boxline(s):
    pad = INNER - vis(s)
    assert pad >= 0, (vis(s), s)
    return B('\u2551') + s + ' ' * pad + B('\u2551')

def mode_row(n, console, dlss, fg, tag):
    prefix = '   %C%' + n + '%Z%  ' + console.ljust(9) + ' ' + dlss.ljust(16) + ' ' + fg.ljust(19)
    if tag:
        gap = INNER - vis(prefix) - len(tag) - 1
        assert gap >= 1
        return boxline(prefix + ' ' * gap + '%G%' + tag + '%Z%')
    return boxline(prefix)

def two_col(k1, t1, k2, t2):
    left = '   %C%' + k1 + '%Z%  ' + t1
    mid = ' ' * (37 - vis(left))
    assert len(mid) >= 1
    return boxline(left + mid + '%C%' + k2 + '%Z%  ' + t2)

menu = []
menu.append(rule('\u2554', '\u2550', '\u2557'))
menu.append(boxline(' %W%%B%VICTORY%Z%%D% - victory-scarlett-3070-fg%Z%'))
menu.append(boxline(' %D%DLSS Super Resolution  +  AMD FSR 3 Frame Generation%Z%'))
menu.append(rule('\u2560', '\u2550', '\u2563'))
# status bar: STEXE is 13 visible columns, STSDK 14, PADTXT 16, two " . " separators
menu.append(B('\u2551') + ' %STEXE% \u00b7 %STSDK% \u00b7 %PADTXT%' + ' ' * (INNER - 50) + B('\u2551'))
menu.append(rule('\u2560', '\u2550', '\u2563'))
menu.append(boxline(' %Y%PLAY%Z%'))
menu.append(mode_row('1', 'Series S', 'DLSS Quality', '+ FSR 3 FG 2x', 'recommended'))
menu.append(mode_row('2', 'Series S', 'DLSS Quality', 'no frame generation', ''))
menu.append(mode_row('3', 'Series S', 'DLSS Performance', '+ FSR 3 FG 2x', 'more FPS'))
menu.append(mode_row('4', 'Series S', 'DLSS Balanced', '+ FSR 3 FG 2x', ''))
menu.append(mode_row('5', 'Series X', 'DLSS Quality', '+ FSR 3 FG 2x', 'better picture'))
menu.append(boxline('   %C%6%Z%  no DLSS, no frame generation' + ' ' * (INNER - 34 - 5 - 1) + '%G%plain%Z%'))
menu.append(rule('\u2560', '\u2550', '\u2563'))
menu.append(boxline(' %Y%CONTROLLERS%Z%  %D%(the keyboard is never touched)%Z%'))
menu.append(two_col('X', 'Xbox pads only %D%(default)%Z%', 'P', 'PlayStation pads too'))
menu.append(two_col('N', 'no pads, keyboard only', 'G', 'show what is connected'))
menu.append(rule('\u2560', '\u2550', '\u2563'))
menu.append(boxline(' %Y%PREPARE%Z%  %D%(before playing; resumable)%Z%'))
menu.append(two_col('S', 'translate every shader', 'W', 'build every known pipeline'))
menu.append(two_col('A', 'both of the above', 'E', 'prepare, automatic'))
menu.append(rule('\u2560', '\u2550', '\u2563'))
menu.append(boxline(' %Y%TOOLS%Z%'))
menu.append(two_col('C', 'check paths and settings', 'D', 'download NVIDIA / AMD / D3D12'))
menu.append(boxline('   %C%Q%Z%  quit'))
menu.append(rule('\u255a', '\u2550', '\u255d'))

head = r'''@echo off
rem victory-scarlett-3070: one entry point, every mode.
rem
rem   start.cmd                       the menu
rem   start.cmd 1 .. 6                a mode directly
rem   start.cmd check                 paths, files, settings; nothing starts
rem   start.cmd prewarm               prepare shaders and pipelines, then stop
rem   start.cmd shaders               translate every shader, then stop
rem   start.cmd pipelines             build every known pipeline, then stop
rem   start.cmd all                   every shader and every pipeline, then stop
rem   start.cmd pads                  show the controllers the game would read
rem   start.cmd 1 "D:\MyDump"         a mode, with the game folder the first time
rem
rem Controllers, as a starting argument (the keyboard is never touched: a pad is
rem a device of its own, and the keyboard only stands in while no pad is
rem connected):
rem
rem   start.cmd 1 -Pad playstation    DualSense / DualShock 4 beside the Xbox pads
rem   start.cmd 1 -Pad xbox           Xbox pads only (the default)
rem   start.cmd 1 -Pad off            no pads at all
rem   start.cmd 1 -Pad gameinput      Xbox pads through Microsoft's GameInput
rem
rem Anything after the mode is handed to scripts\play.ps1 unchanged, so the
rem switches there work here too, for example:
rem   start.cmd 1 -RayTracing -Hooks
rem   start.cmd 2 -Set VICTORY_LOG=debug
rem   start.cmd 1 -Preset scarlett -Console series-x
rem
rem The menu is drawn with the console's own box characters and, where the
rem console takes them, ANSI colours; an old console window gets the same menu
rem in plain text.
setlocal EnableExtensions EnableDelayedExpansion
cd /d "%~dp0"

set "PS1=%~dp0scripts\play.ps1"
if not exist "%PS1%" (
    echo Not found: %PS1%
    pause
    exit /b 1
)
set "PSH=powershell"
where pwsh >nul 2>nul && set "PSH=pwsh"

rem Colours. Windows Terminal (and a console whose VirtualTerminalLevel is on)
rem take the ANSI codes; an old console window gets the same menu without them.
set "ESC="
for /F %%a in ('echo prompt $E ^| cmd') do set "ESC=%%a"
set "COLOUR=yes"
if not defined ESC set "COLOUR=no"
if not defined WT_SESSION if not defined TERM_PROGRAM if "%COLOUR%"=="yes" (
    reg query "HKCU\Console" /v VirtualTerminalLevel 2>nul | findstr /i "0x1" >nul || set "COLOUR=no"
)
if "%COLOUR%"=="yes" (
    set "R=%ESC%[91m"
    set "G=%ESC%[92m"
    set "Y=%ESC%[93m"
    set "C=%ESC%[96m"
    set "W=%ESC%[97m"
    set "D=%ESC%[90m"
    set "B=%ESC%[1m"
    set "Z=%ESC%[0m"
) else (
    set "R="
    set "G="
    set "Y="
    set "C="
    set "W="
    set "D="
    set "B="
    set "Z="
)

rem Vendor DLLs: this folder's own copies first (where the get-*.ps1 scripts put
rem them), then the shared VIctory-NVIDIA folder beside this one. A folder is
rem only named when it really has the files, so a wrong setting cannot hide the
rem files, and the launcher never downloads what is already here.
if not defined VICTORY_STREAMLINE_DIR if exist "%~dp0nvidia-sdk\Streamline\bin\x64\sl.interposer.dll" set "VICTORY_STREAMLINE_DIR=%~dp0nvidia-sdk\Streamline\bin\x64"
if not defined VICTORY_STREAMLINE_DIR if exist "%~dp0..\VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64\sl.interposer.dll" set "VICTORY_STREAMLINE_DIR=%~dp0..\VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64"
if not defined VICTORY_FIDELITYFX_DIR if exist "%~dp0amd-sdk\FidelityFX\bin\amd_fidelityfx_framegeneration_dx12.dll" set "VICTORY_FIDELITYFX_DIR=%~dp0amd-sdk\FidelityFX\bin"
if not defined VICTORY_FIDELITYFX_DIR if exist "%~dp0..\VIctory-NVIDIA\amd-sdk\FidelityFX\bin\amd_fidelityfx_framegeneration_dx12.dll" set "VICTORY_FIDELITYFX_DIR=%~dp0..\VIctory-NVIDIA\amd-sdk\FidelityFX\bin"
if not defined VICTORY_CACHE_DIR set "VICTORY_CACHE_DIR=%~dp0..\victory-cache-scarlett-3070-fg"

rem What the status bar of the menu says about this checkout. Each value is a
rem fixed number of columns wide, so the box around the menu stays straight.
set "STEXE=%R%exe missing  %Z%"
if exist "%~dp0target\release\victory.exe" set "STEXE=%G%exe ready    %Z%"
set "STSDK=%R%sdk missing   %Z%"
if defined VICTORY_STREAMLINE_DIR if not defined VICTORY_FIDELITYFX_DIR set "STSDK=%Y%sdk nvidia    %Z%"
if not defined VICTORY_STREAMLINE_DIR if defined VICTORY_FIDELITYFX_DIR set "STSDK=%Y%sdk amd       %Z%"
if defined VICTORY_STREAMLINE_DIR if defined VICTORY_FIDELITYFX_DIR set "STSDK=%G%sdk ready     %Z%"
set "PADVAL=xbox"
set "PADTXT=%D%pads xbox       %Z%"

rem Take the mode from the first argument, and keep EVERYTHING after it exactly
rem as typed (%* keeps "=" signs, quotes and more than 9 arguments).
set "PICK=%~1"
set "REST="
set "FROMMENU="
if defined PICK (
    set "ALL=%*"
    set "REST=!ALL:*%~1=!"
)
if defined PICK goto :dispatch

rem ------------------------------------------------------------------ the menu
:menu
set "FROMMENU=1"
title VICTORY - victory-scarlett-3070-fg
cls
echo.'''

tail = r'''
choice /c 123456XPNGSWAECDQ /n /m " Choose: "
if errorlevel 17 goto :end
if errorlevel 16 goto :download
if errorlevel 15 goto :check
if errorlevel 14 (set "PICK=prewarm" & goto :dispatch)
if errorlevel 13 (set "PICK=all" & goto :dispatch)
if errorlevel 12 (set "PICK=pipelines" & goto :dispatch)
if errorlevel 11 (set "PICK=shaders" & goto :dispatch)
if errorlevel 10 (set "PICK=pads" & goto :dispatch)
if errorlevel 9 (set "PADVAL=off" & set "PADTXT=%D%pads off        %Z%" & goto :menu)
if errorlevel 8 (set "PADVAL=playstation" & set "PADTXT=%D%pads playstation%Z%" & goto :menu)
if errorlevel 7 (set "PADVAL=xbox" & set "PADTXT=%D%pads xbox       %Z%" & goto :menu)
if errorlevel 6 (set "PICK=6" & goto :run)
if errorlevel 5 (set "PICK=5" & goto :run)
if errorlevel 4 (set "PICK=4" & goto :run)
if errorlevel 3 (set "PICK=3" & goto :run)
if errorlevel 2 (set "PICK=2" & goto :run)
if errorlevel 1 (set "PICK=1" & goto :run)
goto :menu

rem ------------------------------------------------------ a mode, or a keyword
:dispatch
if /i "%PICK%"=="check"     goto :check
if /i "%PICK%"=="prewarm"   goto :prewarm
if /i "%PICK%"=="shaders"   goto :shaders
if /i "%PICK%"=="pipelines" goto :pipelines
if /i "%PICK%"=="all"       goto :all
if /i "%PICK%"=="pads"      goto :pads

rem The pad picked in the menu (or the default) goes with the mode, unless the
rem arguments after the mode already say -Pad themselves.
:run
set "PADARG="
if not "%PADVAL%"=="xbox" (
    set "HAVEPAD="
    if not "!REST!"=="" if not "!REST:-Pad=!"=="!REST!" set "HAVEPAD=1"
    if not defined HAVEPAD set "PADARG=-Pad %PADVAL%"
)

if "%PICK%"=="1" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss quality -FrameGen !PADARG! !REST! & goto :after
if "%PICK%"=="2" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss quality -NoFrameGen !PADARG! !REST! & goto :after
if "%PICK%"=="3" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss performance -FrameGen !PADARG! !REST! & goto :after
if "%PICK%"=="4" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-s -Dlss balanced -FrameGen !PADARG! !REST! & goto :after
if "%PICK%"=="5" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset fg -Console series-x -Dlss quality -FrameGen !PADARG! !REST! & goto :after
if "%PICK%"=="6" %PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Preset plain -Dlss off -NoFrameGen !PADARG! !REST! & goto :after
echo   %R%Unknown mode "%PICK%". Use 1-6, check, prewarm, shaders, pipelines, all or pads.%Z%
exit /b 1

:check
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Check !REST!
goto :after

:prewarm
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -OnlyPrewarm -Prewarm yes !REST!
goto :after

:shaders
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -OnlyPrewarm -Shaders !REST!
goto :after

:pipelines
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -OnlyPrewarm -AllPipelines !REST!
goto :after

:all
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -OnlyPrewarm -Shaders -AllPipelines !REST!
goto :after

:pads
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%PS1%" -Pads !REST!
goto :after

:download
echo.
echo   %C%NVIDIA DLSS (about 70 MB), from NVIDIA's own GitHub...%Z%
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-nvidia-sdks.ps1"
echo.
echo   %C%AMD FSR 3 (about 30 MB), from AMD's own GitHub...%Z%
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-amd-fsr.ps1"
echo.
echo   %C%Microsoft's D3D12 Agility SDK (about 22 MB), from nuget.org...%Z%
%PSH% -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-d3d12.ps1" -To "%~dp0target\release\D3D12"
echo.
echo   %G%Done. The files are used from the next start.%Z%
echo.
pause
goto :menu

:after
if errorlevel 1 (
    echo.
    echo   %R%It ended with code !errorlevel!. The log of the run is in runs\.%Z%
    echo.
    pause
)
if defined FROMMENU goto :menu
:end
endlocal
'''

lines = head.split('\n') + ['echo ' + l for l in menu] + tail.split('\n')
text = '\r\n'.join(lines)
data = text.encode('cp437')
with open('start.cmd', 'wb') as f:
    f.write(data)
print('written', len(data), 'bytes,', len(lines), 'lines')
