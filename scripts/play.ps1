# victory-scarlett-3070: the one launcher.
#
# Merges the nine play-*.ps1 scripts this fork accumulated into one script, with
# the .cmd entry points merged into start.cmd. It finds your dump, picks the
# build, sets every switch this build is played with, prepares the shaders and
# pipelines ahead (resumable, only when needed), then starts the title.
#
#   start.cmd                       the menu
#   start.cmd 1                     a mode directly
#   start.cmd check                 paths, files and what would run
#   start.cmd prewarm               prepare shaders and pipelines only
#
# Everything can also be given to this script from PowerShell:
#
#   .\scripts\play.ps1 -Game 'D:\Games\MyDump' -Preset fg
#   .\scripts\play.ps1 -Preset plain -NoFrameGen -Dlss off
#   .\scripts\play.ps1 -RayTracing -Hooks -AutoA 8
#   .\scripts\play.ps1 -OnlyPrewarm
#   .\scripts\play.ps1 -OnlyPrewarm -Shaders -AllPipelines
#   .\scripts\play.ps1 -Pad playstation
#   .\scripts\play.ps1 -Pads
#   .\scripts\play.ps1 -Check
#   .\scripts\play.ps1 -Set VICTORY_LOG=debug,VICTORY_MENU_FILE=0
#
# -Game      the folder with game_scarlett_master.exe (or that file). Remembered
#            in game-folder.txt next to the repository, so later starts need it
#            only once. VICTORY_GAME_DIR and game_dir.txt are read too.
# -Build     release (default), diag or diagfast (diagnostics), release-gnu.
# -Victory   another victory.exe than target\<Build>\victory.exe.
# -Preset    fg (default: the 8 GB / frame-generation set), plain (the same
#            without frame generation or DLSS), scarlett (the Scarlett branch's
#            set, Series X, probe rays on), safe (no refresh-once, no hooks).
# -Console   series-s (default) or series-x.
# -Res       auto (default: the console's), 720, 1440, 1080to1440, 4k.
# -Dlss      off, dlaa, quality (fg default), balanced, performance.
# -FrameGen / -NoFrameGen
#            FSR 3 or DLSS frame generation; on by default in the fg preset.
# -FrameGenX 2 to 6 frames shown per one rendered (2 is right for 8 GB cards).
# -FgType    fsr (default), dlss, auto.
# -Hooks     the memory hooks (can show a few small textures with old contents).
# -RayTracing
#            the title's own ray tracing: better light, much slower on 8 GB.
# -ProbeRays the title's light probes run with every ray a miss (the default
#            picture with ray tracing off in the fg preset); otherwise the
#            ambient stand-in is used.
# -FacesFix  keep the face-mesh relocation pass (VICTORY_LEAVE_OUT without it).
# -Fps       a frame rate cap; 0 (default) is no cap.
# -AutoA     seconds of A pressed by itself through the start screens.
# -Prewarm   auto (default: when the build or a translation setting changed),
#            yes, or no. Runs `victory preload`: every shader, then the
#            pipelines, stored in the cache and resumable where stopped.
# -OnlyPrewarm  prepare and stop, without starting the game.
# -ClearShaders delete the shaders and pipelines made so far, then carry on.
# -Cache / -Data  the shader/pipeline caches and the saves.
# -More      other switches: a hashtable (-More @{VICTORY_X='1'}) or
#            NAME=VALUE pairs, comma-separated; NAME= unsets one.
# -Set       the same NAME=VALUE pairs, for start.cmd and Steam launch options.
# -NoBuild     skip automatic build of victory.exe (default: auto if binary missing)
# -ForceBuild  force rebuild of victory.exe even if it exists
# -NoSdks      skip automatic SDK downloads (default: download NVIDIA + AMD if missing)
# -ForceSdks   force SDK download even if files exist
# -NoD3d12     skip automatic D3D12 Agility SDK download (default: auto if missing)
# -ForceD3d12  force D3D12 download even if files exist
#
# The NVIDIA and AMD files are looked for, in this order: what VICTORY_STREAMLINE_DIR
# and VICTORY_FIDELITYFX_DIR already say (only when the one file that matters is
# really in the folder), this repository's own nvidia-sdk\ and amd-sdk\ (where the
# get-*.ps1 scripts put them), then the shared VIctory-NVIDIA folder beside this
# one. A folder without the file does not count, so a stale or wrong VICTORY_*_DIR
# cannot hide files that are really there, and a download is never asked for twice.
#
# -Pad       auto (default: Xbox pads from XInput, the keyboard stands in when none
#            is connected), xbox, playstation (or ps: DualSense and DualShock 4 read
#            from HID beside XInput's pads), both (the same), off (no pads at all),
#            gameinput (XInput through Microsoft's GameInput runtime). Keyboard play
#            is never touched: a pad is a device of its own, and the keyboard only
#            stands in while no pad is connected.
# -Shaders   translate every shader into the cache first (`victory shaders`), not
#            only the ones earlier runs drew with.
# -AllPipelines
#            build every known pipeline, not only the ones earlier runs drew with
#            (`victory warm`). Combine with -OnlyPrewarm to prepare and stop.
# -Pads      show the pads the game would read and, live, what each one sends, then
#            stop (`victory pads`). Needs no game folder.
#
# Run it from a normal window, not as administrator: the graphics driver keeps
# its shader cache per user. Every run writes runs\play-<stamp>.log.
[CmdletBinding()]
param(
    [string]$Game = '',
    [string]$Exe = '',
    [ValidateSet('release', 'diag', 'diagfast', 'release-gnu')][string]$Build = 'release',
    [string]$Victory = '',
    [ValidateSet('series-s', 'series-x')][string]$Console = 'series-s',
    [ValidateSet('auto', 'native', '720', '1440', '1080to1440', '4k')][string]$Res = 'auto',
    [ValidateSet('fg', 'scarlett', 'plain', 'safe')][string]$Preset = 'fg',
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance')][string]$Dlss = 'quality',
    [switch]$FrameGen,
    [switch]$NoFrameGen,
    [ValidateRange(2, 6)][int]$FrameGenX = 2,
    [ValidateSet('auto', 'dlss', 'fsr')][string]$FgType = 'fsr',
    [switch]$Hooks,
    [switch]$RayTracing,
    [switch]$ProbeRays,
    [switch]$FacesFix,
    [ValidateRange(0, 1000)][int]$Fps = 0,
    [int]$AutoA = 0,
    [ValidateSet('auto', 'yes', 'no')][string]$Prewarm = 'auto',
    [switch]$OnlyPrewarm,
    [switch]$ClearShaders,
    [switch]$Check,
    [ValidateRange(0, 3)][int]$MipDrop = 1,
    [int]$CardBuffersMB = 1024,
    [int]$CardWindowsMB = 512,
    [string]$Cache = '',
    [string]$Data = '',
    [object[]]$More = @(),
    [string[]]$Set = @(),
    [switch]$NoBuild,
    [switch]$ForceBuild,
    [switch]$NoSdks,
    [switch]$ForceSdks,
    [switch]$NoD3d12,
    [switch]$ForceD3d12,
    [ValidateSet('auto', 'xbox', 'playstation', 'ps', 'both', 'off', 'gameinput')][string]$Pad = 'auto',
    [switch]$Shaders,
    [switch]$AllPipelines,
    [switch]$Pads
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

function Say([string]$text, [string]$colour = 'Gray') {
    Write-Host $text -ForegroundColor $colour
}

# --- the game folder --------------------------------------------------------

$remembered = Join-Path $repo 'game-folder.txt'
$gameTxt = Join-Path $repo 'game_dir.txt'
$given = @($Game, $Exe)
if (-not $Game -and -not $Exe) {
    if ($env:VICTORY_GAME_DIR) { $given += $env:VICTORY_GAME_DIR }
    if (Test-Path -LiteralPath $remembered) { $given += (Get-Content -LiteralPath $remembered -TotalCount 1) }
    if (Test-Path -LiteralPath $gameTxt) { $given += (Get-Content -LiteralPath $gameTxt -TotalCount 1) }
}
$gameDir = ''
foreach ($candidate in $given) {
    if (-not $candidate) { continue }
    $path = ([string]$candidate).Trim().Trim('"')
    if (-not $path) { continue }
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        if ($path.EndsWith('.exe')) { $path = Split-Path -Parent $path }
        else { continue }
    }
    if (Test-Path -LiteralPath (Join-Path $path 'game_scarlett_master.exe') -PathType Leaf) {
        $gameDir = (Resolve-Path -LiteralPath $path).ProviderPath
        break
    }
}
if (-not $gameDir -and -not $Pads) {
    Say 'The title was not found. Say where your dump is once:' Red
    Say '  start.cmd 1 "D:\Games\MyDump"        (the folder with game_scarlett_master.exe)' Cyan
    Say 'or put that folder on the first line of game_dir.txt next to start.cmd.' Cyan
    exit 1
}
$gameExe = if ($gameDir) { Join-Path $gameDir 'game_scarlett_master.exe' } else { '' }
if ($gameDir) { Set-Content -LiteralPath $remembered -Value $gameDir -Encoding utf8 }

# --- build victory.exe when it is missing ----------------------------------

if (-not $Victory) {
    $Victory = Join-Path $repo "target\$Build\victory.exe"
    if (-not (Test-Path -LiteralPath $Victory -PathType Leaf)) {
        $Victory = Join-Path $repo 'victory.exe'
    }
}
if (-not (Test-Path -LiteralPath $Victory -PathType Leaf) -or $ForceBuild) {
    Say "Building victory.exe ($Build)..." Cyan
    $vs = @()
    # find vcvars64.bat
    $vsRoots = @(
        'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools',
        'C:\Program Files\Microsoft Visual Studio\2022\Community',
        'C:\Program Files\Microsoft Visual Studio\2022\Professional',
        'C:\Program Files\Microsoft Visual Studio\2022\Enterprise'
    )
    foreach ($r in $vsRoots) {
        $vc = Join-Path $r 'VC\Auxiliary\Build\vcvars64.bat'
        if (Test-Path -LiteralPath $vc) { $vs += $vc; break }
    }
    if (-not $vs) {
        Say 'No Visual Studio 2022 installation with vcvars64.bat was found.' Red
        Say 'Install "Desktop development with C++" and a Windows SDK, then build by hand:' Yellow
        Say '  cargo build --release --locked -p victory' Cyan
        exit 1
    }
    $vcvars = $vs[0]
    $cargoArgs = if ($Build -eq 'release') { 'build --release --locked -p victory' }
                elseif ($Build -eq 'diag') { 'build --locked --profile diag -p victory --features diagnostics' }
                elseif ($Build -eq 'diagfast') { 'build --locked --profile diagfast -p victory --features diagnostics' }
                else { 'build --release --locked -p victory' }
    $buildCmd = "call `"$vcvars`" && cargo $cargoArgs"
    $proc = Start-Process -FilePath 'cmd.exe' -ArgumentList '/c', $buildCmd -WorkingDirectory $repo -NoNewWindow -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        Say "Build failed (exit $($proc.ExitCode))." Red
        Say 'See the output above; the most common cause is a missing Windows SDK or Rust toolchain.' Yellow
        exit 1
    }
    Say 'Build finished.' Green
}
if (-not (Test-Path -LiteralPath $Victory -PathType Leaf)) {
    $Victory = Join-Path $repo "target\$Build\victory.exe"
    if (-not (Test-Path -LiteralPath $Victory -PathType Leaf)) {
        Say "No victory.exe at target\$Build after the build. Build by hand:" Red
        Say '  cargo build --release --locked -p victory' Cyan
        exit 1
    }
}
$victory = (Resolve-Path -LiteralPath $Victory).ProviderPath

# `victory pads`: which pads the game would read, and what each one sends. It
# needs no game folder, so it stops here, before everything the game needs.
if ($Pads) {
    Say 'XInput pads are read first; PlayStation pads (with -Pad playstation) and other HID' Cyan
    Say 'pads come from HID beside them. Press the buttons on a pad to see them here.' Cyan
    & $victory pads
    exit $LASTEXITCODE
}

# --- vendor SDKs when they are missing -------------------------------------

# Where the files can be, in the order tried: what VICTORY_STREAMLINE_DIR and
# VICTORY_FIDELITYFX_DIR already say (only when the one file that matters is
# really in the folder), this repository's own nvidia-sdk\ and amd-sdk\ (where
# the get-*.ps1 scripts put them), then the shared VIctory-NVIDIA folder beside
# this one. A folder without the file does not count, so a stale or wrong
# VICTORY_*_DIR cannot hide files that are really there.
function Find-SdkDir([string[]]$dirs, [string]$probe) {
    foreach ($d in $dirs) {
        if (-not $d) { continue }
        # A stale setting can name a drive this PC does not have; Join-Path
        # would rather say so than give back a path.
        $p = Join-Path -Path $d -ChildPath $probe -ErrorAction SilentlyContinue
        if ($p -and (Test-Path -LiteralPath $p -PathType Leaf)) {
            return (Resolve-Path -LiteralPath $d -ErrorAction SilentlyContinue).ProviderPath
        }
    }
    return ''
}
$slDirs = @($env:VICTORY_STREAMLINE_DIR,
            (Join-Path $repo 'nvidia-sdk\Streamline\bin\x64'),
            (Join-Path (Split-Path -Parent $repo) 'VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64'))
$fxDirs = @($env:VICTORY_FIDELITYFX_DIR,
            (Join-Path $repo 'amd-sdk\FidelityFX\bin'),
            (Join-Path (Split-Path -Parent $repo) 'VIctory-NVIDIA\amd-sdk\FidelityFX\bin'))
$slDir = Find-SdkDir $slDirs 'sl.interposer.dll'
$fxDir = Find-SdkDir $fxDirs 'amd_fidelityfx_framegeneration_dx12.dll'

if (-not $NoSdks -and ($ForceSdks -or -not $slDir)) {
    Say 'NVIDIA Streamline / DLSS not found; downloading (about 70 MB)...' Cyan
    try {
        & (Join-Path $repo 'scripts\get-nvidia-sdks.ps1')
    } catch {
        Say "  the download did not finish: $($_.Exception.Message)" Yellow
    }
    # Judge by the files, not by an exit code: the download script's last native
    # command is not always the download itself.
    $slDir = Find-SdkDir $slDirs 'sl.interposer.dll'
    if ($slDir) { Say 'NVIDIA DLSS files are in place.' Green }
    else { Say 'NVIDIA SDK download failed; DLSS stays off. Try scripts\get-nvidia-sdks.ps1 by hand.' Yellow }
}
if (-not $NoSdks -and ($ForceSdks -or -not $fxDir)) {
    Say 'AMD FidelityFX / FSR 3 not found; downloading (about 30 MB)...' Cyan
    try {
        & (Join-Path $repo 'scripts\get-amd-fsr.ps1')
    } catch {
        Say "  the download did not finish: $($_.Exception.Message)" Yellow
    }
    $fxDir = Find-SdkDir $fxDirs 'amd_fidelityfx_framegeneration_dx12.dll'
    if ($fxDir) { Say 'AMD FSR 3 files are in place.' Green }
    else { Say 'AMD SDK download failed; frame generation stays off. Try scripts\get-amd-fsr.ps1 by hand.' Yellow }
}

# The layer reads these two itself: give it the folder that really has the
# files, and take a stale or wrong one away.
if ($slDir) { $env:VICTORY_STREAMLINE_DIR = $slDir }
else { Remove-Item Env:VICTORY_STREAMLINE_DIR -ErrorAction SilentlyContinue }
if ($fxDir) { $env:VICTORY_FIDELITYFX_DIR = $fxDir }
else { Remove-Item Env:VICTORY_FIDELITYFX_DIR -ErrorAction SilentlyContinue }

if (-not $NoD3d12) {
    $d3d12Dir = Join-Path $repo "target\$Build\D3D12"
    if (-not (Test-Path -LiteralPath (Join-Path $d3d12Dir 'D3D12Core.dll')) -or $ForceD3d12) {
        Say 'D3D12 Agility SDK not found; downloading...' Cyan
        try {
            & (Join-Path $repo 'scripts\get-d3d12.ps1') -To $d3d12Dir
        } catch {
            Say "  the download did not finish: $($_.Exception.Message)" Yellow
        }
        if (-not (Test-Path -LiteralPath (Join-Path $d3d12Dir 'D3D12Core.dll'))) {
            Say 'D3D12 download failed; the game may close on Windows 10.' Yellow
        }
    }
}

if (Get-Process victory -ErrorAction SilentlyContinue) {
    Say 'victory.exe is already running.' Yellow
    exit 1
}

if (-not $Cache) { $Cache = Join-Path $env:LOCALAPPDATA 'victory-scarlett\cache' }
if (-not $Data) { $Data = Join-Path $env:LOCALAPPDATA 'victory-scarlett\data' }
New-Item -ItemType Directory -Force -Path $Cache, $Data | Out-Null

# --- the switches -----------------------------------------------------------

# Settings left in this window by an earlier start go: only what is below counts.
$keep = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR',
        'VICTORY_STREAMLINE_DIR', 'VICTORY_FIDELITYFX_DIR'
Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $keep } |
    ForEach-Object { Remove-Item "Env:$($_.Name)" }

# The 8 GB set (RTX 3070 8 GB / RTX 3050 6 GB). The fg and plain presets both use it.
$settings = [ordered]@{
    VICTORY_GAME_DIR              = $gameDir
    VICTORY_CACHE_DIR             = $Cache
    VICTORY_DATA_DIR              = $Data
    VICTORY_LOG                   = 'info'
    VICTORY_FRAME_INTERVAL_MS     = '16.667'

    # Card memory
    VICTORY_DYNAMIC_SLOTS         = '524288'
    VICTORY_MAX_PRELUDES          = '32'
    VICTORY_CARD_BUFFERS_MB       = "$CardBuffersMB"
    VICTORY_CARD_WINDOWS_MB       = "$CardWindowsMB"
    VICTORY_CARD_BUFFERS_MIN_KB   = '64'
    VICTORY_TEXTURE_MIP_DROP      = "$MipDrop"
    VICTORY_TEXTURE_ROOM_PERCENT  = '94'
    VICTORY_PAGE_POOL             = '1'
    VICTORY_STAGING_PACK          = '1'
    VICTORY_LEVELS_ON_DEMAND      = '0'
    VICTORY_POOL_DISCARD          = '1'
    VICTORY_POOL_CAP              = '1'
    VICTORY_WC_NO_BACK            = '1'
    VICTORY_WC_NO_BACK_MIN_KB     = '1024'
    VICTORY_GPU_BACK_MAX_KB       = '1024'

    # Copies, submissions and uploads
    VICTORY_PIPELINE_BOOK         = '1'
    VICTORY_ASYNC_SUBMIT          = '1'
    VICTORY_QUEUE2                = '1'
    VICTORY_JOIN_PARTS            = '8'
    VICTORY_UPLOAD_AHEAD          = '1'
    VICTORY_CARD_STEPS            = '2'
    VICTORY_RELAY                 = '2'
    VICTORY_RELAY_COPY            = '1'
    VICTORY_WIDE_BACK             = '1'
    VICTORY_WIDE_MERGE            = '1'
    VICTORY_MIRROR_FAST           = '1'
    VICTORY_BACK_OWN_VIEW         = '1'
    VICTORY_INDIRECT_WINDOW       = '1'
    VICTORY_INDIRECT_BATCH        = '2'
    VICTORY_INDIRECT_GATHER       = '1'
    VICTORY_GATHER_DISPATCH       = '0'
    VICTORY_CARD_FILLS_BATCH      = '0'
    VICTORY_WIDE_TEXTURES         = '1'
    VICTORY_COPY_PLAIN            = '1'
    VICTORY_COPY_BESIDE           = '1'
    VICTORY_STORE_BESIDE          = '1'
    VICTORY_LATE_WAIT_LISTS       = '1024'
    VICTORY_MAP_THREADS           = '1'
    VICTORY_CARD_REHASH_RUNS      = '1'
    VICTORY_WAIT_RESIDENT         = '0'
    VICTORY_JOIN_COPIES           = '0'
    VICTORY_REFRESH_ONCE          = '0'
    VICTORY_CARD_AWAKE            = '0'
    VICTORY_SHOW_AFTER            = '1'

    # Memory and fills
    VICTORY_FILL_TITLE            = '1'
    VICTORY_PARTIAL_DELTA         = '1'
    VICTORY_BAKE_DELTA            = '1'
    VICTORY_MAP_LOCK_FINE         = '1'
    VICTORY_SYNC_IN_PLACE         = '1'
    VICTORY_SPANS_QUICK           = '1'
    VICTORY_SYNC_FINE             = '1'
    VICTORY_HEAP_SYNC_FIRST       = '1'
    VICTORY_HEAP_SYNC_AT_SUBMIT   = '1'
    VICTORY_HEAP_PASS_MAX         = '0'
    VICTORY_HEAP_CHANGED_MAX      = '0'
    VICTORY_PORT_CONSTANTS        = '1'

    # Draw set-up and picture
    VICTORY_TABLE_MEMO            = '1'
    VICTORY_TABLE_NAMED_ONLY      = '1'
    VICTORY_LIST_ALIAS_EXACT      = '1'
    VICTORY_LIST_HOLD             = '1'
    VICTORY_QUEUE_MARKS           = '1'
    VICTORY_EARLY_DEPTH           = '1'
    VICTORY_EARLY_TEXTURES_MS     = '40'
    VICTORY_BAKE_TEXTURES_MS      = '10000'
    VICTORY_PIPELINE_WAIT_MS      = '20'
    VICTORY_SOFT_VIEWS            = 'copies'
    VICTORY_SAMPLERS_MADE         = '1'

    # LOCAL: the title's own 30 s watchdog does not end a long frame
    VICTORY_NO_WATCHDOG           = '1'

    # The decal-heap defrag and the two water light programs (dark water tiles on NVIDIA)
    VICTORY_LEAVE_OUT             = '02384a60fda6f2d0,5dc3b25986622949,6f225b641c5b0708'
}

switch ($Preset) {
    'scarlett' {
        # The Scarlett branch's set: Series X, refresh once on, longer waits, probe rays on.
        $Console = if ($PSBoundParameters.ContainsKey('Console')) { $Console } else { 'series-x' }
        $settings['VICTORY_REFRESH_ONCE'] = '1'
        $settings['VICTORY_PIPELINE_WAIT_MS'] = '500'
        $settings['VICTORY_TABLE_NAMED_ONLY'] = '0'
        $settings['VICTORY_LIST_ALIAS_EXACT'] = '1'
        $settings.Remove('VICTORY_TEXTURE_ROOM_PERCENT')
        $settings.Remove('VICTORY_PAGE_POOL')
        $settings.Remove('VICTORY_STAGING_PACK')
        $settings.Remove('VICTORY_SAMPLERS_MADE')
        $settings['VICTORY_PLANE_NOW'] = '1'
    }
    'safe' {
        # The cautious set: nothing that changed a frame's timing, no hooks.
        $settings['VICTORY_REFRESH_ONCE'] = '0'
        $settings['VICTORY_PIPELINE_WAIT_MS'] = '500'
        $settings['VICTORY_GPU_BACK_MAX_KB'] = '0'
        $settings.Remove('VICTORY_COPY_BESIDE')
        $settings.Remove('VICTORY_STORE_BESIDE')
        $Hooks = $false
    }
}

# --- resolution -------------------------------------------------------------

switch ($Res) {
    '720' { $settings['VICTORY_DISPLAY_MODE'] = '1280x720' }
    '1440' { $settings['VICTORY_DISPLAY_MODE'] = '2560x1440' }
    '1080to1440' { $settings['VICTORY_DISPLAY_MODE'] = '1920x1080' }
    '4k' { $settings['VICTORY_DISPLAY_MODE'] = '3840x2160' }
}

# --- frame rate and unattended input ---------------------------------------

if ($Fps -gt 0) {
    $settings['VICTORY_FRAME_INTERVAL_MS'] = ('{0:0.###}' -f (1000.0 / $Fps))
}
if ($AutoA -gt 0) { $settings['VICTORY_AUTO_A'] = "$AutoA" }

# --- upscaling and frame generation ----------------------------------------

$fgOn = if ($NoFrameGen) { $false } elseif ($FrameGen) { $true } else { $Preset -eq 'fg' }
$dlssMode = if ($PSBoundParameters.ContainsKey('Dlss')) { $Dlss } elseif ($Preset -eq 'fg') { 'quality' } else { 'off' }

if ($dlssMode -ne 'off') {
    if ($slDir) {
        $settings['VICTORY_DLSS'] = '1'
        $settings['VICTORY_DLSS_MODE'] = $dlssMode
        $settings['VICTORY_STREAMLINE_DIR'] = $slDir
        if ($fgOn -and $FgType -ne 'fsr') {
            $settings['VICTORY_FRAMEGEN'] = '1'
            $settings['VICTORY_FRAMEGEN_X'] = "$FrameGenX"
        }
    } else {
        Say 'No NVIDIA Streamline files: running without DLSS. start.cmd D, or' Yellow
        Say 'scripts\get-nvidia-sdks.ps1, gets them.' Yellow
        $dlssMode = 'off'
    }
}

if ($fgOn -and $FgType -ne 'dlss') {
    if ($fxDir) {
        $settings['VICTORY_FSR_FRAMEGEN'] = '1'
        $settings['VICTORY_FIDELITYFX_DIR'] = $fxDir
        $settings['VICTORY_FRAMEGEN_X'] = "$FrameGenX"
        if ($FgType -eq 'fsr') { $settings.Remove('VICTORY_FRAMEGEN') }
    } else {
        Say 'No AMD FidelityFX files: frame generation stays off. start.cmd D, or' Yellow
        Say 'scripts\get-amd-fsr.ps1, gets them.' Yellow
        $fgOn = $false
    }
}

if ($fgOn) {
    # Frame generation holds its own buffers on the card.
    $settings['VICTORY_TEXTURE_ROOM_PERCENT'] = if ($FrameGenX -gt 2) { '74' } else { '80' }
}

# --- picture ----------------------------------------------------------------

if ($RayTracing) {
    $settings['VICTORY_BVH_BUILDER'] = '1'
} elseif ($ProbeRays -or $Preset -eq 'scarlett') {
    $settings['VICTORY_PROBE_RAYS'] = '1'
    $settings['VICTORY_PLANE_NOW'] = '1'
} else {
    # The ambient and reflection stand-ins (trustno1-coder/VIctory-NVIDIA).
    $settings['VICTORY_AMBIENT'] = '0.8'
    $settings['VICTORY_AMBIENT_AIR'] = '1.5'
    $settings['VICTORY_AMBIENT_SPECULAR'] = '1'
}

if ($FacesFix -and $settings.Contains('VICTORY_LEAVE_OUT')) {
    # Face-mesh relocation back on: only the two water programs stay out.
    $settings['VICTORY_LEAVE_OUT'] = '5dc3b25986622949,6f225b641c5b0708'
}

if ($Hooks) {
    $settings['VICTORY_GPU_ONLY'] = '1'
    $settings['VICTORY_KNOWN_WRITES'] = '1'
}

# --- controllers ------------------------------------------------------------

# Xbox pads come from XInput by themselves. PlayStation pads (DualSense,
# DualSense Edge, DualShock 4) are read from HID beside XInput's slots with
# VICTORY_DUALSENSE=1; `off` turns every pad away. None of this touches
# keyboard play: a pad is a device of its own, and the keyboard only stands in
# while no pad is connected.
switch ($Pad) {
    { $_ -in 'playstation', 'ps', 'both' } { $settings['VICTORY_DUALSENSE'] = '1' }
    'off'       { $settings['VICTORY_DUALSENSE'] = '0' }
    'gameinput' { $settings['VICTORY_GAMEPAD_SHIM'] = '1' }
}

# --- overrides --------------------------------------------------------------

$overrides = @()
foreach ($item in $More) {
    if ($null -eq $item) { continue }
    if ($item -is [System.Collections.IDictionary]) {
        foreach ($key in $item.Keys) { $overrides += "$key=$($item[$key])" }
    } else {
        $overrides += ([string]$item -split ',')
    }
}
$overrides += $Set
foreach ($pair in $overrides) {
    if ($pair -notmatch '^\s*([A-Za-z0-9_]+)\s*=\s*(.*)$') {
        if ($pair.Trim()) { Say "Not a NAME=VALUE pair: $pair" Yellow }
        continue
    }
    $name, $value = $matches[1], $matches[2].Trim()
    if (-not $value) { $settings.Remove($name) } else { $settings[$name] = $value }
}

foreach ($key in $settings.Keys) { Set-Item -Path "Env:$key" -Value $settings[$key] }

# --- what would run ---------------------------------------------------------

$fgText = if ($fgOn) { "$FgType ${FrameGenX}x" } else { 'off' }
Say ''
Say '  victory-scarlett-3070' Cyan
Say "  binary      $victory"
Say "  game        $gameDir"
Say "  preset      $Preset, $Console, resolution $Res"
Say "  upscaling   DLSS $dlssMode, frame generation $fgText"
Say "  hooks       $(if ($Hooks) { 'on' } else { 'off' }), ray tracing $(if ($RayTracing) { 'on' } else { 'off' })"
Say "  pads        $Pad (XInput always; PlayStation and other HID pads with -Pad playstation)"
Say "  cache       $Cache"
Say "  saves       $Data"
Say ("  switches    {0} set" -f $settings.Count)
Say ''

if ($Check) { exit 0 }

# --- prewarm: shaders, then pipelines --------------------------------------

$rpf = Join-Path $gameDir 'shaders.rpf'
$stampFile = Join-Path $Cache 'play-prewarm.txt'
$built = Get-Item -LiteralPath $victory
$stamp = '{0}|{1}|{2}|probe={3}|rays={4}|host={5}' -f $built.Length, $built.LastWriteTimeUtc.Ticks, `
    $Build, $settings['VICTORY_PROBE_RAYS'], $settings['VICTORY_BVH_BUILDER'], $env:VICTORY_HOST_WAVE
$have = if (Test-Path -LiteralPath $stampFile) { Get-Content -LiteralPath $stampFile -TotalCount 1 } else { '' }
$wanted = if ($env:VICTORY_PRELOAD -eq '1' -or $OnlyPrewarm) { $true }
          elseif ($Prewarm -eq 'yes') { $true }
          elseif ($Prewarm -eq 'no') { $false }
          else { $have -ne $stamp }

if ($ClearShaders -or $env:VICTORY_CLEAR_SHADERS -eq '1') {
    Say 'Deleting the shaders and pipelines made so far...' Yellow
    & $victory clear-shaders
    Remove-Item -LiteralPath $stampFile -ErrorAction SilentlyContinue
    $wanted = $true
}

if ($wanted) {
    $started = Get-Date
    if (Test-Path -LiteralPath $rpf -PathType Leaf) {
        Say 'Preparing shaders and pipelines ahead: every shader, then the pipelines (resumable; a few' Cyan
        Say 'minutes the first time, sooner after that). Stop it whenever: the next start goes on.' Cyan
        & $victory preload $gameDir
        $code = $LASTEXITCODE
    } else {
        Say "No shaders.rpf in ${gameDir}: preparing only the pipelines earlier runs drew with." Yellow
        & $victory warm --used
        $code = $LASTEXITCODE
    }
    $minutes = ((Get-Date) - $started).TotalMinutes
    if ($code -eq 0) {
        Set-Content -LiteralPath $stampFile -Value $stamp -Encoding utf8
        Say ('Prepared in {0:N1} min.' -f $minutes) Green
    } else {
        Say ('Preparation ended with code {0} after {1:N1} min; the game starts anyway and the next' -f $code, $minutes) Yellow
        Say 'start prepares again where this one stopped.' Yellow
    }
}

# Asked for by name: every shader, and every known pipeline. Each is resumable
# and goes on where it was stopped, whatever the automatic preparation above
# decided.
if ($Shaders -and $gameDir) {
    $startedShaders = Get-Date
    Say 'Translating every shader into the cache (resumable)...' Cyan
    & $victory shaders $gameDir
    if ($LASTEXITCODE -eq 0) {
        Say ('Shaders done in {0:N1} min.' -f ((Get-Date) - $startedShaders).TotalMinutes) Green
    } else {
        Say ('Shaders ended with code {0}; the game starts anyway.' -f $LASTEXITCODE) Yellow
    }
}
if ($AllPipelines) {
    Say 'Building every known pipeline (resumable; a pipeline that ended a process stays out until' Cyan
    Say 'the translator, the driver or the card changes)...' Cyan
    & $victory warm
    if ($LASTEXITCODE -eq 0) { Say 'Pipelines done.' Green }
    else { Say ('Pipelines ended with code {0}; the game starts anyway.' -f $LASTEXITCODE) Yellow }
}

if ($OnlyPrewarm) { exit 0 }

# --- start ------------------------------------------------------------------

$runsDir = Join-Path $repo 'runs'
New-Item -ItemType Directory -Force -Path $runsDir | Out-Null
$logPath = Join-Path $runsDir ("play-{0}.log" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))

$header = @(
    "# victory-scarlett-3070 launcher",
    "# preset=$Preset console=$Console res=$Res dlss=$dlssMode framegen=$fgText build=$Build pad=$Pad",
    "# game=$gameDir",
    "# victory=$victory",
    "# switches: " + (($settings.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' ')
)
Set-Content -LiteralPath $logPath -Value $header -Encoding utf8
Say "Log: $logPath"

$ErrorActionPreference = 'Continue'
& $victory run $gameExe --execute --console $Console 2>&1 | Tee-Object -FilePath $logPath -Append
$code = $LASTEXITCODE
exit $code